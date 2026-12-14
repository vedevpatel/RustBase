"""Regression tests for trace-compare.py.

Run: python3 -m unittest discover -s scripts -p 'test_*.py'
"""

import importlib.util
import pathlib
import unittest

spec = importlib.util.spec_from_file_location(
    "trace_compare", pathlib.Path(__file__).with_name("trace-compare.py")
)
tc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tc)


def trace(
    rows=(0, 5, 10),
    cols=(0, 1, 2),
    scrolls=12,
    args="--grid wide --seed 42 --script diagonal:5 --trace a.json",
    lost="0",
    unexplained_jump=False,
):
    """A minimal trace: scroll inputs, each followed by visible row/column samples."""
    events = []
    for i in range(scrolls):
        events.append({"name": "input: scroll", "cat": "input", "ph": "X", "ts": i * 10_000, "dur": 10})
    for i, row in enumerate(rows):
        events.append({"name": "first visible row", "ph": "C", "ts": i * 10_000 + 5, "args": {"value": row}})
    for i, col in enumerate(cols):
        events.append({"name": "first visible column", "ph": "C", "ts": i * 10_000 + 6, "args": {"value": col}})
    if unexplained_jump:
        last = rows[-1] if rows else 0
        events.append({"name": "first visible row", "ph": "C", "ts": 10_000_000, "args": {"value": last + 50}})
    meta = {"args": args}
    if lost is not None:
        meta["journal entries lost"] = lost
    return {"traceEvents": events, "otherData": meta}


def run(a, b=None):
    return tc.compare(tc.summarize(a), tc.summarize(b if b is not None else a))


class TraceCompareTest(unittest.TestCase):
    def assertRejected(self, a, b=None, reason=""):
        ok, lines = run(a, b)
        self.assertFalse(ok, "\n".join(lines))
        if reason:
            self.assertTrue(any(reason in line for line in lines), f"{reason!r} not in:\n" + "\n".join(lines))

    def test_identical_valid_traces_reproduce(self):
        ok, lines = run(trace())
        self.assertTrue(ok, "\n".join(lines))

    def test_trace_path_is_ignored(self):
        ok, _ = run(trace(args="--script diagonal:5 --trace a.json"), trace(args="--script diagonal:5 --trace b.json"))
        self.assertTrue(ok)

    def test_backward_rows_fail_even_when_both_agree(self):
        self.assertRejected(trace(rows=(0, 10, 5)), reason="row moved backwards")

    def test_backward_columns_fail_even_when_both_agree(self):
        self.assertRejected(trace(cols=(0, 3, 1)), reason="column moved backwards")

    def test_rows_that_never_advance_fail(self):
        self.assertRejected(trace(rows=(7, 7, 7)), reason="row never advanced")

    def test_missing_row_samples_fail(self):
        self.assertRejected(trace(rows=()), reason="no first visible row samples")

    def test_missing_column_samples_fail(self):
        self.assertRejected(trace(cols=()), reason="no first visible column samples")

    def test_missing_scroll_input_fails(self):
        self.assertRejected(trace(scrolls=0), reason="no scroll input")

    def test_missing_journal_loss_fails(self):
        self.assertRejected(trace(lost=None), reason="journal loss not recorded")

    def test_lost_journal_entries_fail(self):
        self.assertRejected(trace(lost="3"), reason="3 journal entries lost")

    def test_unexplained_scroll_fails(self):
        self.assertRejected(trace(unexplained_jump=True), reason="without input")

    def test_row_change_in_a_late_frame_after_input_is_explained(self):
        # A stalled VM: input at 0, the next frame only 400 ms later.
        t = trace(rows=(0, 1), scrolls=1)
        events = [e for e in t["traceEvents"] if e["name"] != "first visible row"]
        events += [
            {"name": "draw", "ph": "X", "ts": -20_000, "dur": 5_000},
            {"name": "first visible row", "ph": "C", "ts": -18_000, "args": {"value": 0}},
            {"name": "draw", "ph": "X", "ts": 400_000, "dur": 8_000},
            {"name": "first visible row", "ph": "C", "ts": 404_000, "args": {"value": 1}},
        ]
        t["traceEvents"] = events
        ok, lines = run(t)
        self.assertTrue(ok, "\n".join(lines))

    def test_row_change_with_no_input_since_the_previous_frame_fails(self):
        # Input at 0 is drawn at 10 ms; a later frame moves again on its own.
        t = trace(rows=(0, 1), scrolls=1)
        events = [e for e in t["traceEvents"] if e["name"] != "first visible row"]
        events += [
            {"name": "draw", "ph": "X", "ts": 8_000, "dur": 4_000},
            {"name": "first visible row", "ph": "C", "ts": 10_000, "args": {"value": 1}},
            {"name": "draw", "ph": "X", "ts": 30_000, "dur": 4_000},
            {"name": "draw", "ph": "X", "ts": 400_000, "dur": 4_000},
            {"name": "first visible row", "ph": "C", "ts": 402_000, "args": {"value": 9}},
        ]
        t["traceEvents"] = events
        self.assertRejected(t, reason="without input")

    def test_stale_input_does_not_explain_a_later_frame(self):
        # Input at 0 is drawn at 10 ms. A frame at 200 ms moves again with no
        # input since the frame at 30 ms. The input is within 250 ms, but it
        # was already drawn, so it must not explain the second change.
        t = trace(rows=(0, 1), scrolls=1)
        events = [e for e in t["traceEvents"] if e["name"] != "first visible row"]
        events += [
            {"name": "draw", "ph": "X", "ts": 8_000, "dur": 4_000},
            {"name": "first visible row", "ph": "C", "ts": 10_000, "args": {"value": 1}},
            {"name": "draw", "ph": "X", "ts": 30_000, "dur": 4_000},
            {"name": "draw", "ph": "X", "ts": 198_000, "dur": 4_000},
            {"name": "first visible row", "ph": "C", "ts": 200_000, "args": {"value": 9}},
        ]
        t["traceEvents"] = events
        self.assertRejected(t, reason="without input")

    def test_window_fallback_only_without_frames(self):
        # No draws recorded: input 100 ms earlier explains the change.
        ok, lines = run(trace(rows=(0, 5, 10), scrolls=3))
        self.assertTrue(ok, "\n".join(lines))

    def test_non_diagonal_workload_fails(self):
        self.assertRejected(trace(args="--grid wide --script idle:5"), reason="not a forward diagonal")

    def test_missing_trace_events_fail(self):
        self.assertRejected({"otherData": {}}, reason="no traceEvents")

    def test_different_final_row_fails(self):
        self.assertRejected(trace(rows=(0, 5, 10)), trace(rows=(0, 5, 11)), reason="final first visible row")

    def test_different_event_count_fails(self):
        self.assertRejected(trace(scrolls=12), trace(scrolls=13), reason="scroll events")

    def test_one_invalid_trace_fails(self):
        self.assertRejected(trace(), trace(rows=(0, 10, 5)), reason="INVALID B")


if __name__ == "__main__":
    unittest.main()
