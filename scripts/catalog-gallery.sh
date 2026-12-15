#!/usr/bin/env bash
# Saves native screenshots of the catalog and project switcher against a
# disposable PostgreSQL, one PNG per state and window size. Only this app's
# window is captured. Usage: scripts/catalog-gallery.sh <output-dir>
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:?usage: scripts/catalog-gallery.sh <output-dir>}
mkdir -p "$out"
cargo build --locked --features trace
RUSTBASE_FIXTURE_GALLERY=1 RUSTBASE_GALLERY_DIR="$(cd "$out" && pwd)" \
    scripts/check-postgres.sh target/debug/rustbase --script catalog-gallery
