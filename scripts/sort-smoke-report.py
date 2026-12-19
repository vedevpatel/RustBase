#!/usr/bin/env python3
"""Summarize the native sort or filter smoke and its two unsorted-grid traces."""

import argparse
import json
import math
from pathlib import Path
from statistics import median


def summarize(values):
    if not values:
        return "—"
    values = sorted(values)
    p95 = values[math.ceil(0.95 * len(values)) - 1]
    return f"{median(values):.2f} / {p95:.2f}"


def report(path, names, idle_name="sort-idle"):
    trace = json.loads(path.read_text())
    events = sorted(trace["traceEvents"], key=lambda event: event["ts"])
    meta = trace["otherData"]
    print(f"{path.name} — {meta.get('refresh interval ms', '?')} ms refresh interval, "
          f"{meta.get('journal entries lost', '?')} journal entries lost")
    draws = [e for e in events if e["name"] == "draw"]
    presents = [e for e in events if e["name"] == "present"]
    print("| Operation | n | Input → present p50 / p95 (ms) | Frame start → present p50 / p95 (ms) | Frames > 8.3 ms |")
    print("| --- | ---: | ---: | ---: | ---: |")
    for name, content_marker in names:
        response = []
        frames = []
        for event in events:
            if event["name"] != f"{name} input":
                continue
            start = event["ts"]
            if content_marker:
                marker = next((e for e in events if e["ts"] >= start and e["name"] == f"{name} drawn"), None)
                if marker is None or marker["ts"] - start > 1_000_000:
                    continue
                drawn = next((e for e in draws if e["ts"] <= marker["ts"] <= e["ts"] + e["dur"]), None)
            else:
                drawn = next((e for e in draws if e["ts"] >= start), None)
            if drawn is None:
                continue
            submitted = next((p for p in presents if p["ts"] >= drawn["ts"] + drawn["dur"]), None)
            if submitted is None or submitted["ts"] - drawn["ts"] > 100_000:
                continue
            # GPUI can draw synchronously during input without submitting that
            # draw. Use the last draw completed before this submission.
            final_draw = next(
                d for d in reversed(draws)
                if drawn["ts"] <= d["ts"] and d["ts"] + d["dur"] <= submitted["ts"]
            )
            end = submitted["ts"] + submitted["dur"]
            response.append((end - start) / 1000)
            frames.append((end - final_draw["ts"]) / 1000)
        print(f"| {name} | {len(frames)} | {summarize(response)} | {summarize(frames)} | "
              f"{sum(frame > 8.3 for frame in frames)} |")
    idle = {e["name"]: e["ts"] for e in events if e["name"] in {f"{idle_name} start", f"{idle_name} end"}}
    if len(idle) == 2:
        count = sum(idle[f"{idle_name} start"] <= draw["ts"] <= idle[f"{idle_name} end"] for draw in draws)
        print(f"Settled idle draws over 3 s: {count}")
    print()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--filter", action="store_true", help="the trace is the filter smoke")
    parser.add_argument("smoke", type=Path)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("branch", type=Path)
    args = parser.parse_args()
    if args.filter:
        report(args.smoke,
               [(f"filter-{name}", True) for name in ("open", "edit", "dismiss", "max", "max-edit", "cold", "warm", "clear")]
               + [("filter-picker", False), ("filter-picker-search", False)], "filter-idle")
    else:
        report(args.smoke, [(f"sort-{name}", True) for name in ("open", "edit", "dismiss", "cold", "warm")]
               + [("sort-picker", False), ("sort-picker-search", False)])
    report(args.baseline, [("unsorted-grid", False)])
    report(args.branch, [("unsorted-grid", False)])
