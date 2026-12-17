"""Regression tests for bench-latency.py's analysis.

Run: python3 -m unittest discover -s scripts -p 'test_*.py'
"""

import importlib.util
import pathlib
import unittest

spec = importlib.util.spec_from_file_location(
    "bench_latency", pathlib.Path(__file__).with_name("bench-latency.py")
)
bl = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bl)

RTTS = [0, 20, 50, 100, 200]


def sample(op, rtt, ms, **extra):
    record = {"type": "sample", "round": 0, "op": op, "ms": ms,
              "path": "direct" if rtt is None else "relay", "rtt_ms": rtt}
    record.update(extra)
    return record


def records(trips_by_op, base=3.0, noise=()):
    """Samples whose latency is `base + trips × RTT`, plus optional noise."""
    out = [{"type": "meta", "server_version": "15", "rtts_ms": RTTS, "samples": 1,
            "seed": 1, "jitter_ms": 0}]
    for op, trips in trips_by_op.items():
        out.append(sample(op, None, base - 0.5))
        for i, rtt in enumerate(RTTS):
            wobble = noise[i % len(noise)] if noise else 0
            out.append(sample(op, rtt, base + trips * rtt + wobble, exchanges=trips))
    out.append({"type": "end", "elapsed_s": 1.0, "skipped": []})
    return out


class Analysis(unittest.TestCase):
    def test_slope_recovers_the_number_of_round_trips(self):
        summary = bl.summarise(records({"connect": 14, "page.first": 6}))
        self.assertAlmostEqual(summary["slopes"]["connect"]["slope"], 14)
        self.assertAlmostEqual(summary["slopes"]["page.first"]["slope"], 6)
        self.assertAlmostEqual(summary["slopes"]["page.first"]["intercept_ms"], 3)
        self.assertAlmostEqual(summary["slopes"]["page.first"]["r2"], 1)

    def test_slope_ignores_direct_samples(self):
        data = records({"page.first": 6})
        data.append(sample("page.first", None, 10_000))
        self.assertAlmostEqual(bl.summarise(data)["slopes"]["page.first"]["slope"], 6)

    def test_noise_lowers_r2_but_not_the_rounded_slope(self):
        summary = bl.summarise(records({"page.first": 6}, noise=(1.5, -2.0, 0.7)))
        line = summary["slopes"]["page.first"]
        self.assertEqual(round(line["slope"]), 6)
        self.assertLess(line["r2"], 1)

    def test_calibration_divides_added_time_by_known_round_trips(self):
        summary = bl.summarise(records({"calibrate.sequential5": 5, "calibrate.query": 1}))
        rows = {(c["op"], c["requested_rtt_ms"]): c for c in summary["calibration"]}
        for rtt in RTTS[1:]:
            self.assertAlmostEqual(rows[("calibrate.sequential5", rtt)]["measured_rtt_ms"], rtt)
            self.assertAlmostEqual(rows[("calibrate.query", rtt)]["measured_rtt_ms"], rtt)
        self.assertAlmostEqual(summary["relay_overhead_ms"]["calibrate.query"], 0.5)

    def test_errors_are_kept_out_of_the_statistics_and_reported(self):
        data = records({"page.next": 6})
        data.append(sample("page.next", 100, 1.0, error="Lost"))
        summary = bl.summarise(data)
        self.assertEqual(len(summary["errors"]), 1)
        self.assertEqual(summary["table"]["page.next"]["100"]["n"], 1)

    def test_percentile_interpolates_inclusively(self):
        self.assertEqual(bl.percentile([5], 95), 5)
        self.assertAlmostEqual(bl.percentile([1, 2, 3, 4, 5], 50), 3)
        self.assertAlmostEqual(bl.percentile([0, 10], 95), 9.5)

    def test_report_names_every_section_and_marks_small_samples(self):
        data = records({"calibrate.query": 1, "page.first": 6})
        data.append({"type": "check", "name": "teardown", "ok": True, "detail": "a|b"})
        run = {"commit": "abc", "dirty": False, "binary_sha256": "0" * 64, "machine": "m",
               "os": "15", "power": "AC", "low_power_mode": "off"}
        report = bl.markdown(bl.summarise(data), run)
        for heading in ("## Checks", "## Relay calibration", "## Sequential round trips",
                        "## Latency p50", "## Where the time goes"):
            self.assertIn(heading, report)
        self.assertIn("indicative only", report)
        self.assertIn("a\\|b", report)


if __name__ == "__main__":
    unittest.main()
