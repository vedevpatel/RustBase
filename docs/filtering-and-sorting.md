# Filtering and sorting · live semantics (P2.1c.1)

How RustBase filters and sorts a table on the server: what a filter can say, how its values reach PostgreSQL, how sorted views page, and how views stay apart in cursors, the page cache and reads in flight. P2.1c.1 is the engine only: there are no controls yet (P2.1c.2) and no counts (P2.1c.3). The code: `src/postgres/filter.rs` (filters), `src/postgres/keyset.rs` (views, seeks), `src/postgres/metadata.rs` (the statements), `src/postgres/connection.rs` (the read). Paging: [`keyset-pagination.md`](keyset-pagination.md); the cache: [`page-cache.md`](page-cache.md); measurements: [`perf/2026-12-18-p2.1c.1-filter.md`](perf/2026-12-18-p2.1c.1-filter.md).

## Views

A view is a table, an ordering and a filter (`keyset::ViewRequest`). The default view is the primary key's order with no filter, as before.

- **Ordering.** Up to 8 columns, each ascending or descending, with NULLs first or last stated explicitly (the defaults are PostgreSQL's: last ascending, first descending). The primary key's columns follow, ascending, unless the ordering already names them, so the order is total and duplicate values never make a row repeat or vanish at a page boundary. A sort column must be readable and orderable: a type whose default btree operator class is built from `pg_catalog`'s operators (P2.1b.1's rule, so the seek compares exactly as `ORDER BY` sorts). A request naming another column is refused, not read in another order.
- **Filter.** A tree of conditions under explicit AND and OR groups (below).
- **Identity.** Two views are equal only when their orderings are equal (columns, directions, NULL placements) and their filters are equal as trees: grouping, operators, columns and values, in order. There is no hash or signature two views could share. `a AND (b OR c)` and `(a AND b) OR c` are different views. Equivalent spellings of one grouping are normalised to one: a group inside a group of its own kind is merged into it, and a group of one member is that member.

## Filters

A condition names a column by its catalog identity, `attnum` and the type it had when the filter was made, and an operator from this list. Nothing in a filter is SQL text; the SQL is written from the table's metadata, identifiers through the existing quoting, operators as `OPERATOR(pg_catalog.…)` whatever the search path.

| Operators | Columns | SQL |
| --- | --- | --- |
| `=`, `<>` | orderable types | `c = $1`, `NOT (c = $1)` |
| `<`, `<=`, `>`, `>=` | orderable types | `c < $1` … |
| `IN`, `NOT IN` | orderable types | `c = ANY (ARRAY[$1, $2])`, `NOT (…)`; for arrays `c = $1 OR c = $2`, `NOT (…)` |
| `IS NULL`, `IS NOT NULL` | any | `c IS NULL` … |
| `LIKE`, `ILIKE` | `text`, `varchar`, `char(n)`, `name` (through domains) | `c ~~ $1`, `c ~~* $1` |
| contains, starts with, ends with (case-sensitive or not) | the same | `c ~~ $1` with `%` added |
| contains (`@>`) | arrays, `jsonb` | `c @> $1` |

"Orderable" is the sort rule above. So `json`, `xml`, `point` and extension types such as `citext` take only `IS [NOT] NULL` (see backlog E.1). An operator the column's type does not support is refused before anything is sent.

### Values

- Every value is a bound parameter: text in the text format with a type oid (`value::TextParam`), which PostgreSQL's own input function parses, as P2.1d sends keys. Comparisons and lists bind the column's base type: a domain's own type would apply its constraints to the value searched for (`price > -5` on a positive domain is a valid search). Text matching binds `text`. Numeric stays exact (`0.1 = 0.10`, and `0.100000000000000000000001` matches neither); timestamps, intervals, enum labels, arrays and `jsonb` are read by the server.
- A value the server cannot read as its column's type (SQLSTATE class 22, or a check violation) refuses the view: "A filter value is not a valid value of its column's type (SQLSTATE 22P02)." The message never contains the value. The session stays usable and nothing cached is dropped.
- **SQL NULL, empty text and "NULL".** NULL is never a value: it is asked for with `IS NULL` or `IS NOT NULL`. An empty value is the empty string. The text `NULL` is those four characters: for a text column it finds the string, for an integer column the server refuses it.
- **NUL characters** are refused before sending: PostgreSQL text cannot hold them.

### NULL and NOT IN

Conditions follow SQL's three-valued logic, and a row is shown only when the whole filter is true. A condition on a NULL column is unknown, so:

