#!/usr/bin/env python3
"""Time project switching from a key press to the first correct presented frame.

Runs `--script switcher-bench` in fresh processes. Each trace pairs every input
marker with the marker a view emits when it draws the content that input should
produce (the right query and selected row, or the right project and its cached
tables). The latency is measured to the end of the first `present` after that
draw, as in bench-postgres.py. The draw-only column stops when the frame is
drawn, which leaves out the wait for the display to take the frame.

The driver marks every attempt at a round as clean or disturbed (something
other than the driver changed the window, or a frame needed for a sample never
came). Inputs in disturbed attempts are left out of the samples, and every one
is listed with its reason. The script exits non-zero if any attempt was
disturbed, after printing everything, so a result with exclusions is never
mistaken for a clean one.

Several binaries can be given to compare builds. Their runs alternate, so slow
drift on the machine falls on each build alike.

An input that no frame answered also fails the run: a missing frame is a
missed measurement, not a fast one. The full report is printed first.

The benchmark brings its window to the front each round and drops keys it did
not send. Leave the keyboard alone while it runs.
"""

import argparse
import json
from pathlib import Path
import statistics
import subprocess
import sys
from tempfile import TemporaryDirectory

TARGET_MS = 16.0
ATTEMPT = "bench attempt "

KINDS = [
    ("Open (Cmd-K to palette)", "switcher input: open", "switcher drawn: open"),
    ("Filter (key to narrowed list)", "switcher input: filter", "switcher drawn: filter"),
    ("Switch, first visit, cached tables", "project input: cold", "project drawn: cold"),
    ("Switch, pane already open", "project input: warm", "project drawn: warm"),
]


def attempts(events):
    """Returns (clean windows, disturbed windows with their reasons)."""
    marks = sorted(
        (event["ts"], event["name"]) for event in events if event["name"].startswith(ATTEMPT)
    )
    clean, disturbed = [], []
    begun = None
    for ts, name in marks:
        what = name[len(ATTEMPT):]
        if what.startswith("begin"):
            begun = ts
        elif begun is None:
            raise ValueError(f"attempt ended without beginning: {name}")
        elif what.startswith("clean"):
            clean.append((begun, ts))
            begun = None
        elif what.startswith("disturbed"):
            disturbed.append(((begun, ts), what.split(": ", 1)[1]))
            begun = None
    if begun is not None:
        raise ValueError("the last attempt never finished")
    return clean, disturbed


