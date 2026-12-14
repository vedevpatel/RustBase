#!/usr/bin/env python3
"""Benchmark RustBase builds the same way every time. Standard library only.

Usage:
  scripts/bench.py launch BIN [-n 30] [-- APP ARGS]
  scripts/bench.py idle   BIN [-n 5] [--warm 8] [--secs 20] [-- APP ARGS]
  scripts/bench.py scroll BIN [-n 3] [--secs 10] [-- APP ARGS]
  scripts/bench.py matrix BIN [BIN ...] [--quick]

launch  Fresh processes with `--script launch`; launch to first frame p50/p95.
idle    Waits `--warm` seconds after launch, then measures average CPU over
        `--secs` seconds and the physical footprint with macOS `footprint`,
        split into GPU (IOSurface, IOAccelerator), malloc and other.
scroll  `--script diagonal:S:I`; CPU and footprint while scrolling, and the
        footprint 8 s after the scroll ends.
        Works on untraced builds, so it compares builds without the profiler.
matrix  launch, idle and scroll for narrow, wide and wide at the last row, for
        each binary, as one table. `--quick` uses fewer samples.

Build BIN with `cargo build --release --locked` and copy it aside to compare
builds. Keep the display, scaling, power source and Low Power Mode the same
between runs; the report prints them so a mismatch shows.
"""

import argparse
import json
import os
import re
import statistics
import subprocess
import sys
import tempfile
import time

MB = 1_048_576


def machine():
    def run(*cmd):
        try:
            return subprocess.run(cmd, capture_output=True, text=True, timeout=10).stdout.strip()
        except OSError:
            return ""

    pm = run("pmset", "-g")
    batt = run("pmset", "-g", "batt")
    return {
        "model": run("sysctl", "-n", "hw.model"),
        "cpu": run("sysctl", "-n", "machdep.cpu.brand_string"),
        "os": "macOS " + run("sw_vers", "-productVersion"),
        "low power mode": bool(re.search(r"lowpowermode\s+1", pm)),
        "power": "battery" if "Battery Power" in batt else "AC",
    }


def pct(xs, p):
    xs = sorted(xs)
    return xs[min(len(xs) - 1, int(p * len(xs)))]


def cpu_seconds(pid):
    """Total user+system CPU time of a process, from `ps` (10 ms resolution)."""
    out = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True).stdout
    parts = out.strip().replace("-", ":").split(":")
    if not parts or not parts[-1]:
        raise RuntimeError(f"process {pid} exited early")
    secs = 0.0
    for part in parts:
        secs = secs * 60 + float(part)
    return secs


def footprint(pid):
    """Physical footprint in bytes, total and by group, via `footprint -j`."""
    with tempfile.NamedTemporaryFile(suffix=".json", delete=False) as f:
        path = f.name
    try:
        subprocess.run(["footprint", "-p", str(pid), "-j", path], capture_output=True, timeout=60)
        proc = json.load(open(path))["processes"][0]
    finally:
        os.unlink(path)
    groups = {"gpu": 0, "malloc": 0, "other": 0}
    cats = {}
    for name, c in proc["categories"].items():
        dirty = c.get("dirty", 0) + c.get("swapped", 0)
        cats[name] = dirty
        if name.startswith(("IOSurface", "IOAccelerator")):
            groups["gpu"] += dirty
        elif name.startswith("MALLOC"):
            groups["malloc"] += dirty
        else:
            groups["other"] += dirty
    peak = None
    vm = subprocess.run(["vmmap", "--summary", str(pid)], capture_output=True, text=True).stdout
    m = re.search(r"Physical footprint \(peak\):\s+([\d.]+)([KMG])", vm)
    if m:
        peak = float(m.group(1)) * {"K": 1 / 1024, "M": 1, "G": 1024}[m.group(2)]
    return {"total": proc["footprint"], "groups": groups, "categories": cats, "peak_mb": peak}


def spawn(binary, script, args):
    return subprocess.Popen(
        [binary, "--script", script, *args],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
    )


def stop(proc):
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def launch(binary, n, args):
    times, cells = [], []
    for _ in range(n):
        try:
            out = subprocess.run(
                [binary, "--script", "launch", *args], capture_output=True, text=True, timeout=30
            ).stderr
        except subprocess.TimeoutExpired:
            # GPUI draws nothing while the display sleeps or the window is
            # covered; retry once rather than lose the run.
            print("  launch timed out; is the display asleep? retrying", file=sys.stderr)
            out = subprocess.run(
                [binary, "--script", "launch", *args], capture_output=True, text=True, timeout=30
            ).stderr
        m = re.search(r"launch: first frame in ([\d.]+)(ms|s|µs)", out)
        if not m:
            raise RuntimeError(f"no launch line from {binary}:\n{out}")
        times.append(ms(m))
        c = re.search(r"launch: first cells in ([\d.]+)(ms|s|µs)", out)
        if c:
            cells.append(ms(c))
        time.sleep(0.5)
    out = {"n": n, "p50_ms": pct(times, 0.5), "p95_ms": pct(times, 0.95), "min_ms": min(times)}
    if cells:
        out["cells_p50_ms"] = pct(cells, 0.5)
        out["cells_p95_ms"] = pct(cells, 0.95)
    return out


def ms(m):
    return float(m.group(1)) * {"s": 1000, "ms": 1, "µs": 0.001}[m.group(2)]


def idle(binary, n, warm, secs, args):
    runs = []
    for _ in range(n):
        proc = spawn(binary, f"idle:{int(warm + secs + 30)}", args)
        try:
            time.sleep(warm)
            c0, t0 = cpu_seconds(proc.pid), time.monotonic()
            time.sleep(secs)
            c1, t1 = cpu_seconds(proc.pid), time.monotonic()
            fp = footprint(proc.pid)
        finally:
            stop(proc)
        runs.append({"cpu_pct": 100 * (c1 - c0) / (t1 - t0), **fp})
    return summarize(runs)


