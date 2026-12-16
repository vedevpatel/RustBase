# B.1 screenshots: launch-screen list virtualization

Native captures of the RustBase window only (by window ID), release builds, Retina (2×), on the launch screen with on-disk stores of synthetic saved projects (`*.launch-bench.invalid` hosts, no real projects or credentials). Both builds carried the same temporary, uncommitted patch that sets the initial window size from an environment variable.

- `before/`: `main` at 7b24020 (eager list).
- `after/`: `perf/launch-list-virtualization` at 3501676 (virtualized list).

Files are `<width>-<saved projects>-projects.png`, at 1280×800 or 900×600.

Short lists (0 and 3 projects) are pixel-identical between before and after below the title bar. With 200 projects the rows shown are identical, and the only difference is the bottom band: before, the page scrolls and the Connect actions are below the fold; after, the list scrolls by itself and both actions stay in the window. `after/900-10000-projects.png` has no `before` counterpart; main needed about 1.4 s to show its first frame at that size.
