#!/usr/bin/env python3
"""Summarize a RustBase trace written by `--trace FILE.json`.

Usage: python3 scripts/trace-summary.py FILE.json [FILE.json ...]

Reports launch milestones, frame timing, skipped frames, input, memory and
any scroll that happened without input. Standard library only.
"""

import json
import sys
from collections import Counter

# A visible-row change is explained by input since the previous frame was
# drawn, or failing that by input this recently (same rule as trace-compare.py).
INPUT_WINDOW_US = 250_000


def explained(ts, inputs, draws):
    current = next((d for d in reversed(draws) if d[0] <= ts <= d[1]), None)
    if current is not None:
        prior_ends = [end for start, end in draws if end <= current[0]]
        since = prior_ends[-1] if prior_ends else float("-inf")
        if any(since < t <= ts for t in inputs):
            return True
    return any(ts - INPUT_WINDOW_US <= t <= ts for t in inputs)


def pct(values, p):
    if not values:
        return None
    values = sorted(values)
    return values[min(len(values) - 1, int(p * len(values)))]


def fmt(ms):
    return "n/a" if ms is None else f"{ms:.2f} ms"


def summarize(path):
    data = json.load(open(path))
    events = data["traceEvents"]
    meta = data.get("otherData", {})
    by_name = lambda name: [e for e in events if e["name"] == name]

    print(f"== {path}")
    for key in ("build sha", "build dirty", "profile", "model", "cpu", "ram GB", "os",
                "low power mode", "refresh interval ms", "scale factor", "viewport", "args",
                "journal entries lost"):
        if key in meta:
            print(f"  {key}: {meta[key]}")
    if meta.get("low power mode") == "true":
        print("  WARNING: Low Power Mode was on; frame rate is capped and results are not comparable.")

    print("launch")
    for name in ("window opened", "first presented frame", "first input"):
        hits = by_name(name)
        print(f"  {name}: {fmt(hits[0]['ts'] / 1000) if hits else 'not reached'}")

    draws = [e["dur"] / 1000 for e in by_name("draw")]
    presents = sorted(e["ts"] + e["dur"] for e in by_name("present"))
    intervals = [(b - a) / 1000 for a, b in zip(presents, presents[1:])]
    refresh = float(meta.get("refresh interval ms", 0) or 0)
    print("frames")
    print(f"  draws: {len(draws)}, p50 {fmt(pct(draws, .5))}, p95 {fmt(pct(draws, .95))}, "
          f"max {fmt(max(draws) if draws else None)}")
    print(f"  presents: {len(presents)}, interval p50 {fmt(pct(intervals, .5))}, "
          f"p95 {fmt(pct(intervals, .95))}")
    if refresh and intervals:
        missed = sum(1 for i in intervals if i > refresh * 1.5)
        print(f"  intervals over 1.5 refreshes: {missed} of {len(intervals)} "
              f"({100 * missed / len(intervals):.1f}%)")
    latency = [e["args"]["value"] for e in by_name("dirty to present ms")]
    if latency:
        print(f"  invalidation to present: p50 {fmt(pct(latency, .5))}, p95 {fmt(pct(latency, .95))}")
    skips = Counter(e["name"] for e in events if e["name"].startswith("frame skipped"))
    for name, count in skips.most_common():
        print(f"  {name}: {count}")

    inputs = [e for e in events if e.get("cat") == "input"]
    print("input")
    for name, count in Counter(e["name"] for e in inputs).most_common():
        durs = [e["dur"] / 1000 for e in inputs if e["name"] == name]
        print(f"  {name}: {count}, p95 handling {fmt(pct(durs, .95))}")

    print("memory")
    for name in ("footprint MB", "heap MB"):
        values = [e["args"]["value"] for e in by_name(name)]
        if values:
            print(f"  {name}: first {values[0]:.1f}, peak {max(values):.1f}, last {values[-1]:.1f}")

    rows = sorted((e["ts"], e["args"]["value"]) for e in by_name("first visible row"))
    input_times = sorted(e["ts"] for e in inputs)
    draw_spans = sorted((e["ts"], e["ts"] + e["dur"]) for e in by_name("draw"))
    unexplained = []
    for (_, before), (ts, after) in zip(rows, rows[1:]):
        if before == after:
            continue
        recent = explained(ts, input_times, draw_spans)
        if not recent:
            unexplained.append((ts, before, after))
    print("scroll")
    if rows:
        print(f"  first visible row: {rows[0][1]:.0f} -> {rows[-1][1]:.0f} over {len(rows)} changes")
    print(f"  changes without input since the previous frame: {len(unexplained)}")
    for ts, before, after in unexplained[:10]:
        print(f"    at {ts / 1e6:.3f} s: row {before:.0f} -> {after:.0f}")


for path in sys.argv[1:] or sys.exit(__doc__):
    summarize(path)
