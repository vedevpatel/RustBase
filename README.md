# RustBase

Open-source native desktop client for cloud and self-hosted Supabase, built on [GPUI Kit](https://gpui-kit.com).

## Setup

macOS is the first supported platform. Install Xcode Command Line Tools and [rustup](https://rustup.rs). The toolchain (Rust 1.100.0 with rustfmt and clippy) is pinned in `rust-toolchain.toml` and installs on first use. For Linux and Windows prerequisites, see the [GPUI Kit installation guide](https://gpui-kit.com/docs/installation/).

## Run

```bash
cargo run --release --locked
```

The release binary prints the time to open the window on stderr.

A normal launch opens the project screen: saved projects with their connection state, and **Connect Supabase** and **Connect PostgreSQL**. Nothing connects until you choose a project.

The synthetic grid is for development and benchmarks. It is shown when any of the options below is given, or when a benchmark script that needs it runs (`launch`, `idle`, `diagonal`, `check`). It is generated from a seed, so every run with the same options draws the same data:

| Option | Default | Meaning |
| --- | --- | --- |
| `--grid narrow\|wide` | `narrow` | 1M × 12 or 1M × 500 |
| `--seed N` | `42` | Data seed |
| `--rows N` | `1000000` | Row count |
| `--row N` | none | Open with row N (zero-based) selected and in view |

```bash
cargo run --release --locked -- --grid wide --row 999999
```

The status bar shows the visible range and how many cells have been drawn, which stays proportional to the viewport, not the table.

| Shortcut | Action |
| --- | --- |
| Cmd-B | Toggle sidebar (below 1040 px wide it opens as a drawer; Escape closes it) |
| Cmd-K | Open the project switcher |
| Cmd-Shift-P | Next project |
| Cmd-Q | Quit |

On Linux and Windows, use Ctrl in place of Cmd.

## Browse PostgreSQL

Choose **Connect PostgreSQL** on the project screen, or **Connect** in the header. Enter the host, port, database and
PostgreSQL user for a direct or session-pooled connection. Use a role with
SELECT access to the schemas and tables you want to browse. The connection
header displays the effective database role.

RustBase verifies the server certificate and hostname using the system trust
store. For a private CA, provide its PEM certificate in **TLS CA certificate
path**. To reuse a password on macOS, select **Save password in the OS keychain**
when connecting. Leave the password blank on a subsequent connection to the
same host, port, database and user.

Select a table to load its first page. Tables with a readable primary key can
page in key order through the first 10,000 rows. Other tables show an unordered
first-page preview. Pages show up to 100 rows and 512 characters per cell, with
smaller pages for wide tables. Rows are kept in memory for the open tab.

Schema discovery and page reads each have an eight-second client deadline.
When a read times out or the connection is interrupted, RustBase clears the
table and returns to the connection form. **Cancel and disconnect** does the
same during an active read. **Connect** opens a fresh session.

To exercise the database path locally, run `scripts/check-postgres.sh` with
PostgreSQL server tools on your path or set `POSTGRES_BIN` to their directory.
The script starts a disposable TLS server and runs the ignored integration
tests explicitly. To use the database image from self-hosted Supabase, set
`POSTGRES_IMAGE=supabase/postgres:17.6.1.136` with Docker running.

The default fixture holds the stress cases: huge JSONB and BYTEA values, a
128-column table, restricted permissions. For the shapes an ordinary Supabase
project has, set `RUSTBASE_FIXTURE_WORKLOADS=realistic`. It adds 316 readable
tables across 22 schemas: users with uuid keys, orders with enums and numerics,
a composite-key line-items table, KB-sized documents, a 200,000-row events
table past the 10,000-row preview limit, a table without a primary key and a
partitioned table. The run checks that each browses correctly and prints how
long each page read takes. It is opt-in so the stress fixtures and their
recorded baselines stay comparable.

```bash
RUSTBASE_FIXTURE_WORKLOADS=realistic scripts/check-postgres.sh
# Timings from a release build, with connect and catalog time reported apart:
RUSTBASE_BENCH_RUNS=15 RUSTBASE_FIXTURE_WORKLOADS=realistic scripts/check-postgres.sh \
  cargo test --locked --release --features trace postgres::workloads:: -- --ignored --nocapture
```

On macOS, benchmark a trace-enabled release build against that fixture.
The benchmark starts a fresh app process per sample and reports connection,
catalog, page presentation and the app's physical footprint.

```bash
cargo build --release --locked --features trace
scripts/check-postgres.sh python3 scripts/bench-postgres.py target/release/rustbase --runs 15
```

## Performance capture

Scripts drive a repeatable workload and quit, so two machines can run the same thing:

| Script | Workload |
| --- | --- |
| `--script launch` | Quit once the grid has drawn cells; print time to the first frame and to the first cells |
| `--script idle:S` | Stay idle for S seconds (default 60) |
| `--script diagonal:S[:I]` | Send S × 120 wheel events at 120 Hz, three down for each one right (default S = 60), then stay idle I seconds (default 0). Every machine ends on the same row and column |
| `--script check` | Drive keys, wheel and toolbar clicks at rows 0, 300,000, 524,288, 600,000 and 999,999 in both grids and check selection, scrolling, focus, sub-pixel wheel precision, momentum and click hit testing. With `--grid wide` it first checks that all 500 columns are reachable from launch. Exits 1 on failure |

`--empty` opens the project screen even with grid options or a grid script, so the grid is never built; use it to measure the shell alone. `--script shell-fixture` (trace builds) drives the launch screen, both connection entry points, opening a saved project, the sidebar and the drawer in the native window, with nothing connected.

`scripts/bench.py` measures any release binary the same way: launch over fresh processes, idle footprint (from macOS `footprint`, split into GPU, malloc and other) and CPU, and CPU while scrolling. Copy a build aside to compare it with another:

```bash
cargo build --release --locked
cp target/release/rustbase /tmp/rustbase-a
scripts/bench.py launch /tmp/rustbase-a -n 30 -- --grid wide
scripts/bench.py idle /tmp/rustbase-a -- --empty
scripts/bench.py matrix /tmp/rustbase-a /tmp/rustbase-b   # empty, narrow, wide, wide at last row
```

For a trace, build with the `trace` feature and pass `--trace`. It records input, actions, draws, presentation, skipped frames, memory samples and the first visible row, plus build and machine details. It is written on quit as Chrome trace JSON; open it in [Perfetto](https://ui.perfetto.dev) or summarize it:

```bash
cargo build --release --locked --features trace
target/release/rustbase --grid wide --seed 42 --script diagonal:60 --trace diagonal.json
python3 scripts/trace-summary.py diagonal.json
```

Tracing adds overhead (GPUI's profiler and an allocation counter), so compare timings only between runs of the same build. Turn off Low Power Mode and keep the same display, scaling and power source between runs; the summary and `bench.py` warn when Low Power Mode was on.

To check that a trace reproduces on another machine, run the same diagonal command there and compare. Each trace must be valid on its own (scroll input recorded, first visible row and column only moving forward and advancing, no unexplained scrolls, no lost journal entries); then arguments, scroll event count and the final first visible row and column must match. Timing and memory are only reported. `python3 -m unittest discover -s scripts -p 'test_*.py'` tests the comparison itself:

```bash
python3 scripts/trace-compare.py mine.json theirs.json
```

### Checks that still need a person

`--script check` sends input through GPUI's window, not through macOS, so these remain manual:

- Trackpad momentum and rubber-band scrolling at row 999,999 (synthetic wheel events carry no momentum phase).
- Keys typed on a real keyboard straight after clicking Narrow or Wide with the mouse (checks AppKit's first-responder handling, which the script bypasses).
- Focus rings and cell alignment at a fractional display scale (needs a display set to a scaled resolution).
- VoiceOver announcements for column, row and value.

## Checks

These run locally and in CI on every pull request:

```bash
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```
