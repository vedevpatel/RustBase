#!/usr/bin/env python3
"""Native presentation of pages shown from the page cache (P2.1b.2).

Reads traces from `rustbase --script postgres-fixture --trace FILE` and, for
each page request, finds the frame that drew the page's first cell and the
present that followed it:

- input to presentation: from "postgres page requested" to the end of that
  present;
- frame start to presentation: from the start of that draw to the end of
  that present.

Requests answered by "postgres page cache hit" are reported apart from
those that read the server. A request whose page was replaced before it was
drawn (the fixture moves on at once) has no frame and is counted as
skipped.

    python3 scripts/trace-page-cache.py run-1.json run-2.json ...
"""

import json
import statistics
import sys


def percentile(values, q):
    if not values:
        return None
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, round((len(ordered) - 1) * q))]


def steps(trace):
    events = trace["traceEvents"]
    marks = sorted(
        (event["ts"], event["name"])
        for event in events
        if event["name"].startswith("postgres page ")
    )
    draws = sorted(
        (event["ts"], event["ts"] + event["dur"]) for event in events if event["name"] == "draw"
    )
    presents = sorted(
        event["ts"] + event["dur"] for event in events if event["name"] == "present"
    )
    requests = [ts for ts, name in marks if name == "postgres page requested"]
    for index, requested in enumerate(requests):
        until = requests[index + 1] if index + 1 < len(requests) else float("inf")
        inside = [(ts, name) for ts, name in marks if requested <= ts < until]
        hit = any(name == "postgres page cache hit" for _, name in inside)
        cell = next((ts for ts, name in inside if name == "postgres page first cell drawn"), None)
        if cell is None:
            yield hit, None, None
            continue
        draw = next(((start, end) for start, end in draws if start <= cell <= end), None)
        if draw is None:
            yield hit, None, None
            continue
        present = next((end for end in presents if end >= draw[1]), None)
        if present is None:
            yield hit, None, None
            continue
        yield hit, (present - requested) / 1000, (present - draw[0]) / 1000


def main():
    rows = {True: [], False: []}
    skipped = {True: 0, False: 0}
    machine = None
    for path in sys.argv[1:]:
        trace = json.loads(open(path).read())
        machine = trace.get("otherData", machine)
        for hit, to_present, frame in steps(trace):
            if to_present is None:
                skipped[hit] += 1
            else:
                rows[hit].append((to_present, frame))
    if machine:
        print(
            f'{len(sys.argv) - 1} traces; {machine.get("cpu")}; refresh {machine.get("refresh interval")}; '
            f'low power mode {machine.get("low power mode")}'
        )
    print("| Requests | n (skipped) | input→present p50 / p95 ms | frame-start→present p50 / p95 ms |")
    print("| --- | --- | --- | --- |")
    for hit, label in ((True, "cache hit"), (False, "server read")):
        values = rows[hit]
        first = [value[0] for value in values]
        second = [value[1] for value in values]
        fmt = lambda v: "–" if v is None else f"{v:.1f}"
        print(
            f"| {label} | {len(values)} ({skipped[hit]}) | {fmt(percentile(first, 0.5))} / "
            f"{fmt(percentile(first, 0.95))} | {fmt(percentile(second, 0.5))} / "
            f"{fmt(percentile(second, 0.95))} |"
        )
        if values:
            print(f"<!-- {label} input→present: {sorted(round(v, 1) for v in first)} -->")


if __name__ == "__main__":
    main()
