# Native copy shortcut verification

The scratch native fixture sends Cmd-C through GPUI to the focused table. It records the argument at the final clipboard call in the trace, keeping the desktop clipboard outside the test. All data comes from the disposable PostgreSQL fixture.

| Selected value or focus | Captured clipboard argument |
| --- | --- |
| Mid-ellipsized UUID | `550e8400-e29b-41d4-a716-000000000001` |
| Empty string | Empty string |
| Literal `NULL` | `NULL` |
| SQL NULL | No call |
| Catalog search owns focus | No grid call |
| Incomplete JSONB | No call |

The `expect …` and `grid copy capture […]` markers in [the trace](mac-copy.trace.json) delimit each native shortcut.
