### Performance smoke against main

15 Dec 2026 · Apple M4 / 16 GB / macOS 15.5 · release + trace · battery, Low Power Mode on · 60 Hz nominal (16.667 ms), with Low Power Mode frame skips. Same driver, fixture, and seed on each build. Times below are milliseconds, main → refinement. Frame-start is GPUI draw start, and presentation is platform submission completion. Scroll inputs can share a frame. The two-second diagonal script exercises both axes near the top and horizontal movement with vertical clamping at the final row. The PostgreSQL driver sends 110 seeded, jittered keys for each table.

| Scenario | Frame-start → present p50 / p95 (n main/feature) | Input → present p50 / p95 (n per build) | Peak cells built per draw |
| --- | --- | --- | --- |
| Narrow synthetic | 6.30 / 8.31 → 6.38 / 8.48 (77/78) | 23.40 / 34.25 → 23.50 / 34.65 (240) | 220 → 230 |
| Wide synthetic | 6.81 / 9.16 → 6.76 / 8.93 (77/78) | 23.14 / 34.30 → 23.72 / 34.32 (240) | 220 → 230 |
| Wide, row 999,999 | 7.60 / 10.21 → 7.12 / 10.07 (68/70) | 23.89 / 59.08 → 23.97 / 58.15 (240) | 210 → 220 |
| PostgreSQL orders | 7.21 / 8.22 → 7.77 / 8.77 (111/111) | 15.99 / 24.61 → 16.10 / 24.68 (110) | 120 → 132 |
| PostgreSQL large JSONB and bytea | 6.29 / 7.12 → 6.39 / 8.88 (110/110) | 17.03 / 24.29 → 16.42 / 24.98 (110) | 60 → 66 |

Synthetic frame p95 figures are indicative. The reverse-order repeat put orders frame p95 at 8.05 → 8.61 ms and large previews at 7.16 → 7.64 ms (111 and 110 frames per build). Orders rendering increased by roughly 0.6 ms at p95 and the denser grid constructed 12 more cells per draw. Large-preview tail samples varied. Input medians stayed within 0.6 ms on synthetic and orders workloads. The 8.3 ms rendering and 16 ms end-to-end targets still require verification on 120 Hz reference hardware. Several rendering tails exceeded 8.3 ms in these runs.

There were zero draws in settled synthetic idle (~3.5 seconds each) and zero after settling the connected tables (~1.9 seconds per table per run). The isolated connected key runs had the same draw-count distribution on both builds. The prior deferred viewport notifications now apply only to synthetic diagnostics. The connected footer subscribes to selection events on its own entity. These traces do not isolate the scheduling of every connected scrolling frame.

Across the smoke scenarios, peak sampled live heap ranged from 19.97–21.93 MiB on main and 20.63–23.05 MiB on the feature. Peak process footprint ranged from 128.02–134.91 MiB on main and 127.49–136.91 MiB on the feature. Largest paired increases were 1.63 MiB of live heap and 2.75 MiB of process footprint. These are traced-process samples. The full benchmark suite remains reserved for phase completion.

[Traces and comparison](https://github.com/vedevpatel/RustBase/tree/p1.3.3-screenshots/performance)
