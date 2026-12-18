#!/usr/bin/env python3
"""Measure RustBase's PostgreSQL operations under simulated network latency.

Builds the release test binary with the `trace` feature, runs the headless
benchmark (`postgres::latency::bench::latency_baseline`) inside
`scripts/check-postgres.sh` with the realistic workload fixture, then writes
`raw.jsonl`, `results.json` and `results.md` to a new output directory.

    python3 scripts/bench-latency.py --out /tmp/latency-baseline
    python3 scripts/bench-latency.py --out DIR --rtt 0,50,200 --samples 5 \\
        --workloads calibrate,pages --seed 7 --time-limit 240

No window is opened. The relay adds the round trip in-process; no admin
rights are needed. Nothing is asserted on timing: the report is evidence.
"""

import argparse
import hashlib
import json
import os
import platform
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TEST = "postgres::latency::bench::latency_baseline"

# Sequential network dependencies counted from the source and the protocol,
# for comparison with the measured slopes. See the PR for the derivation.
THEORETICAL = {
    "calibrate.connect": 7,  # simulated TCP 1, SSLRequest 1, TLS 1.2 2, SCRAM 3
    "calibrate.query": 1,
    "calibrate.sequential5": 5,
    "calibrate.pipelined5": 1,
    "calibrate.large": 1,
    "connect": 14,  # 7 to log in, then settings, BEGIN, 2 × (prepare, run), COMMIT
    # P2.1a: a read with the table's metadata cached is one flight (BEGIN,
    # rows, COMMIT and the metadata check, pipelined); a first visit reads
    # the metadata first. Before P2.1a every read took 6.
    "page.first": 2,
    "page.next": 1,
    "page.previous": 1,
    "page.refresh": 1,
    "page.switch": 2,
    "page.reopen": 1,
    # P2.1d: a full value by key is one flight (BEGIN and settings, DECLARE
    # with the key's parameters, FETCH and the checks, COMMIT, pipelined).
    "value.orders": 1,
    "value.users": 1,
    # P2.1b.1: keyset pages read through a DECLARE with the cursor's values
    # as parameters, pipelined like a value load; a cold open reads the
    # columns first.
    "keyset.open": 2,
    "keyset.next": 1,
    "keyset.previous": 1,
    "keyset.refresh": 1,
    "keyset.last": 1,
    "keyset.first": 1,
}
# Operations whose round trips are known exactly: they calibrate the relay.
CALIBRATION = ("calibrate.query", "calibrate.sequential5", "calibrate.pipelined5", "calibrate.large")
ORDER = list(THEORETICAL)
SMALL = 100  # below this many samples a p95 is indicative only


def percentile(values, q):
    """Inclusive percentile (q in 0..100) of a non-empty list."""
    values = sorted(values)
    if len(values) == 1:
        return values[0]
    position = (len(values) - 1) * q / 100
    low = int(position)
    high = min(low + 1, len(values) - 1)
    return values[low] + (values[high] - values[low]) * (position - low)


def fit(points):
    """Least-squares line through (x, y) points: slope, intercept, r²."""
    if len({x for x, _ in points}) < 2:
        return None
    n = len(points)
    mean_x = sum(x for x, _ in points) / n
    mean_y = sum(y for _, y in points) / n
    sxx = sum((x - mean_x) ** 2 for x, _ in points)
    sxy = sum((x - mean_x) * (y - mean_y) for x, y in points)
    slope = sxy / sxx
    intercept = mean_y - slope * mean_x
    total = sum((y - mean_y) ** 2 for _, y in points)
    residual = sum((y - (intercept + slope * x)) ** 2 for x, y in points)
    r2 = 1.0 if total == 0 else 1 - residual / total
    return {"slope": slope, "intercept_ms": intercept, "r2": r2}


def key(record):
    """'direct' or the added RTT in ms."""
    return "direct" if record["path"] == "direct" else record["rtt_ms"]


