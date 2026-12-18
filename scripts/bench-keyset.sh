#!/usr/bin/env bash
# Keyset against OFFSET at depth (P2.1b.1), on a disposable PostgreSQL.
#
#     scripts/bench-keyset.sh OUT_DIR
#
# Builds the release test binary (timed on its own), starts the fixture
# with scripts/check-postgres.sh, and runs
# postgres::latency::keyset_bench::keyset_against_offset, which provisions
# three one-million-row tables (timed on its own) and writes results.json
# and plans.md to OUT_DIR. machine.txt records the machine and its power
# state. Settings: RUSTBASE_KEYSET_SAMPLES (default 5); POSTGRES_BIN or
# POSTGRES_IMAGE as for check-postgres.sh. Headless: no window is opened.
set -euo pipefail
cd "$(dirname "$0")/.."

out=${1:?usage: scripts/bench-keyset.sh OUT_DIR}
mkdir -p "$out"
out=$(cd "$out" && pwd)

{
    echo "commit: $(git rev-parse HEAD) (tree $(git rev-parse 'HEAD^{tree}'))"
    if git diff --quiet HEAD --; then echo "worktree: clean"; else echo "worktree: modified"; fi
    echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    if command -v sysctl >/dev/null; then
        echo "cpu: $(sysctl -n machdep.cpu.brand_string 2>/dev/null || uname -m)"
        echo "memory: $(( $(sysctl -n hw.memsize 2>/dev/null || echo 0) / 1073741824 )) GiB"
    fi
    echo "os: $(uname -sr)"
    if command -v pmset >/dev/null; then
        echo "power: $(pmset -g batt | head -n 1)"
        echo "low power mode: $(pmset -g | awk '/lowpowermode/ {print $2}')"
    fi
} >"$out/machine.txt"

started=$(date +%s)
cargo test --release --locked --features trace --no-run 2>&1 | tail -n 2
echo "compile: $(( $(date +%s) - started )) s" | tee -a "$out/machine.txt"

started=$(date +%s)
RUSTBASE_KEYSET_OUT="$out" scripts/check-postgres.sh \
    cargo test --release --locked --features trace --color never \
    postgres::latency::keyset_bench -- --ignored --nocapture 2>&1 | tee "$out/run.log"
echo "fixture, provisioning and benchmark: $(( $(date +%s) - started )) s" | tee -a "$out/machine.txt"
grep -Fq "test postgres::latency::keyset_bench::keyset_against_offset ... ok" "$out/run.log" || {
    echo "The keyset benchmark did not pass." >&2
    exit 1
}
