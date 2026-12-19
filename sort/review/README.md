# Sort review evidence

Native window captures against disposable PostgreSQL 15.15 with fixture data. Window sizes are logical pixels. PNGs are captured at 2×.

| Window | Eight sort columns | Long column, type and validation | Applying a sort |
| --- | --- | --- | --- |
| 1280×800 | [Popover](1280-s04-eight-columns.png) | [Validation](1280-s05-long-column-type-and-validation.png) | [Loading](1280-s06-loading.png) |
| 900×600 | [Popover](900-s04-eight-columns.png) | [Validation](900-s05-long-column-type-and-validation.png) | [Loading](900-s06-loading.png) |
| 720×480 | [Popover](720-s04-eight-columns.png) | [Validation](720-s05-long-column-type-and-validation.png) | [Loading](720-s06-loading.png) |

The fixture dispatched native mouse events and keystrokes, tested all eight rows with scroll and checked that the footer stayed visible. Watch the 720×480 validation capture for the lower part of the scrolled list.

[Draft PR #40](https://github.com/vedevpatel/RustBase/pull/40)