def summarise(records):
    """Aggregates the benchmark's JSON lines into the report's numbers."""
    meta = next((r for r in records if r["type"] == "meta"), {})
    end = next((r for r in records if r["type"] == "end"), {})
    checks = [r for r in records if r["type"] == "check"]
    samples = [r for r in records if r["type"] == "sample"]
    errors = [r for r in samples if "error" in r]
    good = [r for r in samples if "error" not in r]

    cells = {}
    for record in good:
        cells.setdefault((record["op"], key(record)), []).append(record)

    def median_of(rows, field):
        values = [row[field] for row in rows if field in row]
        return statistics.median(values) if values else None

    table = {}
    for (op, where), rows in cells.items():
        ms = [row["ms"] for row in rows]
        table.setdefault(op, {})[str(where)] = {
            "n": len(ms),
            "p50_ms": statistics.median(ms),
            "p95_ms": percentile(ms, 95),
            "min_ms": min(ms),
            "max_ms": max(ms),
            "db_ms": median_of(rows, "db_ms"),
            "decode_ms": median_of(rows, "decode_ms"),
            "handshake_ms": median_of(rows, "handshake_ms"),
            "catalog_ms": median_of(rows, "catalog_ms"),
            "exchanges": median_of(rows, "exchanges"),
            "turnaround_ms": median_of(rows, "turnaround_ms"),
            "bytes_down": median_of(rows, "bytes_down"),
            "flights": median_of(rows, "flights"),
        }

    # Measured round trips: the slope of latency against the added RTT,
    # over every relayed sample.
    slopes = {}
    for op in {record["op"] for record in good}:
        points = [(r["rtt_ms"], r["ms"]) for r in good if r["op"] == op and r["path"] == "relay"]
        line = fit(points)
        if line:
            slopes[op] = line
        for part in ("handshake_ms", "catalog_ms"):
            points = [(r["rtt_ms"], r[part]) for r in good
                      if r["op"] == op and r["path"] == "relay" and part in r]
            line = fit(points)
            if line:
                slopes[f"{op}:{part[:-3]}"] = line

    # Calibration: the added time per known round trip, against the request.
    calibration = []
    for op in CALIBRATION:
        trips = THEORETICAL[op]
        base = table.get(op, {}).get("0")
        for where, cell in sorted(
            ((w, c) for w, c in table.get(op, {}).items() if w not in ("direct", "0")),
            key=lambda item: int(item[0]),
        ):
            if base:
                calibration.append({
                    "op": op, "requested_rtt_ms": int(where), "round_trips": trips,
                    "measured_rtt_ms": (cell["p50_ms"] - base["p50_ms"]) / trips,
                    "n": cell["n"],
                })
    relay_overhead = {}
    for op, cells_for_op in table.items():
        if "direct" in cells_for_op and "0" in cells_for_op:
            relay_overhead[op] = cells_for_op["0"]["p50_ms"] - cells_for_op["direct"]["p50_ms"]

    # The metadata cache, summed over every read of each operation.
    cache = {}
    for record in good:
        if "cache" not in record:
            continue
        totals = cache.setdefault(record["op"], {
            "reads": 0, "hits": 0, "misses": 0, "invalidations": 0, "evictions": 0,
            "max_entries": 0, "max_bytes": 0})
        totals["reads"] += 1
        for field in ("hits", "misses", "invalidations", "evictions"):
            totals[field] += record["cache"][field]
        totals["max_entries"] = max(totals["max_entries"], record["cache"]["entries"])
        totals["max_bytes"] = max(totals["max_bytes"], record["cache"]["bytes"])

    return {
        "meta": meta,
        "end": end,
        "cache": cache,
        "checks": checks,
        "errors": errors,
        "table": table,
        "slopes": slopes,
        "calibration": calibration,
        "relay_overhead_ms": relay_overhead,
    }


def fmt(value, digits=1):
    return "–" if value is None else f"{value:.{digits}f}"


