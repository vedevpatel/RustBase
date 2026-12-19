#!/usr/bin/env bash
# Saves native screenshots of the filter builder over app.orders against a
# disposable PostgreSQL server at 1280x800, 900x600 and 720x480. Only the app
# window is captured. Usage: scripts/filter-gallery.sh <output-dir>
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:?usage: scripts/filter-gallery.sh <output-dir>}
cargo build --release --locked --features trace
RUSTBASE_FIXTURE_GALLERY=1 RUSTBASE_GALLERY_FILTER=1 RUSTBASE_GALLERY_DIR="$(cd "$out" && pwd)" \
    scripts/check-postgres.sh target/release/rustbase --script catalog-gallery
