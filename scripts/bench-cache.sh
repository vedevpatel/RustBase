#!/usr/bin/env bash
# Page cache, prefetching and deduplication (P2.1b.2) through the latency
# relay, with the cache on and off, on a disposable PostgreSQL.
#
#     scripts/bench-cache.sh OUT_DIR
#
# Builds the release test binary (timed on its own), starts the fixture
# with scripts/check-postgres.sh and runs
# postgres::latency::cache_bench::page_cache_navigation, which provisions
# its tables (timed on its own) and writes raw.jsonl; this script then
# writes results.md. machine.txt records the machine and its power state.
# Settings: RUSTBASE_CACHE_RTTS (default 0,20,50,100,200),
# RUSTBASE_CACHE_SEED (default 42), RUSTBASE_CACHE_WORKLOADS (comma-separated
# names, to run only those); POSTGRES_BIN or POSTGRES_IMAGE as for
# check-postgres.sh. Headless: no window is opened.
set -euo pipefail
cd "$(dirname "$0")/.."

out=${1:?usage: scripts/bench-cache.sh OUT_DIR}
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
RUSTBASE_CACHE_OUT="$out" scripts/check-postgres.sh \
    cargo test --release --locked --features trace --color never \
    postgres::latency::cache_bench -- --ignored --nocapture 2>&1 | tee "$out/run.log"
echo "fixture, provisioning and benchmark: $(( $(date +%s) - started )) s" | tee -a "$out/machine.txt"
grep -Fq "test postgres::latency::cache_bench::page_cache_navigation ... ok" "$out/run.log" || {
    echo "The cache benchmark did not pass." >&2
    exit 1
}

python3 - "$out" <<'PY'
import json, sys
from pathlib import Path

out = Path(sys.argv[1])
rows = [json.loads(line) for line in (out / "raw.jsonl").read_text().splitlines()]
fmt = lambda v: "–" if v is None else (f"{v:.1f}" if isinstance(v, float) else str(v))
lines = [
    "| Workload | RTT | Mode | n | p50 ms | p95 ms | cache / joined / server | DB reads | "
    "prefetch sent / used / unused | KiB down | waits (max ms) |",
    "| --- | ---: | --- | ---: | ---: | ---: | --- | ---: | --- | ---: | --- |",
]
for r in sorted(rows, key=lambda r: (r["workload"], r["rtt_ms"], r["mode"])):
    lines.append(
        f'| {r["workload"]} | {r["rtt_ms"]} | {r["mode"]} | {r["n"]} | {fmt(r["p50_ms"])} | '
        f'{fmt(r["p95_ms"])} | {r["cache"]} / {r["joined"]} / {r["server"]} | {r["db_reads"]} | '
        f'{r["prefetches"]} / {r["prefetch_used"]} / {r["prefetch_unused"]} | '
        f'{r["bytes_down"] / 1024:.0f} | {r["foreground_waits"]} ({fmt(r["wait_max_ms"])}) |'
    )
extras = [r for r in rows if any(k in r for k in ("alone_ms", "idle_reads_first_2s", "app_peak_bytes", "path",
                                                  "stop_ack_ms"))]
lines.append("")
for r in extras:
    keep = {k: r[k] for k in ("alone_ms", "idle_reads_first_2s", "idle_reads_next_1s",
                               "app_peak_bytes", "cache_peak_bytes", "evicted", "page_bytes",
                               "page_cells", "path", "stop_ack_ms", "prefetch_end_ms",
                               "speculative_timeouts", "foreground_failures",
                               "unexpected_prefetch_outcomes") if k in r}
    lines.append(f'- {r["workload"]} {r["rtt_ms"]} ms {r["mode"]}: {json.dumps(keep)}')
(out / "results.md").write_text("\n".join(lines) + "\n")
print("\n".join(lines))
PY
