#!/usr/bin/env bash
# Launch RustBase N times with `--script launch` and report launch to first
# frame. Extra arguments are passed to the app, e.g. `--grid wide`.
#
# Usage: scripts/bench-launch.sh [N] [app args...]
# Build first: cargo build --release --locked
set -euo pipefail

runs="${1:-30}"
shift || true
bin="$(dirname "$0")/../target/release/rustbase"
[[ -x "$bin" ]] || { echo "missing $bin; run cargo build --release --locked" >&2; exit 1; }

if [[ "$(uname)" == Darwin ]] && pmset -g | grep -q 'lowpowermode *1'; then
  echo "warning: Low Power Mode is on; results are not comparable" >&2
fi

times=()
for ((i = 1; i <= runs; i++)); do
  line="$("$bin" --script launch "$@" 2>&1 | grep '^launch: first frame in' || true)"
  [[ -n "$line" ]] || { echo "run $i: no launch line" >&2; exit 1; }
  times+=("${line#launch: first frame in }")
  sleep 0.5
done

printf '%s\n' "${times[@]}" | python3 -c '
import re, sys
def ms(s):
    v, u = re.fullmatch(r"([\d.]+)(\w+)", s.strip()).groups()
    return float(v) * {"s": 1000, "ms": 1, "µs": 0.001, "us": 0.001, "ns": 1e-6}[u]
xs = sorted(ms(l) for l in sys.stdin if l.strip())
q = lambda p: xs[min(len(xs) - 1, int(p * len(xs)))]
print(f"launch to first frame over {len(xs)} runs: min {xs[0]:.1f} ms, "
      f"p50 {q(.5):.1f} ms, p95 {q(.95):.1f} ms, max {xs[-1]:.1f} ms")
'
