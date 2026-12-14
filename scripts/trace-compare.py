#!/usr/bin/env python3
"""Check that two RustBase traces of the same workload reproduce each other.

Usage: python3 scripts/trace-compare.py A.json B.json

Run the same diagonal workload on two machines (or twice on one), e.g.
  target/release/rustbase --grid wide --seed 42 --script diagonal:10 --trace a.json

Each trace must first be valid on its own: a `--script diagonal` workload
with scroll input, first-visible row and column samples that only move
forward and do advance, no unexplained scrolls and no lost journal entries.
Agreement between two broken traces is not reproduction. Then the
deterministic results must match: arguments (except the trace path), scroll
event count, and the final first visible row and column. Timing and memory
differ between machines and are only reported.

Exits 0 when reproduced, 1 otherwise. Standard library only.
"""

import json
import sys

# A visible-row change is explained by input since the previous frame was
# drawn. Only a trace with no draws recorded falls back to input this
# recently. Judging by frame, not a fixed window, keeps a slow frame (a
# stalled CI VM) from looking like a spontaneous scroll, and stale input from
# earlier frames from explaining a later change.
INPUT_WINDOW_US = 250_000


def explained(ts, inputs, draws):
    """Whether input explains a visible-row change recorded at `ts`.

    `inputs` are input timestamps and `draws` (start, end) spans, both sorted.
    With frames recorded, only input since the previous frame counts: input
    from earlier frames was already drawn. Only a trace with no draws at all
    falls back to the time window.
    """
    if not draws:
        return any(ts - INPUT_WINDOW_US <= t <= ts for t in inputs)
    # The frame that recorded the change, if any; the previous frame ended
    # before it started (or, outside any frame, before `ts`).
    current = next((d for d in reversed(draws) if d[0] <= ts <= d[1]), None)
    boundary = current[0] if current is not None else ts
    prior_ends = [end for _, end in draws if end <= boundary]
    since = prior_ends[-1] if prior_ends else float("-inf")
    return any(since < t <= ts for t in inputs)


def summarize(data):
    """Deterministic results, machine-dependent figures and problems that
    make the trace unusable on its own."""
    events = data.get("traceEvents")
    meta = data.get("otherData", {})
    if not isinstance(events, list):
        return {"deterministic": {}, "reported": {}, "problems": ["no traceEvents list"]}
    events = sorted(events, key=lambda e: e.get("ts", 0))

    def series(name):
        return [e["args"]["value"] for e in events if e.get("name") == name and "args" in e]

    args = meta.get("args", "").split()
    if "--trace" in args:
        ix = args.index("--trace")
        del args[ix : ix + 2]
    rows = series("first visible row")
    cols = series("first visible column")
    scrolls = sum(1 for e in events if e.get("name") == "input: scroll")
    inputs = [e["ts"] for e in events if e.get("cat") == "input"]
    row_points = [(e["ts"], e["args"]["value"]) for e in events if e.get("name") == "first visible row"]
    draw_spans = [(e["ts"], e["ts"] + e.get("dur", 0)) for e in events if e.get("name") == "draw"]
    unexplained = sum(
        1
        for (_, before), (ts, after) in zip(row_points, row_points[1:])
        if before != after and not explained(ts, inputs, draw_spans)
    )
    lost = meta.get("journal entries lost")

    problems = []
    script = next((a for a in args if a.startswith("diagonal")), None)
    if "--script" not in args or script is None:
        problems.append("not a forward diagonal workload (--script diagonal:S)")
    if scrolls == 0:
        problems.append("no scroll input recorded")
    for name, values in (("row", rows), ("column", cols)):
        if not values:
            problems.append(f"no first visible {name} samples")
        elif values != sorted(values):
            problems.append(f"first visible {name} moved backwards")
        elif values[-1] <= values[0]:
            problems.append(f"first visible {name} never advanced")
    if unexplained:
        problems.append(f"{unexplained} visible-row changes without input")
    if lost is None:
        problems.append("journal loss not recorded")
    elif str(lost) != "0":
        problems.append(f"{lost} journal entries lost")

    draws = sorted(e["dur"] / 1000 for e in events if e.get("name") == "draw")
    footprint = series("footprint MB")
    launch = [e["ts"] / 1000 for e in events if e.get("name") == "first presented frame"]
    return {
        "deterministic": {
            "args": " ".join(args),
            "scroll events": scrolls,
            # Intermediate values depend on frame timing; where it ends does not.
            "final first visible row": rows[-1] if rows else None,
            "final first visible column": cols[-1] if cols else None,
        },
        "reported": {
            "machine": f"{meta.get('model')} · {meta.get('cpu')} · {meta.get('os')}",
            "build": f"{meta.get('build sha', '')[:10]}{' dirty' if meta.get('build dirty') == 'true' else ''}",
            "low power mode": meta.get("low power mode"),
            "refresh ms": meta.get("refresh interval ms"),
            "scale": meta.get("scale factor"),
            "viewport": meta.get("viewport"),
            "first presented frame ms": round(launch[0], 1) if launch else None,
            "draw p95 ms": round(draws[min(len(draws) - 1, int(0.95 * len(draws)))], 2) if draws else None,
            "peak footprint MB": round(max(footprint), 1) if footprint else None,
        },
        "problems": problems,
    }


def compare(a, b):
    """Returns (reproduced, report lines) for two summaries."""
    lines, ok = [], True
    for label, s in (("A", a), ("B", b)):
        for problem in s["problems"]:
            ok = False
            lines.append(f"  INVALID {label}: {problem}")
    lines.append("deterministic")
    for key in dict.fromkeys([*a["deterministic"], *b["deterministic"]]):
        va, vb = a["deterministic"].get(key), b["deterministic"].get(key)
        same = va == vb and va is not None
        ok &= same
        lines.append(f"  {'same' if same else 'DIFF'}  {key}: {va}" + ("" if va == vb else f" vs {vb}"))
    lines.append("reported (expected to vary by machine)")
    for key in a["reported"]:
        lines.append(f"  {key}: {a['reported'][key]} | {b['reported'].get(key)}")
    lines.append("REPRODUCED" if ok else "NOT REPRODUCED")
    return ok, lines


def main(argv):
    if len(argv) != 3:
        sys.exit(__doc__)
    a, b = (summarize(json.load(open(path))) for path in argv[1:])
    ok, lines = compare(a, b)
    print("\n".join(lines))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