def markdown(summary, run):
    lines = ["# PostgreSQL latency baseline", ""]
    meta = summary["meta"]
    lines += [
        f"- Commit `{run['commit']}`{' (dirty)' if run['dirty'] else ''}; test binary sha256 `{run['binary_sha256'][:16]}…`",
        f"- Machine: {run['machine']}; macOS {run['os']}; power: {run['power']}; Low Power Mode: {run['low_power_mode']}",
        f"- PostgreSQL {meta.get('server_version', '?')} (local fixture, realistic workloads); TLS end to end through the relay",
        f"- Added RTTs {meta.get('rtts_ms')} ms; {meta.get('samples')} rounds; seed {meta.get('seed')}; network jitter {meta.get('jitter_ms')} ms",
        f"- Benchmark time {fmt(summary['end'].get('elapsed_s'))} s; skipped blocks: {len(summary['end'].get('skipped', []))}; errors: {len(summary['errors'])}",
        f"- Every percentile here comes from fewer than {SMALL} samples and is indicative only.",
        "",
        "## Checks",
        "",
        "| Check | Result | Detail |",
        "| --- | --- | --- |",
    ]
    for check in summary["checks"]:
        detail = str(check.get("detail", "")).replace("|", "\\|")
        lines.append(f"| {check['name']} | {'pass' if check['ok'] else 'FAIL'} | {detail} |")

    lines += ["", "## Relay calibration (added time per known round trip, p50)", "",
              "| Operation | Round trips | " + " | ".join(
                  f"{rtt} ms" for rtt in meta.get("rtts_ms", []) if rtt) + " |",
              "| --- | --- | " + " | ".join("---" for rtt in meta.get("rtts_ms", []) if rtt) + " |"]
    for op in CALIBRATION:
        row = {c["requested_rtt_ms"]: c for c in summary["calibration"] if c["op"] == op}
        cells = [fmt(row[r]["measured_rtt_ms"]) if r in row else "–"
                 for r in meta.get("rtts_ms", []) if r]
        lines.append(f"| {op} | {THEORETICAL[op]} | " + " | ".join(cells) + " |")
    overhead = summary["relay_overhead_ms"]
    if overhead:
        lines += ["", "Relay at 0 ms minus direct, p50 (ms): " + ", ".join(
            f"{op} {fmt(value, 2)}" for op, value in sorted(overhead.items()))]

    lines += ["", "## Sequential round trips", "",
              "Measured = slope of latency against added RTT (least squares over every sample). "
              "Observed = relay exchanges at 0 ms (server bursts after client bytes; not round trips "
              "for pipelined traffic). Theoretical = counted from source.", "",
              "| Operation | Measured | r² | Observed | Theoretical |", "| --- | --- | --- | --- | --- |"]
    for op in ORDER + sorted(k for k in summary["slopes"] if ":" in k):
        line = summary["slopes"].get(op)
        if not line:
            continue
        observed = summary["table"].get(op.split(":")[0], {}).get("0", {}).get("exchanges")
        observed = "–" if ":" in op else fmt(observed, 0)
        theory = THEORETICAL.get(op, "–")
        lines.append(f"| {op} | {line['slope']:.2f} | {line['r2']:.4f} | {observed} | {theory} |")

    rtts = [str(r) for r in meta.get("rtts_ms", [])]
    lines += ["", "## Latency p50 (ms), n per cell in brackets", "",
              "| Operation | direct | " + " | ".join(f"+{r} ms" for r in rtts) + " |",
              "| --- | --- | " + " | ".join("---" for _ in rtts) + " |"]
    for op in ORDER:
        cells = summary["table"].get(op)
        if not cells:
            continue
        row = [f"{fmt(cells[w]['p50_ms'])} ({cells[w]['n']})" if w in cells else "–"
               for w in ["direct"] + rtts]
        lines.append(f"| {op} | " + " | ".join(row) + " |")

    lines += ["", "## Where the time goes (p50 ms)", "",
              "Database request = total minus client decode. Server turnaround is what the relay "
              "saw between the last client bytes and the first answer on the server side: it "
              "includes PostgreSQL's execution, protocol and TLS work and loopback, so it is not "
              "pure execution time. Network = measured slope × added RTT. Model update and "
              "presentation are not measured headless (see Performance lab for the window-based "
              "0 ms numbers).", "",
              "| Operation | RTT | Total | Database request | Client decode | Server turnaround | Network (est.) |",
              "| --- | --- | --- | --- | --- | --- | --- |"]
    for op in ORDER:
        cells = summary["table"].get(op, {})
        slope = summary["slopes"].get(op, {}).get("slope")
        for where in ("0", "100"):
            cell = cells.get(where)
            if not cell:
                continue
            network = None if slope is None else slope * int(where)
            lines.append(
                f"| {op} | +{where} | {fmt(cell['p50_ms'])} | {fmt(cell['db_ms'])} | "
                f"{fmt(cell['decode_ms'], 2)} | {fmt(cell['turnaround_ms'])} | {fmt(network)} |")
    if summary.get("cache"):
        lines += ["", "## Metadata cache", "",
                  "Summed over every read of each operation, direct and relayed. Flights = "
                  "groups of requests sent together, each waiting one round trip (p50).", "",
                  "| Operation | Reads | Hits | Misses | Invalidations | Evictions | Flights | "
                  "Entries (max) | Bytes (max) |",
                  "| --- | --- | --- | --- | --- | --- | --- | --- | --- |"]
        for op in ORDER:
            totals = summary["cache"].get(op)
            if not totals:
                continue
            flights = summary["table"].get(op, {}).get("0", {}).get("flights")
            lines.append(
                f"| {op} | {totals['reads']} | {totals['hits']} | {totals['misses']} | "
                f"{totals['invalidations']} | {totals['evictions']} | {fmt(flights, 0)} | "
                f"{totals['max_entries']} | {totals['max_bytes']} |")
    if summary["errors"]:
        lines += ["", "## Errors", ""]
        for error in summary["errors"][:20]:
            lines.append(f"- {error['op']} at {key(error)}: {error['error']}")
    return "\n".join(lines) + "\n"


