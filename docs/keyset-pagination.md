# Keyset pagination · live semantics (P2.1b.1)

How RustBase pages a table, and what a reader sees when other sessions change the table between pages. The design is in the Phase 2 architecture report (§3), the engine in `src/postgres/keyset.rs`, the navigation state in `src/postgres/browser/paging.rs`, and the measurements in [`perf/2026-12-18-p2.1b.1-keyset.md`](perf/2026-12-18-p2.1b.1-keyset.md).

## Which tables page by keyset

A table pages by keyset when its rows can be identified (P2.1d: a readable primary key and a readable `xmin`, and not a traditional inheritance parent) and every column of its order has a default btree operator class built from `pg_catalog`'s operators. Its order is the primary key's, ascending, in the key's declared order. Sort and filter controls are P2.1c; the engine already takes any ordering, with the primary key appended as a tie-breaker.

Every other table keeps the bounded OFFSET preview, capped at 10,000 rows: keyless tables (also unordered), tables whose key or `xmin` the role cannot read, inheritance parents, and key types such as `citext` whose operators live outside `pg_catalog`. `ctid` is never used, and no row identity is made up.

## What a page knows

A keyset page knows its first and last rows' exact sort values (its cursors) and whether rows lie on either side. It does not know how many rows the table has: no `count(*)` is run, and no page number is offered.

- **First** reads from the start, **Last** from the end.
- **Next** reads the rows strictly after the last row's values. **Previous** reads the rows strictly before the first row's values, backward, and puts them back in order.
- **Refresh** reads from the first row's values, that row included, so the page stays where it is.
- Each read asks for one row more than a page, to know whether there is another page in that direction.

Rows are numbered only when the page's place is known: counted from First, one page at a time (Next adds the rows of the page left, Previous subtracts the rows arrived at, and any read that reaches the start resets to row 1). After Last the place is unknown. The footer then says "Last 100 rows" or "100 rows", the row gutter is blank, and labels say "Row 5 on this page". A known place is the number of rows paged past as each page was read, not a live position: concurrent inserts and deletes before the page do not renumber it.

## When the table changes between pages

Nothing holds a snapshot or a transaction between pages. Each page is one read-only transaction, and each read sees the table as it is then.

| Change by another session | What the reader sees |
| --- | --- |
| Rows inserted after the cursor | They appear on the next page in their place |
| Rows inserted before the cursor | Not on the way forward; Previous shows them |
| The cursor row deleted | Nothing: the cursor is values, so it still marks the place |
| The whole current page deleted | Refresh shows the rows that follow; Previous shows those before |
| Every row after the page deleted | Next shows the last page instead of an empty one |
| Every row before the page deleted | Previous shows the whole first page |
| A row's sort value changed across the boundary | It can appear on two pages, or on none (below) |
| A column added, dropped, retyped; grants changed | The metadata no longer matches the cursor: the view starts again from its first page, with a note |
| The primary key changed | As above, in the new key's order |
| The primary key dropped; `xmin` no longer readable | The OFFSET preview's first page, with a note |
| SELECT revoked | The read fails with the server's message; the session stays open |
| The table renamed, moved or replaced | The read fails: reconnect to list the tables again (as before) |
| Another connection or role | A cursor from another connection is never used: the view starts again |

**Rows moving across a page boundary.** Suppose the reader is on the page ending at sort value 50 when another session changes a row's value from 60 to 40. The row is now behind the cursor, so Next never shows it. If a row on an earlier page changes from 10 to 70, Next shows it again in its new place. Ordering by the primary key, this happens only when a key changes. With a sort column (P2.1c), it happens whenever that column changes. This is the cost of not holding a snapshot across user think time, which would hold back vacuum and keep locks. It is disclosed here, not hidden.

## Limits that hold regardless

- Cursor values are bound parameters (typed text with each column's type), never text in the SQL. Display previews are never cursor values: a cursor is made only from a row the server sent, and is checked against the size the server measured.
- A cursor larger than 8 KiB is never cut to fit. That page boundary has no cursor. The step across it goes by position within the 10,000-row preview when the page's place is known, and is not offered otherwise. First and Last still work.
- Stop, the client deadline and Disconnect behave as for any read (F1b).
- One read at a time per pane. The page on screen stays until the next one arrives, and an answer that is no longer awaited is dropped. P2.1b.2 will add the page cache, prefetch and deduplication.
