# P2.1c.2 sort controls: native screenshots

Release build `4cf37aa` (`feat/p2.1c.2-filter-sort-ui`), `scripts/sort-gallery.sh`, window-only captures
(`screencapture -l <window id>`) over disposable fixture data (`app.orders`, 500 rows). Sorting only:
the filter builder is the next PR, so its states are not here.

| File | State |
| --- | --- |
| `sort/*-s01-default` | Table, no sort. Toolbar shows `Sort`. |
| `sort/*-s02-popover-open` | Popover opened with no sort: one empty row to fill. |
| `sort/*-s03-active-indicators` | status ascending (1), total descending (2): arrows and priority in the headers; `Sort · 2` in the toolbar. |
| `sort/*-s04-popover-two-columns` | Popover over the active sort. |
| `sort/*-s05-popover-draft` | Unapplied draft: a third column added, NULL placement changed on row 1. |

Each at 1280×800 (`1280-`) and 900×600 (`900-`).
