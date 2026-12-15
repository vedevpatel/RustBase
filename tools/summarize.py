"""Summarize the matched release/trace grid smoke runs."""
from bisect import bisect_left, bisect_right
from collections import Counter
from pathlib import Path
import json
import statistics
import sys

def quantile(samples, q):
    if not samples:
        return None
    return round(sorted(samples)[min(len(samples)-1, int(q*len(samples)))], 2)

def stats(samples):
    return (len(samples), quantile(samples, .5), quantile(samples, .95))

def analyze(path):
    document = json.loads(path.read_text())
    e = document["traceEvents"]
    select = lambda name: sorted(x["ts"] for x in e if x["name"] == name)
    draws = sorted((x["ts"],x["ts"]+x["dur"]) for x in e if x["name"] == "draw")
    frames = sorted(set(x["ts"]+x["dur"] for x in e if x["name"] == "present"))
    drawn = []
    for start, end in draws:
        index = bisect_left(frames, end)
        if index < len(frames) and frames[index]-end < 50000:
            drawn.append((start, end, frames[index]))
    starts = [x[0] for x in drawn]
    cells = [(x["ts"],x["args"]["value"]) for x in e if x["name"] == "grid cells built"]
    inputs = sorted(x["ts"] for x in e if x["cat"] == "input")
    trace_end = max(x["ts"] for x in e)
    windows = []
    if path.stem.endswith("idle"):
        after_startup = min(frames) + 500000
        activity = sum(1 for start, _ in draws if start >= after_startup)
        print(path.stem, "idle draws after settle", activity, "seconds", round((trace_end-after_startup)/1e6,2))
        return
    if path.stem.endswith("postgres"):
        for rel in ("orders", "Payloads"):
            windows.append((rel, select(f"grid-smoke start {rel}")[0], select(f"grid-smoke idle {rel}")[0], select(f"grid-smoke end {rel}")[0]))
    else:
        windows.append(("scroll", min(inputs)-1, max(inputs)+65000, trace_end))
    print(path.stem, document["otherData"]["refresh interval ms"])
    for rel, lo, hi, idle in windows:
        display = [(frame-start)/1e3 for start,end,frame in drawn if lo <= start <= hi]
        ids = [x for x in inputs if lo <= x < hi]
        latency = []
        missed = 0
        for i in ids:
            idx = bisect_right(starts,i)
            if idx < len(drawn) and drawn[idx][2]-i < 100000:
                latency.append((drawn[idx][2]-i)/1e3)
            else:
                missed += 1
        measured_cells = [n for ts,n in cells if lo <= ts <= hi]
        post = sum(1 for start,_ in draws if hi+80000 <= start <= idle)
        memory = [max((x["args"]["value"] for x in e if x["name"] == n and lo<=x["ts"]<=idle), default=0) for n in ["heap MB","footprint MB"]]
        # A second draw before the next isolated keyboard input, disregarding
        # draws whose start follows the idle marker.
        extra = []
        for a,b in zip(ids,ids[1:]+[hi]):
            extra.append(bisect_left(starts,b)-bisect_right(starts,a))
        print(rel, "cells", stats(measured_cells), "max", max(measured_cells, default=0),
            "| frame ms", stats(display), "| input ms", stats(latency), "unpaired", missed,
            "| idle", post, "| heap/footprint MiB", *(round(v,2) for v in memory),
            "| draws between input", dict(sorted(Counter(extra).items())))
for path in sorted(Path(sys.argv[1]).glob("*.json")):
    analyze(path)
