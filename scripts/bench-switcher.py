#!/usr/bin/env python3
"""Time project switching from a key press to the first correct presented frame.

Runs `--script switcher-bench` in fresh processes. Each trace pairs every input
marker with the marker a view emits when it draws the content that input should
produce (the right query and selected row, or the right project and its cached
tables). The latency is measured to the end of the first `present` after that
draw, as in bench-postgres.py. The draw-only column stops when the frame is
drawn, which leaves out the wait for the display to take the frame.
"""

import argparse
import json
from pathlib import Path
import statistics
import subprocess
from tempfile import TemporaryDirectory

TARGET_MS = 16.0

KINDS = [
    ("Open (Cmd-K to palette)", "switcher input: open", "switcher drawn: open"),
    ("Filter (key to narrowed list)", "switcher input: filter", "switcher drawn: filter"),
    ("Switch, first visit, cached tables", "project input: cold", "project drawn: cold"),
    ("Switch, pane already open", "project input: warm", "project drawn: warm"),
]


def samples(trace):
    events = trace["traceEvents"]

    def times(name):
        return sorted(event["ts"] for event in events if event["name"] == name)

    draws = [event for event in events if event["name"] == "draw"]
    presents = [event for event in events if event["name"] == "present"]

    def containing_draw(at):
        return next(
            event["ts"] + event["dur"]
            for event in draws
            if event["ts"] <= at <= event["ts"] + event["dur"]
        )

    # An input is answered by the first matching frame before the next input.
    marks = sorted(
        (event["ts"], event["name"])
        for event in events
        if event["name"].startswith(("switcher input", "switcher drawn", "project input", "project drawn"))
    )
    inputs = [(ts, name) for ts, name in marks if " input: " in name]
    result = {}
    unanswered = {}
    for label, input_name, drawn_name in KINDS:
        pairs = []
        missed = 0
        for index, (start, name) in enumerate(inputs):
            if name != input_name:
                continue
            until = inputs[index + 1][0] if index + 1 < len(inputs) else float("inf")
            at = next(
                (ts for ts, n in marks if n == drawn_name and start <= ts < until), None
            )
            if at is None:
                missed += 1
                continue
            draw_end = containing_draw(at)
            present_end = min(
                event["ts"] + event["dur"] for event in presents if event["ts"] >= draw_end
            )
            pairs.append(((draw_end - start) / 1000, (present_end - start) / 1000))
        result[label] = pairs
        unanswered[label] = missed
        if not pairs:
            raise ValueError(f"{label}: no input was answered by a presented frame")
    if trace["otherData"]["journal entries lost"] != "0":
        raise ValueError("GPUI lost trace events during the benchmark")
    return result, unanswered


def percentile(values, q):
    if len(values) == 1:
        return values[0]
    return statistics.quantiles(values, n=100, method="inclusive")[q - 1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="macOS release binary built with trace")
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")

    pooled = {label: [] for label, _, _ in KINDS}
    unanswered = {label: 0 for label, _, _ in KINDS}
    with TemporaryDirectory(prefix="rustbase-switcher-bench-") as directory:
        for index in range(args.runs):
            path = Path(directory) / f"{index}.json"
            process = subprocess.run(
                [str(args.binary.resolve()), "--script", "switcher-bench", "--trace", str(path)],
                capture_output=True,
                text=True,
                timeout=180,
            )
            if process.returncode:
                raise SystemExit(process.stderr)
            trace = json.loads(path.read_text())
            result, missed = samples(trace)
            for label, pairs in result.items():
                pooled[label].extend(pairs)
                unanswered[label] += missed[label]

    machine = trace["otherData"]
    print(f'{args.runs} fresh {machine["profile"]} processes on {machine["cpu"]}, '
          f'{machine["ram GB"]} GiB, {machine["os"]}, viewport {machine["viewport"]}, '
          f'low power mode {machine["low power mode"]}')
    print()
    print(f"Target: under {TARGET_MS:.0f} ms from input to the first correctly presented frame.")
    print()
    print("Times in ms. Drawn stops when the frame is drawn; Presented adds the wait for the display.")
    print()
    print("| Step | Samples | Unanswered | Drawn median | Presented median | p95 | Max | Over target |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for label, pairs in pooled.items():
        drawn = [d for d, _ in pairs]
        presented = [p for _, p in pairs]
        over = sum(1 for value in presented if value >= TARGET_MS)
        print(
            f"| {label} | {len(pairs)} | {unanswered[label]} | {statistics.median(drawn):.2f} | "
            f"{statistics.median(presented):.2f} | {percentile(presented, 95):.2f} | "
            f"{max(presented):.2f} | {over} |"
        )


if __name__ == "__main__":
    main()