SETTLE = 8


def scroll(binary, n, secs, args):
    """CPU and footprint while scrolling, then footprint once idle again."""
    runs, settled = [], []
    for _ in range(n):
        proc = spawn(binary, f"diagonal:{secs}:{SETTLE + 30}", args)
        try:
            time.sleep(1.5)
            c0, t0 = cpu_seconds(proc.pid), time.monotonic()
            time.sleep(secs - 2)
            c1, t1 = cpu_seconds(proc.pid), time.monotonic()
            fp = footprint(proc.pid)
            # The script sends a fixed event count, so wait for its report.
            line = ""
            while "diagonal: sent" not in line and proc.poll() is None:
                line = proc.stderr.readline()
            time.sleep(SETTLE)
            settled.append(footprint(proc.pid)["total"] / MB)
        finally:
            stop(proc)
        runs.append({"cpu_pct": 100 * (c1 - c0) / (t1 - t0), **fp})
    out = summarize(runs)
    out["settled_mb"] = statistics.median(settled)
    return out


def summarize(runs):
    med = lambda key: statistics.median(r[key] for r in runs)
    out = {
        "n": len(runs),
        "cpu_pct": med("cpu_pct"),
        "cpu_pct_max": max(r["cpu_pct"] for r in runs),
        "footprint_mb": med("total") / MB,
        "footprint_mb_max": max(r["total"] for r in runs) / MB,
        "peak_mb": statistics.median(r["peak_mb"] for r in runs if r["peak_mb"] is not None)
        if any(r["peak_mb"] is not None for r in runs)
        else None,
    }
    for g in ("gpu", "malloc", "other"):
        out[f"{g}_mb"] = statistics.median(r["groups"][g] for r in runs) / MB
    top = {}
    for r in runs:
        for k, v in r["categories"].items():
            top.setdefault(k, []).append(v)
    out["top"] = sorted(
        ((k, statistics.median(v) / MB) for k, v in top.items()), key=lambda kv: -kv[1]
    )[:6]
    return out


def cells(l):
    if "cells_p50_ms" not in l:
        return ""
    return f" (cells {l['cells_p50_ms']:.0f} / {l['cells_p95_ms']:.0f})"


SCENARIOS = [
    ("empty shell", ["--empty"]),
    ("narrow", ["--grid", "narrow"]),
    ("wide", ["--grid", "wide"]),
    ("wide, last row", ["--grid", "wide", "--row", "999999"]),
]


HEADER = (
    "| Build | Scenario | Launch p50 / p95 (first cells) | Idle footprint (GPU · malloc · other) "
    "| Peak | Idle CPU | Scroll CPU | Scroll footprint | 8 s after scroll |\n"
    "| --- | --- | --- | --- | --- | --- | --- | --- | --- |"
)


def row(b, name, l, i, s):
    return (
        f"| {b} | {name} | {l['p50_ms']:.0f} / {l['p95_ms']:.0f} ms{cells(l)} | "
        f"{i['footprint_mb']:.1f} MB ({i['gpu_mb']:.1f} · {i['malloc_mb']:.1f} · {i['other_mb']:.1f}) | "
        f"{i['peak_mb']:.1f} MB | {i['cpu_pct']:.2f}% | "
        + (
            f"{s['cpu_pct']:.1f}% | {s['footprint_mb']:.1f} MB | {s['settled_mb']:.1f} MB |"
            if s
            else "– | – | – |"
        )
    )


def matrix(binaries, quick):
    n_launch, n_idle, n_scroll = (10, 3, 2) if quick else (30, 5, 3)
    # Rows print as they finish, so an interrupted run keeps what it measured.
    print(HEADER, flush=True)
    for binary in binaries:
        for name, args in SCENARIOS:
            try:
                l = launch(binary, n_launch, args)
            except RuntimeError as err:
                # Older builds lack some options, such as --empty.
                print(f"  skip {os.path.basename(binary)} · {name}: {err}", file=sys.stderr)
                continue
            i = idle(binary, n_idle, 8, 20, args)
            s = scroll(binary, n_scroll, 10, args) if name != "empty shell" else None
            print(row(os.path.basename(binary), name, l, i, s), flush=True)
    print(f"\nSamples: launch {n_launch}, idle {n_idle} × 20 s after 8 s warm-up, scroll {n_scroll} × 10 s. Medians.")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("mode", choices=["launch", "idle", "scroll", "matrix"])
    p.add_argument("binaries", nargs="+")
    p.add_argument("-n", type=int)
    p.add_argument("--warm", type=float, default=8)
    p.add_argument("--secs", type=int, default=20)
    p.add_argument("--quick", action="store_true")
    argv = sys.argv[1:]
    app_args = []
    if "--" in argv:
        ix = argv.index("--")
        argv, app_args = argv[:ix], argv[ix + 1 :]
    a = p.parse_args(argv)

    info = machine()
    print("machine: " + ", ".join(f"{k} {v}" for k, v in info.items()), file=sys.stderr)
    if info["low power mode"]:
        print("warning: Low Power Mode is on; frame rate is capped", file=sys.stderr)

    if a.mode == "matrix":
        matrix(a.binaries, a.quick)
        return
    binary = a.binaries[0]
    if a.mode == "launch":
        result = launch(binary, a.n or 30, app_args)
    elif a.mode == "idle":
        result = idle(binary, a.n or 5, a.warm, a.secs, app_args)
    else:
        result = scroll(binary, a.n or 3, a.secs if a.secs != 20 else 10, app_args)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
