#!/usr/bin/env python3
"""Smoke-measure the searchable catalog: `--script catalog-bench`, fresh process per run.

Every input the script sends is paired with the frame that first draws its
result. Two latencies are reported, each to the end of the first `present`
after that draw: from the input (what a person waits) and from the start of
the drawing frame (what the renderer spends). The script's own filter timing
(computation only, off the UI) is printed from the process's log.

Display refresh matters: on a 60 Hz display a presented frame ends on a 16.7 ms
boundary, so these numbers are 60 Hz results. They are not the 120 Hz figures
the 16 ms target is stated for. Every percentile is printed with its n; a p95
over fewer than 100 samples is an indication, not a measurement.

The window must stay unobscured, or its frames are not presented and the run
fails. Leave the keyboard alone while it runs.
"""

import argparse
import json
from pathlib import Path
import re
import statistics
import subprocess
import sys
from tempfile import TemporaryDirectory

KINDS = ["open", "switch", "type", "clear", "navigate", "collapse", "expand"]


def percentile(values, p):
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(p * (len(ordered) - 1) + 0.5))]


def samples(trace):
    events = trace["traceEvents"]
    draws = sorted((e for e in events if e["name"] == "draw"), key=lambda e: e["ts"])
    presents = sorted((e for e in events if e["name"] == "present"), key=lambda e: e["ts"])
    marks = sorted(
        (e["ts"], e["name"]) for e in events if e["name"].startswith(("catalog input: ", "catalog drawn: "))
    )
    inputs = [(ts, n) for ts, n in marks if n.startswith("catalog input: ")]
    result = {kind: [] for kind in KINDS}
    missed = 0
    for index, (start, name) in enumerate(inputs):
        kind = name.split(": ", 1)[1]
        until = inputs[index + 1][0] if index + 1 < len(inputs) else float("inf")
        drawn = next((ts for ts, n in marks if n == f"catalog drawn: {kind}" and start <= ts < until), None)
        if drawn is None:
            missed += 1
            continue
        draw = next(e for e in draws if e["ts"] <= drawn <= e["ts"] + e["dur"])
        draw_end = draw["ts"] + draw["dur"]
        present = next((e for e in presents if e["ts"] >= draw_end), None)
        if present is None:
            missed += 1
            continue
        end = present["ts"] + present["dur"]
        result[kind].append(((end - start) / 1000, (end - draw["ts"]) / 1000, draw["dur"] / 1000))
    # Draws during the idle window.
    idle = [ts for ts, n in ((e["ts"], e["name"]) for e in events) if n.startswith("catalog phase: idle")]
    idle_draws = 0
    seconds = 0.0
    if len(idle) == 2:
        begin, end = sorted(idle)
        idle_draws = sum(1 for e in draws if begin <= e["ts"] <= end)
        seconds = (end - begin) / 1e6
    return result, missed, idle_draws, seconds


def run_once(binary, directory, index):
    trace = directory / f"catalog-{index}.json"
    command = ["/usr/bin/time", "-l", str(binary), "--script", "catalog-bench", "--trace", str(trace)]
    done = subprocess.run(command, capture_output=True, text=True)
    if done.returncode != 0:
        sys.exit(f"catalog-bench failed:\n{done.stderr[-2000:]}")
    rss = re.search(r"(\d+)\s+maximum resident set size", done.stderr)
    cpu = re.search(r"([\d.]+) user\s+([\d.]+) sys", done.stderr) or re.search(r"([\d.]+)\s+user", done.stderr)
    log = [line for line in done.stderr.splitlines() if line.startswith(("filter compute", "catalog bench:"))]
    with open(trace) as handle:
        return samples(json.load(handle)), int(rss.group(1)) if rss else 0, log


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary", type=Path, help="a macOS release binary built with --features trace")
    parser.add_argument("--runs", type=int, default=3)
    args = parser.parse_args()
    pooled = {kind: [] for kind in KINDS}
    missed = idle_draws = 0
    idle_seconds = 0.0
    rss = []
    with TemporaryDirectory() as tmp:
        for index in range(args.runs):
            (result, lost, draws, seconds), peak, log = run_once(args.binary, Path(tmp), index)
            for kind in KINDS:
                pooled[kind] += result[kind]
            missed += lost
            idle_draws += draws
            idle_seconds += seconds
            rss.append(peak)
            if index == 0:
                print("\n".join(log))
    print(f"\n{args.runs} fresh processes. Latencies in ms, pooled over runs.")
    print(f"{'operation':<10} {'n':>4}  {'input->present p50 / p95 / max':<34} {'frame-start->present p50 / p95':<32} {'draw p50'}")
    for kind in KINDS:
        rows = pooled[kind]
        if not rows:
            continue
        a, b, c = zip(*rows)
        print(
            f"{kind:<10} {len(rows):>4}  "
            f"{statistics.median(a):6.1f} / {percentile(a, .95):6.1f} / {max(a):6.1f}"
            f"{'':<10}{statistics.median(b):6.1f} / {percentile(b, .95):6.1f}"
            f"{'':<12}{statistics.median(c):5.1f}"
        )
    print(f"inputs with no answering frame: {missed}")
    print(f"idle: {idle_draws} frames drawn in {idle_seconds:.0f} s of idle with a populated catalog")
    print(f"peak resident memory per run: {', '.join(f'{r / 1048576:.0f} MB' for r in rss)}")
    if missed:
        sys.exit(1)


if __name__ == "__main__":
    main()
