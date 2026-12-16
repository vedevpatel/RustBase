#!/usr/bin/env python3
"""Time project switching from a key press to the first correct presented frame.

Runs `--script switcher-bench` in fresh processes. Each trace pairs every input
marker with the marker a view emits when it draws the content that input should
produce (the right query and selected row, or the right project and its cached
tables). The latency is measured to the end of the first `present` after that
draw, as in bench-postgres.py. Presentation here is the platform submission
recorded by GPUI. Frame start is the beginning of the draw span.

The default v2 methodology uses seeded jitter in the post-key settle.
Use --compare-fixed with one binary to interleave the v1 fixed settling
schedule and v2 on the same build. Use --trace-dir to retain raw traces.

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
from bisect import bisect_left
from contextlib import nullcontext
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
from tempfile import TemporaryDirectory

TARGET_MS = 16.0
RENDER_MS = 8.3
DEFAULT_SEED = 42
SEED_MASK = (1 << 64) - 1
PHASE_BINS = 8
TIMING_MARK = "switcher timing: "
METHODOLOGY = {"fixed": "v1 fixed", "jitter": "v2 jitter"}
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
            end = next(end for begin, end in clean if begin <= start <= end)
            until = min(end, inputs[index + 1][0]) if index + 1 < len(inputs) else end
            at = next(
                (ts for ts, n in marks if n == drawn_name and start <= ts < until), None
            )
            if at is None:
                missed += 1
                continue
            draw = containing_draw(at)
            draw_end = draw["ts"] + draw["dur"]
            # Trace timestamps and durations are independently rounded to 0.1 µs.
            present_end = min(
                (event["ts"] + event["dur"] for event in presents
                 if event["ts"] >= draw_end - 0.11 and event["ts"] + event["dur"] <= until),
                default=None,
            )
            if present_end is None:
                missed += 1
                continue
            pairs.append((
                (draw["ts"] - start) / 1000,
                (present_end - draw["ts"]) / 1000,
                (present_end - start) / 1000,
                draw["dur"] / 1000,
            ))
        result[label] = pairs
        unanswered[label] = missed
    if trace["otherData"]["journal entries lost"] != "0":
        raise ValueError("GPUI lost trace events during the benchmark")
    return result, unanswered, len(clean), [reason for _, reason in disturbed]


def refresh_phases(trace):
    """Estimate dispatch phase using nearby native callbacks in the same trace."""
    events = trace["traceEvents"]
    clean, _ = attempts(events)
    refresh_us = float(trace["otherData"].get("refresh interval ms", 0)) * 1000
    signals = sorted({e["ts"] for e in events if e["name"] == "native frame signal"})
    by_input = {name: [] for _, name, _ in KINDS}
    for event in events:
        name, at = event["name"], event["ts"]
        if name not in by_input or not any(start <= at <= end for start, end in clean):
            continue
        phase = None
        if refresh_us and signals:
            index = bisect_left(signals, at)
            before = signals[index - 1] if index else float("-inf")
            after = signals[index] if index < len(signals) else float("inf")
            interval = after - before
            if 0.8 * refresh_us <= interval <= 1.2 * refresh_us:
                phase = (at - before) / interval
            else:
                nearest = before if at - before < after - at else after
                if abs(at - nearest) <= refresh_us:
                    phase = ((at - nearest) / refresh_us) % 1
        by_input[name].append(phase)
    return {label: by_input[name] for label, name, _ in KINDS}


def report_phases(phases):
    print("Dispatch phase relative to native frame signals, from one refresh to the next.")
    print()
    print("| Step | Covered / dispatches | Counts in eight equal phase bins |")
    print("| --- | ---: | --- |")
    for step, values in [("All inputs", sum(phases.values(), [])), *phases.items()]:
        bins = [0] * PHASE_BINS
        for value in values:
            if value is not None:
                bins[min(int(value * PHASE_BINS), PHASE_BINS - 1)] += 1
        print(f"| {step} | {sum(bins)} / {len(values)} | {', '.join(map(str, bins))} |")
    print()


def percentile(values, q):
    if len(values) == 1:
        return values[0]
    return statistics.quantiles(values, n=100, method="inclusive")[q - 1]


def failures(results):
    """Why a result cannot be accepted, one line each. Empty means accepted."""
    found = []
    for binary, entry in results.items():
        if "pooled" in entry:
            for step, pairs in entry["pooled"].items():
                if not pairs:
                    found.append(f"{binary}: {step}: no input was answered by a presented frame")
        if entry["disturbed"]:
            found.append(
                f"{binary}: {len(entry['disturbed'])} attempts were disturbed (excluded and repeated)"
            )
        missed = {step: n for step, n in entry["unanswered"].items() if n}
        if missed:
            detail = ", ".join(f"{step}: {n}" for step, n in missed.items())
            found.append(f"{binary}: inputs no frame answered ({detail})")
    return found


def run_plan(binaries, runs, seed, compare_fixed):
    for index in range(runs):
        run_seed = (seed + index) & SEED_MASK
        if compare_fixed:
            modes = ("fixed", "jitter") if index % 2 == 0 else ("jitter", "fixed")
            for mode in modes:
                yield index, (binaries[0], mode), run_seed
        else:
            for binary in binaries:
                yield index, (binary, "jitter"), run_seed


def run_binary(binary, mode, seed, path):
    process = subprocess.run(
        [str(binary.resolve()), "--script", "switcher-bench", "--trace", str(path)],
        env=dict(os.environ, RUSTBASE_SWITCHER_SEED=str(seed), RUSTBASE_SWITCHER_TIMING=mode),
        capture_output=True,
        text=True,
        timeout=300,
    )
    if process.returncode:
        raise SystemExit(f"{binary}: {process.stderr}")
    trace = json.loads(path.read_text())
    timing = [e["name"][len(TIMING_MARK):] for e in trace["traceEvents"]
              if e["name"].startswith(TIMING_MARK)]
    if (len(timing) != 1 or not timing[0].startswith(METHODOLOGY[mode] + "; ")
            or not timing[0].endswith(f"; seed {seed}")):
        raise ValueError(f"{binary}: missing or unexpected switcher timing configuration: {timing}")
    return trace, timing[0]


def report(label, results, runs):
    print(f"### {label}")
    print()
    print("Timing by run: " + " | ".join(results["timing"]))
    print("Traced refresh intervals by run (ms): " + ", ".join(results["refresh"]))
    print()
    print("| Step | n | Unanswered | Input → frame start p50 / p95 | "
          "Frame start → present p50 / p95 | Input → present p50 / p95 | "
          "Draw call p50 / p95 | Input → present max | ≥ 16 ms | Frame ≥ 8.3 ms |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")

    def percentiles(values):
        if not values:
            return "—"
        indicative = "*" if len(values) < 100 else ""
        return f"{statistics.median(values):.2f} / {percentile(values, 95):.2f}{indicative}"

    for step, pairs in results["pooled"].items():
        wait, render, presented, draw_call = zip(*pairs) if pairs else ((), (), (), ())
        print(
            f"| {step} | {len(pairs)} | {results['unanswered'][step]} | "
            f"{percentiles(wait)} | {percentiles(render)} | {percentiles(presented)} | "
            f"{percentiles(draw_call)} | {max(presented, default=float('nan')):.2f} | "
            f"{sum(value >= TARGET_MS for value in presented)} | "
            f"{sum(value >= RENDER_MS for value in render)} |"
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
    report_phases(results["phases"])


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binaries", type=Path, nargs="+", help="macOS release binaries built with trace")
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--seed", type=int, default=DEFAULT_SEED,
                        help="base seed (default: %(default)s), incremented per run")
    parser.add_argument("--compare-fixed", action="store_true",
                        help="alternate historical fixed and randomized waits on one binary")
    parser.add_argument("--trace-dir", type=Path, help="retain traces in a new directory")
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    if not 0 <= args.seed <= SEED_MASK:
        parser.error("--seed must be an unsigned 64-bit integer")
    if args.compare_fixed and len(args.binaries) != 1:
        parser.error("--compare-fixed requires exactly one binary")
    if len(set(args.binaries)) != len(args.binaries):
        parser.error("binaries must be distinct")
    if args.trace_dir is not None:
        args.trace_dir.mkdir()

    results = {}
    print("Benchmark running: keep the keyboard and mouse still.", file=sys.stderr)
    output_dir = (nullcontext(args.trace_dir) if args.trace_dir is not None
                  else TemporaryDirectory(prefix="rustbase-switcher-bench-"))
    with output_dir as directory:
        for sequence, (index, (binary, mode), seed) in enumerate(
            run_plan(args.binaries, args.runs, args.seed, args.compare_fixed), 1
        ):
            label = f"{binary} ({METHODOLOGY[mode]})"
            path = Path(directory).resolve() / f"{sequence:03d}-{binary.stem}-{mode}.json"
            trace, timing = run_binary(binary, mode, seed, path)
            pairs, missed, clean, disturbed = samples(trace)
            phases = refresh_phases(trace)
            if label not in results:
                results[label] = {
                    "pooled": {step: [] for step, _, _ in KINDS},
                    "phases": {step: [] for step, _, _ in KINDS},
                    "unanswered": {step: 0 for step, _, _ in KINDS},
                    "timing": [],
                    "refresh": [],
                    "clean": 0,
                    "disturbed": [],
                }
            entry = results[label]
            for step, found in pairs.items():
                entry["pooled"][step].extend(found)
                entry["phases"][step].extend(phases[step])
                entry["unanswered"][step] += missed[step]
            entry["clean"] += clean
            entry["disturbed"].extend(f"run {index + 1}: {reason}" for reason in disturbed)
            entry["timing"].append(timing)
            entry["refresh"].append(trace["otherData"].get("refresh interval ms", "unavailable"))

    machine = trace["otherData"]
    print(f'{args.runs} fresh {machine["profile"]} processes per configuration on {machine["cpu"]}, '
          f'{machine["ram GB"]} GiB, {machine["os"]}, viewport {machine["viewport"]}, '
          f'low power mode {machine["low power mode"]}')
    print()
    print("Times in ms. * p95 indicative when n < 100. "
          "The 16 ms end-to-end and 8.3 ms rendering budgets are for 120 Hz reference hardware.")
    print()
    for label, entry in results.items():
        report(label, entry, args.runs)
    problems = failures(results)
    if problems:
        print("Not accepted:", file=sys.stderr)
        for problem in problems:
            print(f"- {problem}", file=sys.stderr)
        raise SystemExit(1)


if __name__ == "__main__":
    main()
