# P1.3.3 native grid review

Matched window-only captures on macOS, using a disposable, TLS-verified PostgreSQL fixture. Both builds use the same seed, fixture rows, window sizes and keyboard sequence. The compact sidebar is closed. The wide synthetic capture is horizontally scrolled to the final columns at zero-based row 999,999.

| Scenario | 1280×800 main | 1280×800 refined | 900×600 main | 900×600 refined |
| --- | --- | --- | --- | --- |
| Orders, selected UUID and page range | [View](before/1280-orders.png) | [View](after/1280-orders.png) | [View](before/900-orders.png) | [View](after/900-orders.png) |
| Users, matching UUID prefixes, email, booleans and empty values | [View](before/1280-users.png) | [View](after/1280-users.png) | [View](before/900-users.png) | [View](after/900-users.png) |
| Long decimals, negative values, zero, NULL and empty values | [View](before/1280-values.png) | [View](after/1280-values.png) | [View](before/900-values.png) | [View](after/900-values.png) |
| Date, local timestamp and offset-bearing timestamp | [View](before/1280-timezone.png) | [View](after/1280-timezone.png) | [View](before/900-timezone.png) | [View](after/900-timezone.png) |
| Horizontal scroll, JSON, arrays and multiline Unicode | [View](before/1280-unicode-and-previews.png) | [View](after/1280-unicode-and-previews.png) | [View](before/900-unicode-and-previews.png) | [View](after/900-unicode-and-previews.png) |
| Incomplete JSONB and binary previews | [View](before/1280-large-json-and-bytea.png) | [View](after/1280-large-json-and-bytea.png) | [View](before/900-large-json-and-bytea.png) | [View](after/900-large-json-and-bytea.png) |
| Wide synthetic grid at the bottom and right edge | [View](before/1280-wide-last-columns.png) | [View](after/1280-wide-last-columns.png) | [View](before/900-wide-last-columns.png) | [View](after/900-wide-last-columns.png) |

The release/trace builds were exported from main `108cee0134e46acfb73f5e112571526985bd7d57` (tree `82058424cd622038b5acaa23733e4d3b52cc8995`) and feature `0e17b88e1f0cc46f22a28f1d9236e7965d12652b`. The same temporary driver extends the existing catalog gallery and counts cell builds after prepaint. It uses the fixture's in-memory secret store. The tools directory contains the driver setup and extra fixture rows. The performance directory contains raw traces and the comparison.
