# RustBase

Open-source native desktop client for cloud and self-hosted Supabase, built on [GPUI Kit](https://gpui-kit.com).

## Setup

macOS is the first supported platform. Install Xcode Command Line Tools and [rustup](https://rustup.rs). The toolchain (Rust 1.100.0 with rustfmt and clippy) is pinned in `rust-toolchain.toml` and installs on first use. For Linux and Windows prerequisites, see the [GPUI Kit installation guide](https://gpui-kit.com/docs/installation/).

## Run

```bash
cargo run --release --locked
```

The release binary prints the time to open the window on stderr.

The Tables view shows a synthetic grid generated from a seed, so every run with the same options draws the same data:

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
| Cmd-B | Toggle sidebar |
| Ctrl-Tab / Ctrl-Shift-Tab | Next / previous tab |
| Cmd-W | Close tab |
| Cmd-Shift-P | Next project |
| Cmd-Q | Quit |

On Linux and Windows, use Ctrl in place of Cmd.

## Checks

These run locally and in CI on every pull request:

```bash
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```
