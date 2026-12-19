#!/usr/bin/env bash
# Runs the native filter smoke (keyboard, focus, zero reads while drafting,
# seeded-interval timings) and writes its trace. Usage:
# scripts/filter-smoke.sh <trace.json>
set -euo pipefail
cd "$(dirname "$0")/.."
trace=${1:?usage: scripts/filter-smoke.sh <trace.json>}
cargo build --release --locked --features trace
RUSTBASE_FIXTURE_GALLERY=1 RUSTBASE_FILTER_SMOKE=1 RUSTBASE_GALLERY_DIR="$(mktemp -d)" \
    scripts/check-postgres.sh target/release/rustbase --script catalog-gallery --trace "$(cd "$(dirname "$trace")" && pwd)/$(basename "$trace")"
