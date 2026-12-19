#!/usr/bin/env bash
# Filtering and sorting at depth (P2.1c.1), on a disposable PostgreSQL.
#
#     scripts/bench-filter.sh OUT_DIR
#
# Builds the release test binary (timed on its own), starts the fixture
# with scripts/check-postgres.sh, and runs
# postgres::latency::filter_bench::filtering_and_sorting_at_depth, which
# provisions one million-row table (timed on its own) and writes
# results.json and plans.md to OUT_DIR. machine.txt records the machine and
# its power state. Settings: RUSTBASE_FILTER_SAMPLES (default 5);
# POSTGRES_BIN or POSTGRES_IMAGE as for check-postgres.sh. Headless: no
# window is opened.
set -euo pipefail
cd "$(dirname "$0")/.."

out=${1:?usage: scripts/bench-filter.sh OUT_DIR}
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
RUSTBASE_FILTER_OUT="$out" scripts/check-postgres.sh \
    cargo test --release --locked --features trace --color never \
    postgres::latency::filter_bench -- --ignored --nocapture 2>&1 | tee "$out/run.log"
echo "fixture, provisioning and benchmark: $(( $(date +%s) - started )) s" | tee -a "$out/machine.txt"
grep -Fq "test postgres::latency::filter_bench::filtering_and_sorting_at_depth ... ok" "$out/run.log" || {
    echo "The filter benchmark did not pass." >&2
    exit 1
}
