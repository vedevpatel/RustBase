# Page cache, prefetching and deduplication · live semantics (P2.1b.2)

How RustBase keeps pages it has read, reads the next page before it is asked for, and avoids reading the same page twice; and how long a change on the server can stay hidden. The code: `src/postgres/page_cache.rs` (the cache), `src/postgres/browser/flow.rs` (routing and scheduling), `src/postgres/browser/prefetch.rs` (what to prefetch), `src/postgres/page_read.rs` (speculative reads and the single-flight table). Measurements: [`perf/2026-12-18-p2.1b.2-page-cache.md`](perf/2026-12-18-p2.1b.2-page-cache.md). Paging itself: [`keyset-pagination.md`](keyset-pagination.md).

## Where a page comes from

Every navigation (open, First, Previous, Next, Last) goes, in order, to:

1. **The cache**, if it holds a fresh page for exactly this request, read under the metadata the session has for the table now. It is shown in the same update as the click: no read starts, nothing says "Loading rows…", and the grid keeps its focus, selection, column widths and scroll position as for any page.
2. **A prefetch of the same page in flight**: the request waits for it instead of reading again. If the prefetch failed, the request reads the page itself, so any error shown is the server's answer to the user's own read.
3. **The server**, as before P2.1b.2.

**Refresh** (and Try again after a failed read) always reads the server. It first drops every cached page of the table, never joins a prefetch in flight, and is followed by no prefetch: repeated Refreshes are one read each.

## Exactly which page

A cached page is found only by a request that would send the same statement with the same parameters (`keyset::PageKey`): the relation (by oid), the view (ordering and filter, compared whole: grouping, operators and typed values; see [`filtering-and-sorting.md`](filtering-and-sorting.md)), the seek with its direction and inclusiveness (after, at-or-after, before, at-or-before, first, last, open, an OFFSET position), the cursor's typed values and the view they were read under, the rows passed over across an oversized row, and the page size. Every lookup also checks the page's metadata against the session's current metadata for the table.

Each project has its own partition, tied to the connection that read its pages and the role it logged in as. A reconnect (and a role change, which reconnects) starts from an empty partition; a page is never found by another project, connection or role.

**Adjacency.** Going back to a page is a different request from the one that read it (Previous asks for the rows *before* the current page's first row; the page was read as the rows *after* its predecessor's last row). When a page Q is read by Next from a whole page P, P is also filed under "the page before Q's first row"; symmetrically for Previous. The alias is P itself (charged once), served with the direction that read would have reported, so row numbers are counted exactly as a read would count them. Only exact steps qualify: never across a row too large for a cursor, a restart from an end, or a reset.

An alias is filed only while the cache still holds P, fresh, under its own key, and it keeps P's original read time. P is often still on screen after the cache has let go of it (a Refresh that failed or was refused, a schema change seen by a prefetch, P's age passing), and the next step is read from it; that step's page is cached, but P is not filed again. So an invalidation removes the eligibility of old pages on screen as well as the pages stored. A page also never replaces a newer read of the same key.

## Freshness

| | |
| --- | --- |
| Longest a page is shown from the cache | 15 s after its read started on the connection (`page_cache::MAX_AGE`). The server's snapshot is taken after that, so the real age is a little less. |
| Hits and aliases | Never extend it: a hit leaves the read time alone, and an alias carries its page's original read time. |
| Revalidation on a hit | None. A hit costs no network; Refresh is the way to ask the server again. Revalidating every hit would spend the round trip the cache saves. |
| Expired pages | Never served, whatever is on screen; dropped when looked up, and swept from memory every 7.5 s while the project holds any, so a page leaves memory at most 22.5 s after its read. |
| Read by a prefetch | The same rules: its age counts from its own read. |

So a change made elsewhere (rows inserted, updated or deleted, a column added, SELECT revoked) can stay hidden from navigation for **at most 15 s**, and only for pages read before the change. The first read of that table that sees the change ends it earlier:

| What a read of the table finds | What happens to the table's cached pages |
| --- | --- |
| Changed metadata (columns, types, key, grants that change what is readable) | Dropped; the view starts again from its first page, as in P2.1b.1 |
| The server refuses it (SELECT revoked, table dropped or replaced) | Dropped; the refusal is shown for the page asked for |
| A prefetch is refused | Dropped; nothing is shown, and the table is not prefetched again until it is opened or refreshed |
| Refresh | Dropped before the read |

