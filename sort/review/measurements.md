# Targeted sort smoke

Release + trace builds. PR head `b7ab145`; baseline `8dfce9e` with the same fixture-only unsorted-scroll driver. Local TLS PostgreSQL 15.15. Apple M4 (Mac16,12), 16 GB, macOS 15.5, on battery at 74% with Low Power Mode on. Measured display interval 16.667 ms (60 Hz). Rendering budget 8.3 ms.

The final run took 44 seconds including database setup and app startup. The earlier smoke took 43 seconds, for 87 seconds total. No full benchmark suite ran. Both used seed 42 with intervals from 70 to 220 ms and the same native window at about 1280×800 logical pixels. The unsorted grid ran matched wheel input on the same fixture table. The final scroll input was not presented before process shutdown in either build, leaving 23 paired samples per build.

Input-to-presentation starts immediately before the fixture dispatch or edit. Frame-start-to-presentation starts at GPUI's last draw before the platform submission. Both end at submission completion. The times do not measure display scanout. Sort samples are matched to the expected rendered content. Picker and scroll samples use the first rendering after dispatch; all six searches were separately verified by committing the unique result in the 500-column picker. Percentiles use nearest rank, so p95 is the maximum for the smaller samples.

sort.json — 16.667 ms refresh interval, 0 journal entries lost
| Operation | n | Input → present p50 / p95 (ms) | Frame start → present p50 / p95 (ms) | Frames > 8.3 ms |
| --- | ---: | ---: | ---: | ---: |
| sort-open | 8 | 15.19 / 20.37 | 3.64 / 4.89 | 0 |
| sort-edit | 8 | 19.94 / 22.69 | 5.32 / 6.66 | 0 |
| sort-dismiss | 8 | 14.75 / 20.05 | 4.39 / 5.23 | 0 |
| sort-cold | 5 | 19.95 / 23.40 | 6.43 / 7.23 | 0 |
| sort-warm | 5 | 13.39 / 20.66 | 5.06 / 5.22 | 0 |
| sort-picker | 6 | 13.38 / 19.99 | 4.21 / 5.50 | 0 |
| sort-picker-search | 6 | 14.13 / 34.19 | 2.47 / 4.39 | 0 |
Settled idle draws over 3 s: 0

main.json — 16.667 ms refresh interval, 0 journal entries lost
| Operation | n | Input → present p50 / p95 (ms) | Frame start → present p50 / p95 (ms) | Frames > 8.3 ms |
| --- | ---: | ---: | ---: | ---: |
| unsorted-grid | 23 | 19.58 / 32.18 | 4.84 / 5.18 | 0 |

branch.json — 16.667 ms refresh interval, 0 journal entries lost
| Operation | n | Input → present p50 / p95 (ms) | Frame start → present p50 / p95 (ms) | Frames > 8.3 ms |
| --- | ---: | ---: | ---: | ---: |
| unsorted-grid | 23 | 18.01 / 33.38 | 4.96 / 5.25 | 0 |

The five uncached sort applications each sent one foreground read. Each of the five cached applications sent zero. Opening, editing and dismissing the popover and the three-second settled idle interval sent zero foreground or prefetch reads.

Use [the report script](https://github.com/vedevpatel/RustBase/blob/b7ab145/scripts/sort-smoke-report.py) with the traces in this directory. [Screenshot index](README.md)
