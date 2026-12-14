#!/usr/bin/env python3
"""Check that two RustBase traces of the same workload reproduce each other.

Usage: python3 scripts/trace-compare.py A.json B.json

Run the same command on two machines (or twice on one), for example:
  target/release/rustbase --grid wide --seed 42 --script diagonal:10 --trace a.json

Deterministic results must match: arguments (except the trace path), scroll
event count, the final first visible row and column, forward-only progress,
no unexplained scrolls and no lost journal entries. Timing and memory differ between machines and are only
reported. Exits 1 if a deterministic result differs. Standard library only.
"""

import json
import sys

INPUT_WINDOW_US = 250_000


def load(path):
    data = json.load(open(path))
    events = data["traceEvents"]
    meta = data.get("otherData", {})

    def series(name):
        return [e["args"]["value"] for e in sorted(events, key=lambda e: e["ts"]) if e["name"] == name]

    args = meta.get("args", "").split()
    if "--trace" in args:
        ix = args.index("--trace")
        del args[ix : ix + 2]
    rows_seen = series("first visible row")
    cols_seen = series("first visible column")
    inputs = sorted(e["ts"] for e in events if e.get("cat") == "input")
    rows = sorted((e["ts"], e["args"]["value"]) for e in events if e["name"] == "first visible row")
    unexplained = 0
    for (_, before), (ts, after) in zip(rows, rows[1:]):
        if before != after and not any(ts - INPUT_WINDOW_US <= t <= ts for t in inputs):
            unexplained += 1
    draws = sorted(e["dur"] / 1000 for e in events if e["name"] == "draw")
    p95 = draws[min(len(draws) - 1, int(0.95 * len(draws)))] if draws else None
    footprint = series("footprint MB")
    launch = [e["ts"] / 1000 for e in events if e["name"] == "first presented frame"]
    return {
        "deterministic": {
            "args": " ".join(args),
            "scroll events": sum(1 for e in events if e["name"] == "input: scroll"),
            # Intermediate values depend on frame timing; where it ends does not.
            "final first visible row": rows_seen[-1] if rows_seen else None,
            "final first visible column": cols_seen[-1] if cols_seen else None,
            "rows only move forward": rows_seen == sorted(rows_seen),
            "columns only move forward": cols_seen == sorted(cols_seen),
            "unexplained scrolls": unexplained,
            "journal entries lost": meta.get("journal entries lost"),
        },
        "reported": {
            "machine": f"{meta.get('model')} · {meta.get('cpu')} · {meta.get('os')}",
            "build": f"{meta.get('build sha', '')[:10]}{' dirty' if meta.get('build dirty') == 'true' else ''}",
            "low power mode": meta.get("low power mode"),
            "refresh ms": meta.get("refresh interval ms"),
            "scale": meta.get("scale factor"),
            "viewport": meta.get("viewport"),
            "first presented frame ms": round(launch[0], 1) if launch else None,
            "draw p95 ms": round(p95, 2) if p95 is not None else None,
            "peak footprint MB": round(max(footprint), 1) if footprint else None,
        },
    }


def short(v):
    if isinstance(v, list):
        return f"{len(v)} values, last {v[-1] if v else None}"
    return v


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    a, b = load(sys.argv[1]), load(sys.argv[2])
    failed = False
    print("deterministic")
    for key in a["deterministic"]:
        va, vb = a["deterministic"][key], b["deterministic"][key]
        same = va == vb
        if key == "journal entries lost":
            same = same and str(va) == "0"
        if key == "unexplained scrolls":
            same = same and va == 0
        failed |= not same
        print(f"  {'same' if same else 'DIFF'}  {key}: {short(va)}" + ("" if va == vb else f" vs {short(vb)}"))
    print("reported (expected to vary by machine)")
    for key in a["reported"]:
        print(f"  {key}: {a['reported'][key]} | {b['reported'][key]}")
    print("REPRODUCED" if not failed else "NOT REPRODUCED")
    sys.exit(1 if failed else 0)


main()