A page on screen is never live, with or without the cache: it shows the table as of its read until the reader moves or refreshes.

**Never authoritative for changes.** A cached page is display data. Editing (P2.1e) must take keys and original values from a page read for the edit, or check them on the server (the `xmin` and original-value checks of decision D3), and must never treat a cached page as proof of the row's current state.

## Ending a session

Disconnect, eviction of the project, account removal, a lost connection and a stop that closes the connection all drop the project's pages and forget its prefetches; their late answers are never delivered. Nothing is ever written to disk: no rows, keys or values.

## Memory

Bytes are counted from what is held: each page's cells by text capacity, its row vectors, keys, cursor values, its allocation, its keys in the cache and the cache's containers by capacity. The table's metadata and a view's cursor information are shared by many pages and charged once per project.

| Bound | Value |
| --- | --- |
| One project | 32 MiB |
| All projects together | 64 MiB (up to four projects can be open; without it the worst case would be 128 MiB) |
| One page | 8 MiB, a quarter of a project's budget; a larger page is never cached (100 rows of 512-character previews reach it at about 80 text columns) |

The least recently used page goes first: the project's own when it is over its budget, then the whole app's when the app is over its ceiling. Unbounded full-value loads are never cached; only pages are.

## Prefetching and scheduling

- One page next to the page on screen, in the direction of travel: forward at first, backward once the reader goes back (Previous, Last), forward again on Next or First.
- It starts on the frame after the page was presented, and only if the pane was drawn: a project in the background, or a table no longer shown, prefetches nothing.
- Never from a prefetched page as it lands; never past a known end; not after Refresh; not for a table whose last prefetch failed until it is opened or refreshed; not when the page is already cached or in flight.
- At most one prefetch per pane in flight, and none while a read of the user's is in flight. A prefetch wanted while one is in flight is one flag, not a queue: when the flight lands, the pane plans again from the page then on screen.
- After the reader stops, at most one more read happens (the page next to the last one shown).

**A running prefetch is never cancelled.** Cancelling from the client would retire the connection (F1b: a cancel that may have been dispatched closes it). Instead each prefetch statement runs under `SET LOCAL statement_timeout = '250ms'`: the server ends it on its own (57014, no cancel request from us), and the session is kept. An obsolete prefetch is left to finish and its page is dropped if an invalidation happened since it was sent.

That timeout is PostgreSQL's `statement_timeout`: it bounds **each statement**, not the prefetch. Since PostgreSQL 13 every statement of a multi-statement message has its own timer; a prefetch sends several (its rows transaction, the column check, a metadata read on a miss, one more read if the table changed), and time on the network or between statements is not counted. Nothing on the server bounds the whole prefetch; the client deadline (8 s) does. Measured, a prefetch blocked on a lock ends about 250 ms plus two round trips after it is sent.

**The cost.** The Browse connection runs one read at a time (so that a stop can only ever cancel its own statement), and no second connection was added. A read of the user's for *another* page, sent while a prefetch is in flight, waits for the prefetch to finish: about one round trip in practice (measured: up to 56 ms at 50 ms RTT, 206 ms at 200 ms RTT). Behind a prefetch blocked on the server, it waits for the speculative timeout and the prefetch's round trips (measured: 201 ms at no added RTT, at most 387 ms at 100 ms and 535 ms at 200 ms). A request for the page being prefetched joins it and waits only for its remainder.

While a read of the user's waits, for the connection or for a prefetch it joined, nothing has been sent for it:

- **Stop** ends it at once (measured: under 0.05 ms), without waiting for the prefetch. Nothing is cancelled: the prefetch runs on to its answer, and the session is kept.
- **The client deadline** (8 s) counts from the request, waiting included; a request that joined a prefetch whose read then failed reads the page itself within what is left. After the deadline, a stop takes at most 3 s to settle and recovery at most 2 s (F1b), as before.
- **Dropping it** (its session ending) retires nothing and cancels nothing: a cancel would reach whichever statement holds the connection, another read's.

Only once a read holds the connection does it check that the connection was not retired by the read ahead of it (which publishes its retirement before it lets go), and only then can its own end retire the connection or send a cancel. A read queued behind a prefetch that loses the connection is told so, and sends nothing.

## What a speculative failure looks like

Nothing. A prefetch that times out, is refused or loses its connection shows no error and changes nothing on screen. If the user then asks for that page, it is read as their own request, and that read's outcome is shown.
