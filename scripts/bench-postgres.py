#!/usr/bin/env python3
"""Measure fresh RustBase processes against one disposable PostgreSQL fixture."""

import argparse
import json
from pathlib import Path
import statistics
import subprocess
from tempfile import TemporaryDirectory


def measurements(trace):
    events = trace["traceEvents"]

    def times(name):
        return sorted(event["ts"] for event in events if event["name"] == name)

    def counter(name):
        return next(event["args"]["value"] for event in events if event["name"] == name)

    def presented(cell_at):
        draw_end = next(
            event["ts"] + event["dur"]
            for event in events
            if event["name"] == "draw"
            and event["ts"] <= cell_at <= event["ts"] + event["dur"]
        )
        return min(
            event["ts"] + event["dur"]
            for event in events
            if event["name"] == "present" and event["ts"] >= draw_end
        )

    connect = times("postgres connect requested")[0]
    handshake = times("postgres connected")[0]
    catalog = times("postgres catalog ready")[0]
    requested = times("postgres page requested")
    cells = times("postgres page first cell drawn")
    assert len(requested) >= 3 and len(cells) >= 3, "Missing page timing markers"
    first, following, wide = (presented(cell) for cell in cells[:3])
    wide_sample = times("postgres footprint wide page")[0]
    assert connect <= handshake <= catalog <= requested[0] <= first
    assert requested[1] <= following and requested[2] <= wide
    if trace["otherData"]["journal entries lost"] != "0":
        raise ValueError("GPUI lost trace events during the benchmark")

    footprint_peak = max(
        event["args"]["value"]
        for event in events
        if connect <= event["ts"] <= wide_sample
        and (event["name"] == "footprint MB" or event["name"].startswith("postgres footprint "))
    )
    baseline = counter("postgres footprint before connect")
    return {
        "Connection establishment (ms)": (handshake - connect) / 1000,
        "Catalog discovery (ms)": (catalog - handshake) / 1000,
        "First payload page presented (ms)": (first - requested[0]) / 1000,
        "Next payload page presented (ms)": (following - requested[1]) / 1000,
        "Wide page presented (ms)": (wide - requested[2]) / 1000,
        "App before connect (MiB)": baseline,
        "App after catalog (MiB)": counter("postgres footprint catalog"),
        "App at first page (MiB)": counter("postgres footprint first page"),
        "App at next page (MiB)": counter("postgres footprint next page"),
        "App at wide page (MiB)": counter("postgres footprint wide page"),
        "App peak sampled through wide page (MiB)": footprint_peak,
        "App peak increase over pre-connect (MiB)": footprint_peak - baseline,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="macOS release binary built with trace")
    parser.add_argument("--runs", type=int, default=15)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")

    results = []
    with TemporaryDirectory(prefix="rustbase-postgres-bench-") as directory:
        for index in range(args.runs):
            path = Path(directory) / f"{index}.json"
            process = subprocess.run(
                [str(args.binary.resolve()), "--script", "postgres-fixture", "--trace", str(path)],
                capture_output=True,
                text=True,
                timeout=60,
            )
            if process.returncode:
                raise SystemExit(process.stderr)
            trace = json.loads(path.read_text())
            results.append(measurements(trace))

    machine = trace["otherData"]
    print(f'{args.runs} fresh {machine["profile"]} processes on {machine["cpu"]}, '
          f'{machine["ram GB"]} GiB, {machine["os"]}, viewport {machine["viewport"]}, '
          f'low power mode {machine["low power mode"]}')
    print()
    print("| Stage | Median | p95 |")
    print("| --- | ---: | ---: |")
    for label in results[0]:
        values = [run[label] for run in results]
        p95 = (
            statistics.quantiles(values, n=100, method="inclusive")[94]
            if len(values) > 1
            else values[0]
        )
        print(f"| {label} | {statistics.median(values):.2f} | {p95:.2f} |")


if __name__ == "__main__":
    main()
