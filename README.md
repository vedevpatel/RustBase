# RustBase

Open-source native desktop client for cloud and self-hosted Supabase, built on [GPUI Kit](https://gpui-kit.com).

## Setup

macOS is the first supported platform. Install Xcode Command Line Tools and [rustup](https://rustup.rs). The toolchain (Rust 1.100.0 with rustfmt and clippy) is pinned in `rust-toolchain.toml` and installs on first use. For Linux and Windows prerequisites, see the [GPUI Kit installation guide](https://gpui-kit.com/docs/installation/).

## Run

```bash
cargo run --release --locked
```

The release binary prints the time to open the window on stderr.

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