def samples(trace):
    events = trace["traceEvents"]
    draws = [event for event in events if event["name"] == "draw"]
    presents = [event for event in events if event["name"] == "present"]

    def containing_draw(at):
        return next(
            event
            for event in draws
            if event["ts"] <= at <= event["ts"] + event["dur"]
        )

    clean, disturbed = attempts(events)

    def kept(ts):
        return any(begin <= ts <= end for begin, end in clean)

    # An input is answered by the first matching frame before the next input.
    marks = sorted(
        (event["ts"], event["name"])
        for event in events
        if event["name"].startswith(("switcher input", "switcher drawn", "project input", "project drawn"))
        and kept(event["ts"])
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
            draw = containing_draw(at)
            draw_end = draw["ts"] + draw["dur"]
            present_end = min(
                event["ts"] + event["dur"] for event in presents if event["ts"] >= draw_end
            )
            pairs.append(
                ((draw_end - start) / 1000, (present_end - start) / 1000, draw["dur"] / 1000)
            )
        result[label] = pairs
        unanswered[label] = missed
        if not pairs:
            raise ValueError(f"{label}: no input was answered by a presented frame")
    if trace["otherData"]["journal entries lost"] != "0":
        raise ValueError("GPUI lost trace events during the benchmark")
    return result, unanswered, len(clean), [reason for _, reason in disturbed]


def percentile(values, q):
    if len(values) == 1:
        return values[0]
    return statistics.quantiles(values, n=100, method="inclusive")[q - 1]


def failures(results):
    """Why a result cannot be accepted, one line each. Empty means accepted."""
    found = []
    for binary, entry in results.items():
        if entry["disturbed"]:
            found.append(
                f"{binary}: {len(entry['disturbed'])} attempts were disturbed (excluded and repeated)"
            )
        missed = {step: n for step, n in entry["unanswered"].items() if n}
        if missed:
            detail = ", ".join(f"{step}: {n}" for step, n in missed.items())
            found.append(f"{binary}: inputs no frame answered ({detail})")
    return found


def run_binary(binary, index, directory):
    path = Path(directory) / f"{binary.stem}-{index}.json"
    process = subprocess.run(
        [str(binary.resolve()), "--script", "switcher-bench", "--trace", str(path)],
        capture_output=True,
        text=True,
        timeout=300,
    )
    if process.returncode:
        raise SystemExit(f"{binary}: {process.stderr}")
    return json.loads(path.read_text())


def report(label, results, runs):
    print(f"### {label}")
    print()
    print("| Step | Samples | Unanswered | Draw call median | Drawn p50 | Presented p50 | Presented p95 | Max | Missed (>= 16 ms) |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for step, pairs in results["pooled"].items():
        drawn = [d for d, _, _ in pairs]
        presented = [p for _, p, _ in pairs]
        draw_call = [c for _, _, c in pairs]
        over = sum(1 for value in presented if value >= TARGET_MS)
        print(
            f"| {step} | {len(pairs)} | {results['unanswered'][step]} | "
            f"{statistics.median(draw_call):.2f} | {statistics.median(drawn):.2f} | "
            f"{statistics.median(presented):.2f} | {percentile(presented, 95):.2f} | "
            f"{max(presented):.2f} | {over} |"
        )
    print()
    print(
        f"Clean rounds: {results['clean']} over {runs} runs. "
        f"Unanswered inputs: {sum(results['unanswered'].values())}. "
        f"Disturbed attempts left out and repeated: {len(results['disturbed'])}."
    )
    for reason in results["disturbed"]:
        print(f"- {reason}")
    print()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binaries", type=Path, nargs="+", help="macOS release binaries built with trace")
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")

    results = {
        binary: {
            "pooled": {label: [] for label, _, _ in KINDS},
            "unanswered": {label: 0 for label, _, _ in KINDS},
            "clean": 0,
            "disturbed": [],
        }
        for binary in args.binaries
    }
    print("Benchmark running: keep the keyboard and mouse still.", file=sys.stderr)
    with TemporaryDirectory(prefix="rustbase-switcher-bench-") as directory:
        for index in range(args.runs):
            for binary in args.binaries:
                trace = run_binary(binary, index, directory)
                pairs, missed, clean, disturbed = samples(trace)
                entry = results[binary]
                for label, found in pairs.items():
                    entry["pooled"][label].extend(found)
                    entry["unanswered"][label] += missed[label]
                entry["clean"] += clean
                entry["disturbed"].extend(f"run {index + 1}: {reason}" for reason in disturbed)

    machine = trace["otherData"]
    print(f'{args.runs} fresh {machine["profile"]} processes per build on {machine["cpu"]}, '
          f'{machine["ram GB"]} GiB, {machine["os"]}, viewport {machine["viewport"]}, '
          f'low power mode {machine["low power mode"]}')
    print()
    print(f"Target: under {TARGET_MS:.0f} ms from input to the first correctly presented frame.")
    print()
    print("Times in ms. Draw call is the duration of the draw that showed the content. "
          "Drawn stops when that frame is drawn; Presented adds the wait for the display. "
          "Unanswered counts inputs no frame answered in a kept round.")
    print()
    for binary, entry in results.items():
        report(str(binary), entry, args.runs)
    problems = failures(results)
    if problems:
        print("Not accepted:", file=sys.stderr)
        for problem in problems:
            print(f"- {problem}", file=sys.stderr)
        raise SystemExit(1)

if __name__ == "__main__":
    main()