- `<>` and `NOT IN` never show rows where the column is NULL. `x NOT IN (1, 2)` is unknown for a NULL `x`, exactly as in SQL. A filter that wants those rows says `OR x IS NULL`.
- A list holds no NULLs (a NULL in a `NOT IN` list would make it match nothing). Lists hold 1 to 100 values.
- `NOT (x = v)` is how `<>` is written: the same result as `x <> v`, with the operator every orderable type has.
- **Arrays in lists.** For an array column (directly or through a domain), each value in an `IN` or `NOT IN` list is a whole array, compared with the array type's own equality: `tags IN ('{1,2}', '{3}')` is `tags = '{1,2}' OR tags = '{3}'`. Arrays of different lengths or dimensions are simply unequal, `'{1,NULL}'` equals `'{1,NULL}'` (array equality treats NULL elements as equal), and a NULL column is never in a list. Scalar lists keep `= ANY (ARRAY[…])`, which an index can use: written with array values, that form builds one multidimensional array and is refused by the server (`integer[] = integer`, SQLSTATE 42883), which is why arrays are written apart. Containment (`@>`) is unchanged.

### Wildcards

`LIKE` and `ILIKE` take the pattern as typed: `%` and `_` are wildcards and `\` escapes them. Contains, starts with and ends with match the typed text literally: `\`, `%` and `_` in it are escaped with `\` (the escape character `~~` uses), then `%` is added. `ILIKE` and the case-insensitive matches fold case by the database's rules: under the C locale only ASCII letters fold.

### Bounds

| Bound | Value |
| --- | --- |
| Conditions | 32 |
| Nested groups, the outermost included | 4 |
| Values in one list | 100 |
| Values bound by one filter | 256 |
| Bytes of all values together | 64 KiB |
| Sort columns asked for | 8 |

With the cursor's values (bounded by the 8 KiB cursor), a read stays far below PostgreSQL's 65,535 parameters.

The tree is checked as written, before it is normalised, and without recursion: an empty group anywhere is refused (normalising would otherwise merge `a AND ()` into `a`), every group counts toward the nesting bound, a group of one member and a group inside a group of its own kind included, and a group with more members than the condition bound is refused before its members are visited. Only a tree within the bounds is normalised; equivalent spellings within them still compare equal. A tree that is refused is also freed without recursion (`Expr` drops iteratively), so a 100,000-level expression is rejected and discarded on an ordinary thread stack.

## Reads

Every read of a view is one flight, as before: the filter's values and the cursor's are bound inside the read-only transaction through `DECLARE … NO SCROLL CURSOR`, so a failed START reads nothing (P2.1d). The filter's parameters come first; the cursor's are numbered after them. A cold open takes two flights (the metadata, then the rows), a warm view change one, and each step one. Nothing is counted (P2.1c.3).

### Seeks

Keyset reads keep P2.1b.1's predicates. A seek is written one of two ways (`keyset::Strategy`); both read exactly the rows after the cursor in the view's order, and the oracle tests check both.

- **Single** (unchanged): the row comparison when every sort column is NOT NULL and all run one way (one index range; this is ordinary primary-key navigation, and nothing is expanded), else the expanded form `a₁ OR (e₁ AND a₂) …` with a leading bound when the first column is NOT NULL.
- **Union** (new): one branch per term of the expanded form, each a conjunction of equalities and one range (`grp = $1 AND id > $2`, then `grp < $1`; `IS NULL` apart), each in the view's order under the page's limit, merged by `UNION ALL` and sorted once more. At most `branches × (page + 1)` rows when an index serves each branch's order.

The union is chosen for every ordering that is not a row comparison, with 2 to 8 branches. Measured at 1,000,000 rows with 50,000-row groups (see the performance record):

| Ordering, at row 500,000 | Single | Union |
| --- | --- | --- |
| `grp DESC, id`, index `(grp DESC, id)` | 50,000 rows filtered, 12.9 ms | 202 rows, 0.15 ms |
| `maybe ASC NULLS LAST, id` (nullable), index `(maybe, id)` | 500,000 rows filtered, 126 ms | 204 rows, 0.38 ms |
| `other DESC, id`, only index `(other, id)` | ≈ 50,000 rows, 43–46 ms | ≈ 50,000 rows, 27–31 ms |
| `maybe DESC NULLS LAST, id`, no index in that order | ≈ 500,000 rows, 65–73 ms | 460,000–570,000 rows, 68–81 ms |

**Where indexes prevent efficient seeks.** A seek is bounded only when an index can return each branch's rows in the view's order:

- A mixed-direction ordering needs an index in that mix (`(grp DESC, id)`), or its exact reverse. With only `(grp, id)`, the branch past the cursor's group reads a whole group and sorts it (incremental sort): about one group per page, as the single form does.
- NULLs placed against the index's own placement (`DESC NULLS LAST` on an ascending index) cannot be read in order from it: both forms scan and sort, proportional to the table. The union is then up to about 35 % slower, because each branch repeats the work.
- A branch of equalities may be read through the primary key, filtering the cursor's group, when the planner judges the group common: about a page over the group's share of rows, at any depth (measured: about 1,900 rows filtered, 0.3 ms).
- A filter that no index serves (contains, `%x%`) is read by scanning: measured 38 ms for a page of rare matches in a million rows. Nothing here claims constant time for such views.

RustBase never creates indexes.

### Tables keyset cannot page

Keyless tables, inheritance parents, tables whose key or `xmin` the role cannot read, and keys such as `citext` keep the bounded OFFSET preview, now with the view: the filter, and the ordering asked for followed by the key whenever the role can read it, so pages by position are stable (up to 10,000 rows). A keyless table has no tie-breaker: its view is filtered and sorted but has one page. A read by position in a view keyset pages is refused, as before.

## Changes between reads

| What changes | What the next read of the view does |
| --- | --- |
| Anything that changes the table's metadata, a filtered or sorted column untouched | The view starts again from its first page, still filtered and sorted, with the usual note |
| A filtered or sorted column dropped, or no longer readable | Refused: "A filtered column no longer exists or is no longer readable." |
| A filtered column retyped | Refused: the filter's values were typed for the old type |
| SELECT revoked | The server's refusal, as for any read |
| Row security | Rows the role cannot see are never read; the filter applies within the rest |

A refused view (`ReadKind::InvalidView`) sends nothing, keeps the session and the cache, and leaves the page on screen.

## Cursors, cache and reads in flight

The view is part of every identity that could mix rows of two views:

- **Cursors** are honoured only by a read of the same view under the same metadata on the same connection; anything else starts again.
- **Cache keys** (`keyset::PageKey`) hold the whole view, filter values included; equality is exact. A page of another filter, ordering, role, session or connection is never found. Changing the view invalidates nothing: going back to a view already read is served from the cache, within its 15-second freshness. Budgets, freshness and the 250 ms speculative statement timeout are unchanged.
- **Reads in flight** are found by the same key, so a request of one view never joins another view's prefetch. A prefetch of the old view still in flight when the view changes lands in the cache under its own view and is never shown.
- **Changing the view** (`PostgresPane::set_view`, the controls' entry point in P2.1c.2) reads the new view's first page; every later step asks for the page's own view (`Paging` takes it from the page, never from the page before). Refresh stays authoritative.

## Privacy

Filter values are never written to disk, never in SQL text, never in a message, and never in `Debug` output (`FilterValue` and `TextParam` print their length only). They live in memory with the view, its cursors and its cached pages, and go with them.

PostgreSQL itself may log them: an input error's server-side message quotes the value (for example `invalid input syntax for type integer: "…"`), and the server's own logging settings decide what else it records. RustBase cannot change that.

## Filter builder (P2.1c.2 part 2)

The toolbar's **Filter** button (key `F`) opens a popover beside Sort. It edits a *draft*, a plain text/choice tree (`browser/filter_draft.rs`) that is separate from the engine's `Filter`. Nothing is read from the database while drafting; **Apply filter** (or Enter) converts the draft with `Draft::check` and sets the view, keeping the sort and restarting pagination.

- **Grouping.** Each group says "Match all (AND) / any (OR) of these"; nested groups are drawn inside a bordered box and rows are separated by the group's own AND/OR label, so precedence is always visible. Limits are the engine's: 32 conditions, 4 levels, 100 list values.
- **Values.** SQL NULL is only `is null` / `is not null`. The empty string needs the explicit **Empty text** toggle, so a blank field is "unfinished", not empty text. `NULL` typed in a field is literal text. List items are whole values and are never split on commas.
- **Validation.** Unfinished rows and limit overruns are reported inline under the row; the draft is kept. A server rejection keeps the previous view and the draft, and never echoes the value.
- **Active filter.** Chips above the grid (with a compact overflow ellipsis) remove one top-level member; "Clear" removes all. A filter that matches nothing reads "No rows match this filter", distinct from an empty table.
- **Long drafts.** Only the first six rows, the active row, problem rows and unfinished rows are built as full widgets; the rest are one-line summaries that expand on click.
- **Stale drafts.** A draft is bound to its table and session; a schema, permission, table or session change closes it.
- **Escape / focus.** Escape cancels and restores focus to the opener.
