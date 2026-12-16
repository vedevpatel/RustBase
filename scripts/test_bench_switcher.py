"""Regression tests for bench-switcher.py.

Run: python3 -m unittest discover -s scripts -p 'test_*.py'
"""

import importlib.util
import pathlib
import unittest

spec = importlib.util.spec_from_file_location(
    "bench_switcher", pathlib.Path(__file__).with_name("bench-switcher.py")
)
bs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bs)


def mark(name, ts):
    return {"name": name, "ts": ts, "ph": "i"}


def frame(ts, draw_dur=6000, present_dur=300):
    """A draw followed by its present, as the journal records them."""
    return [
        {"name": "draw", "ts": ts, "dur": draw_dur},
        {"name": "present", "ts": ts + draw_dur, "dur": present_dur},
    ]


def trace(events):
    return {
        "traceEvents": events,
        "otherData": {"journal entries lost": "0"},
    }


def round_events(start, kind="cold", answered=True):
    """One round: open, one filter key, then the switch."""
    events = [mark(f"bench attempt begin: {kind} Blog", start)]
    steps = [
        ("switcher input: open", "switcher drawn: open"),
        ("switcher input: filter", "switcher drawn: filter"),
        (f"project input: {kind}", f"project drawn: {kind}"),
    ]
    at = start + 1000
    for input_name, drawn_name in steps:
        events.append(mark(input_name, at))
        if answered:
            events.append(mark(drawn_name, at + 5000))
            events += frame(at + 4000)
        at += 100_000
    return events, at


def clean_rounds(start=0, kinds=("cold", "cold", "warm")):
    """Clean rounds back to back, so every step has samples."""
    events, at = [], start
    for kind in kinds:
        found, end = round_events(at, kind)
        events += found + [mark(f"bench attempt clean: {kind} Blog", end)]
        at = end + 10_000
    return events, at


class SamplesTest(unittest.TestCase):
    def test_disturbed_attempt_is_excluded_and_reported(self):
        disturbed, at = round_events(0)
        disturbed.append(
            mark("bench attempt disturbed: cold Blog (attempt 1): the search box held 'u38'", at)
        )
        clean, _ = clean_rounds(at + 10_000)
        pairs, missed, count, reasons = bs.samples(trace(disturbed + clean))
        # Three clean rounds of three inputs; the disturbed attempt adds none.
        self.assertEqual(sum(len(found) for found in pairs.values()), 9)
        self.assertEqual(count, 3)
        self.assertEqual(len(reasons), 1)
        self.assertIn("'u38'", reasons[0])

    def test_unanswered_input_in_a_kept_round_is_counted(self):
        events, _ = clean_rounds()
        # Drop the answer to the first switch only.
        first = next(e for e in events if e["name"] == "project drawn: cold")
        events.remove(first)
        pairs, missed, _, reasons = bs.samples(trace(events))
        self.assertEqual(missed["Switch, first visit, cached tables"], 1)
        self.assertEqual(len(pairs["Switch, first visit, cached tables"]), 1)
        self.assertEqual(reasons, [])

    def test_draw_call_time_is_reported_apart_from_waiting(self):
        events, _ = clean_rounds()
        pairs, _, _, _ = bs.samples(trace(events))
        wait, render, presented, draw_call = pairs["Open (Cmd-K to palette)"][0]
        self.assertAlmostEqual(wait, 4.0)
        self.assertAlmostEqual(render, 6.3)
        self.assertAlmostEqual(presented, wait + render)
        self.assertAlmostEqual(draw_call, 6.0)

    def test_a_present_after_the_next_input_does_not_answer_the_first(self):
        events, _ = clean_rounds()
        present = next(e for e in events if e["name"] == "present")
        events.remove(present)
        pairs, missed, _, _ = bs.samples(trace(events))
        label = "Open (Cmd-K to palette)"
        self.assertEqual(missed[label], 1)
        self.assertEqual(len(pairs[label]), 2)

    def test_lost_journal_entries_fail_analysis(self):
        events, _ = clean_rounds()
        data = trace(events)
        data["otherData"]["journal entries lost"] = "1"
        with self.assertRaisesRegex(ValueError, "lost trace events"):
            bs.samples(data)

    def test_an_attempt_that_never_finishes_is_an_error(self):
        events, at = clean_rounds()
        unfinished, _ = round_events(at + 10_000)
        with self.assertRaises(ValueError):
            bs.samples(trace(events + unfinished))


class PhaseTest(unittest.TestCase):
    def test_uses_actual_bracketing_signals_and_excludes_disturbed_attempts(self):
        discarded, at = round_events(0)
        discarded.append(mark("bench attempt disturbed: cold Blog: focus changed", at))
        clean, _ = clean_rounds(at + 10_000)
        dispatch = next(e["ts"] for e in clean if e["name"] == "switcher input: open")
        data = trace(discarded + clean + [
            mark("native frame signal", dispatch - 3_000),
            mark("native frame signal", dispatch + 12_000),
        ])
        data["otherData"]["refresh interval ms"] = "16.667"
        self.assertEqual(bs.refresh_phases(data)["Open (Cmd-K to palette)"], [0.2, None, None])


class RunPlanTest(unittest.TestCase):
    def test_each_build_gets_the_same_seed_per_run(self):
        self.assertEqual(list(bs.run_plan(["a", "b"], 2, 42, False)), [
            (0, ("a", "jitter"), 42), (0, ("b", "jitter"), 42),
            (1, ("a", "jitter"), 43), (1, ("b", "jitter"), 43),
        ])

    def test_control_alternates_which_mode_goes_first(self):
        self.assertEqual(list(bs.run_plan(["a"], 2, 42, True)), [
            (0, ("a", "fixed"), 42), (0, ("a", "jitter"), 42),
            (1, ("a", "jitter"), 43), (1, ("a", "fixed"), 43),
        ])


class FailuresTest(unittest.TestCase):
    def entry(self, unanswered=0, disturbed=()):
        return {
            "unanswered": {"Open": unanswered, "Filter": 0},
            "disturbed": list(disturbed),
        }

    def test_a_clean_result_is_accepted(self):
        self.assertEqual(bs.failures({"a": self.entry()}), [])

    def test_an_unanswered_input_fails_the_benchmark(self):
        found = bs.failures({"a": self.entry(unanswered=1)})
        self.assertEqual(len(found), 1)
        self.assertIn("no frame answered", found[0])

    def test_a_disturbed_attempt_fails_the_benchmark(self):
        found = bs.failures({"a": self.entry(disturbed=["run 1: x"])})
        self.assertEqual(len(found), 1)

    def test_every_build_is_judged(self):
        found = bs.failures({"a": self.entry(), "b": self.entry(unanswered=2)})
        self.assertEqual(len(found), 1)
        self.assertTrue(found[0].startswith("b:"))


if __name__ == "__main__":
    unittest.main()