def command(*args):
    try:
        return subprocess.run(args, capture_output=True, text=True, check=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return "unknown"


def describe_run(binary):
    power = command("pmset", "-g", "batt").splitlines()
    low_power = "unknown"
    for line in command("pmset", "-g").splitlines():
        if "lowpowermode" in line:
            low_power = "on" if line.split()[-1] == "1" else "off"
    return {
        "commit": command("git", "-C", str(ROOT), "rev-parse", "HEAD"),
        "dirty": bool(command("git", "-C", str(ROOT), "status", "--porcelain").strip()),
        # Relative to the checkout, so reports carry no home directory.
        "binary": str(Path(binary).resolve().relative_to(ROOT))
        if Path(binary).resolve().is_relative_to(ROOT) else Path(binary).name,
        "binary_sha256": hashlib.sha256(Path(binary).read_bytes()).hexdigest(),
        "machine": " · ".join([
            command("sysctl", "-n", "hw.model"),
            command("sysctl", "-n", "machdep.cpu.brand_string"),
            f"{int(command('sysctl', '-n', 'hw.memsize') or 0) // 2**30} GiB"
            if command("sysctl", "-n", "hw.memsize").isdigit() else "unknown",
        ]),
        "os": command("sw_vers", "-productVersion") or platform.platform(),
        "power": power[0].replace("Now drawing from ", "").strip("'") if power else "unknown",
        "low_power_mode": low_power,
    }


def build():
    output = subprocess.run(
        ["cargo", "test", "--release", "--locked", "--features", "trace", "--no-run",
         "--message-format=json"],
        cwd=ROOT, capture_output=True, text=True, check=True,
    ).stdout
    for line in output.splitlines():
        message = json.loads(line)
        if (message.get("reason") == "compiler-artifact" and message.get("executable")
                and message["profile"]["test"] and "bin" in message["target"]["kind"]):
            return message["executable"]
    raise SystemExit("cargo did not report the test binary")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--out", required=True, type=Path, help="new output directory")
    parser.add_argument("--rtt", default="0,20,50,100,200", help="added RTTs in ms")
    parser.add_argument("--samples", type=int, default=3, help="rounds over every RTT")
    parser.add_argument("--workloads", default="calibrate,connect,pages")
    parser.add_argument("--seed", type=int, default=42)
    parser.add_argument("--jitter-ms", type=int, default=0, help="optional network jitter")
    parser.add_argument("--time-limit", type=int, default=280,
                        help="seconds of benchmarking; later blocks are skipped")
    parser.add_argument("--binary", help="a test binary already built with --features trace")
    args = parser.parse_args()

    if args.out.exists() and any(args.out.iterdir()):
        raise SystemExit(f"{args.out} is not empty; choose a new directory")
    args.out.mkdir(parents=True, exist_ok=True)
    binary = args.binary or build()
    run = describe_run(binary)
    raw = args.out / "raw.jsonl"
    env = dict(os.environ)
    env.setdefault("LC_ALL", "en_US.UTF-8")
    env.update({
        "RUSTBASE_FIXTURE_WORKLOADS": "realistic",
        "RUSTBASE_LATENCY_OUT": str(raw.resolve()),
        "RUSTBASE_LATENCY_RTTS": args.rtt,
        "RUSTBASE_LATENCY_SAMPLES": str(args.samples),
        "RUSTBASE_LATENCY_WORKLOADS": args.workloads,
        "RUSTBASE_LATENCY_SEED": str(args.seed),
        "RUSTBASE_LATENCY_JITTER_MS": str(args.jitter_ms),
        "RUSTBASE_LATENCY_LIMIT_S": str(args.time_limit),
    })
    started = time.monotonic()
    with open(args.out / "run.log", "w") as log:
        result = subprocess.run(
            [str(ROOT / "scripts/check-postgres.sh"), binary, TEST,
             "--exact", "--ignored", "--nocapture", "--test-threads=1"],
            cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT,
            timeout=args.time_limit + 180,
        )
    run["wall_s"] = time.monotonic() - started
    if result.returncode != 0 or not raw.exists():
        raise SystemExit(f"benchmark failed (exit {result.returncode}); see {args.out / 'run.log'}")
    records = [json.loads(line) for line in raw.read_text().splitlines() if line.strip()]
    summary = summarise(records)
    summary["run"] = run
    (args.out / "results.json").write_text(json.dumps(summary, indent=2) + "\n")
    report = markdown(summary, run)
    (args.out / "results.md").write_text(report)
    print(report)
    failed = [check["name"] for check in summary["checks"] if not check["ok"]]
    if failed:
        print(f"checks failed: {', '.join(failed)}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
