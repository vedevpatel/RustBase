#!/bin/bash
set -euo pipefail
base=/tmp/rustbase-grid-review
out="$base/traces"
mkdir -p "$out"
export POSTGRES_BIN=/opt/homebrew/opt/postgresql@15/bin
for shape in narrow wide last; do
    if [[ "$shape" = last ]]; then opts=(--grid wide --row 999999); else opts=(--grid "$shape"); fi
    for build in baseline feature; do
        "$base/$build/rustbase" "${opts[@]}" --script diagonal:2:2 --trace "$out/$build-$shape.json" >"$out/$build-$shape.log" 2>&1
    done
done
for build in baseline feature; do
    RUSTBASE_FIXTURE_GALLERY=1 RUSTBASE_GRID_SMOKE=1 RUSTBASE_GALLERY_DIR="$out" \
        "$base/$build/scripts/check-postgres.sh" "$base/$build/rustbase" --script catalog-gallery \
        --trace "$out/$build-postgres.json" >"$out/$build-postgres.log" 2>&1
done
