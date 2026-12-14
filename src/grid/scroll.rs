//! Keeps the grid's vertical scroll position exact.
//!
//! GPUI stores a scroll offset as `f32` pixels. Past 2^24 px (row 524,288 at
//! 32 px) consecutive `f32` values are 2 px apart, so a wheel delta under about
//! 1 px is rounded away and slow trackpad scrolling stalls (issue #6). Row
//! positions are computed in `f64` from that offset, so the stored offset is
//! the only lossy step.
//!
//! The stock table (gpui-component's `uniform_list` body and its
//! `ScrollableMask`) keeps one absolute `f32` offset, and anchoring it to a row
//! would mean changing those crates. Instead, this observes each wheel event
//! before GPUI applies it, keeps the exact position in `f64`, and after GPUI
//! has applied the frame's events writes back the nearest `f32`. No input is
//! lost: sub-pixel deltas add up as they should. The displayed position past
//! row 524,288 still moves in 2 px steps, which is the `f32` resolution there.
//!
//! GPUI's own handling is untouched: which element scrolls, axis locking,
//! momentum, clamping and edge bounce all run as before. Any change this did
//! not predict (keyboard navigation, the scrollbar, `scroll_to_row`, bounce)
//! resets the exact position to GPUI's.
//!
//! Reported upstream as zed-industries/gpui#578. Remove this module, and the
//! observer layer in `view.rs`, once GPUI keeps scroll offsets precise (for
//! example by anchoring them to an item) and `--script check` still passes.

use gpui_kit::base::OngoingScrollExt as _;
use gpui_kit::{OngoingScroll, Pixels, Point, TouchPhase};

#[derive(Clone, Copy, Debug)]
struct Step {
    start_x: f32,
    dy: f64,
    gesture: OngoingScroll,
}

/// Wheel input seen since the last reconcile.
#[derive(Clone, Copy, Debug)]
struct Batch {
    pending: Step,
    dy: f64,
    events: u32,
}

impl Batch {
    /// A horizontal mask that moved x stopped this event before the vertical
    /// mask saw it. Check each event, since a frame can contain both axes.
    fn finish_step(&mut self, x: f32, gesture: &mut OngoingScroll) {
        if x == self.pending.start_x {
            self.dy += self.pending.dy;
            *gesture = self.pending.gesture;
        }
    }
}

/// The exact vertical position and the input still to account for. Offsets
/// follow GPUI: zero at the top, negative further down.
#[derive(Debug, Default)]
pub struct Accumulator {
    exact: f64,
    /// The offset last written or accepted; anything else came from elsewhere.
    known: Option<f32>,
    batch: Option<Batch>,
    gesture: OngoingScroll,
}

impl Accumulator {
    /// Records a wheel event before GPUI applies it, given the current offsets
    /// and the event's pixel delta. Returns true for the first event since the
    /// last reconcile, when the caller should schedule one.
    pub fn observe(
        &mut self,
        current_y: f32,
        current_x: f32,
        mut delta: Point<Pixels>,
        precise_phase: Option<TouchPhase>,
    ) -> bool {
        let mut previous = self.batch.take();
        if previous.is_none() && self.known != Some(current_y) {
            self.exact = f64::from(current_y);
        }
        if let Some(batch) = &mut previous {
            batch.finish_step(current_x, &mut self.gesture);
        }
        // Mirror the vertical mask's gesture state, keeping the change only
        // when this event reaches that mask.
        let mut gesture = self.gesture;
        if let Some(phase) = precise_phase {
            gesture.lock_axis(&mut delta, phase);
        }
        let (dx, dy) = (delta.x.as_f32(), delta.y.as_f32());
        let pending = Step {
            start_x: current_x,
            dy: if dy.abs() >= dx.abs() && dy.is_finite() {
                f64::from(dy)
            } else {
                0.
            },
            gesture,
        };
        let first = previous.is_none();
        let mut batch = previous.unwrap_or(Batch {
            pending,
            dy: 0.,
            events: 0,
        });
        batch.pending = pending;
        batch.events += 1;
        self.batch = Some(batch);
        first
    }

    /// After GPUI has applied the batch: returns the offset to write if the
    /// exact position rounds to something other than what GPUI stored.
    /// `max_y` is the largest scroll distance (positive).
    pub fn reconcile(&mut self, post_y: f32, post_x: f32, max_y: f32) -> Option<f32> {
        let mut batch = self.batch.take()?;
        batch.finish_step(post_x, &mut self.gesture);
        let max = f64::from(max_y.max(0.));
        let post = f64::from(post_y);
        let accept = |this: &mut Self| {
            this.exact = post;
            this.known = Some(post_y);
            None
        };
        // Overscroll belongs to edge bounce; follow it.
        if post > 0. || post < -max {
            return accept(self);
        }
        let exact = (self.exact + batch.dy).clamp(-max, 0.);
        // GPUI rounds once per event, so it ends within about one `f32` step
        // per event of the exact sum. Further away, something else moved the
        // offset in the same frame: take GPUI's value.
        let tolerance = f64::from(batch.events) * f64::from(ulp(post_y)) + 1e-3;
        if (exact - post).abs() > tolerance {
            return accept(self);
        }
        self.exact = exact;
        let target = exact as f32;
        self.known = Some(target);
        (target != post_y).then_some(target)
    }
}

/// The gap between `x` and the next `f32` away from zero.
fn ulp(x: f32) -> f32 {
    let a = x.abs();
    f32::from_bits(a.to_bits() + 1) - a
}

#[cfg(test)]
mod tests {
    use super::Accumulator;
    use gpui_kit::{TouchPhase, point, px};

    fn observe(acc: &mut Accumulator, y: f32, x: f32, dx: f32, dy: f32) {
        acc.observe(y, x, point(px(dx), px(dy)), None);
    }

    const ROW: f32 = 32.;
    const ROWS: f32 = 1_000_000.;
    const VIEWPORT: f32 = 700.;
    const MAX: f32 = ROWS * ROW - VIEWPORT;

    /// What GPUI stores after applying `deltas` one at a time in `f32`.
    fn gpui(start: f32, deltas: &[f32]) -> f32 {
        deltas.iter().fold(start, |at, d| (at + d).clamp(-MAX, 0.))
    }

    /// Feeds `deltas` as one frame each, letting "GPUI" apply them in `f32`
    /// and the accumulator correct the stored offset. Returns the final offset.
    fn scroll(acc: &mut Accumulator, mut at: f32, deltas: &[f32]) -> f32 {
        for &d in deltas {
            observe(acc, at, 0., 0., d);
            at = gpui(at, &[d]);
            if let Some(fixed) = acc.reconcile(at, 0., MAX) {
                at = fixed;
            }
        }
        at
    }

    fn row_offset(row: f32) -> f32 {
        -(row * ROW)
    }

    fn rows_moved(from: f32, to: f32) -> f64 {
        (f64::from(from) - f64::from(to)) / f64::from(ROW)
    }

    #[test]
    fn uncorrected_gpui_loses_one_pixel_steps_past_row_524288() {
        // The bug: 64 one-pixel steps at row 600,000 leave the offset unchanged.
        let start = row_offset(600_000.);
        assert_eq!(gpui(start, &[-1.; 64]), start);
    }

    #[test]
    fn one_pixel_steps_add_up_at_rows_524288_600000_and_999999() {
        // Row 999,999 itself is past the end; start one viewport above it.
        for row in [300_000., 524_288., 600_000., 999_970.] {
            let mut acc = Accumulator::default();
            let start = row_offset(row);
            let down = scroll(&mut acc, start, &[-1.; 64]);
            assert!(
                (rows_moved(start, down) - 2.).abs() < 0.07,
                "row {row}: moved {} rows",
                rows_moved(start, down)
            );
            let up = scroll(&mut acc, down, &[1.; 64]);
            assert!(
                rows_moved(start, up).abs() < 0.07,
                "row {row}: back by {} rows",
                rows_moved(start, up)
            );
        }
    }

    #[test]
    fn fractional_steps_are_kept() {
        // 256 quarter-pixel steps are 64 px, two rows, even where f32 steps are 2 px.
        let mut acc = Accumulator::default();
        let start = row_offset(600_000.);
        let end = scroll(&mut acc, start, &[-0.25; 256]);
        assert!((rows_moved(start, end) - 2.).abs() < 0.07);
    }

    #[test]
    fn momentum_tail_adds_up() {
        // A trackpad fling decaying to sub-pixel deltas.
        let tail: Vec<f32> = (0..120).map(|i| -24. * 0.94f32.powi(i)).collect();
        let total: f32 = tail.iter().sum();
        let mut acc = Accumulator::default();
        let start = row_offset(800_000.);
        let end = scroll(&mut acc, start, &tail);
        let moved = f64::from(start) - f64::from(end);
        assert!(
            (moved - f64::from(-total)).abs() <= 2.,
            "moved {moved} of {}",
            -total
        );
    }

    #[test]
    fn several_events_in_one_frame() {
        let mut acc = Accumulator::default();
        let start = row_offset(600_000.);
        let mut at = start;
        for _ in 0..8 {
            for _ in 0..8 {
                observe(&mut acc, at, 0., 0., -1.);
                at = gpui(at, &[-1.]);
            }
            at = acc.reconcile(at, 0., MAX).unwrap_or(at);
        }
        assert!((rows_moved(start, at) - 2.).abs() < 0.07);
    }

    #[test]
    fn clamps_at_the_end_of_the_table() {
        let mut acc = Accumulator::default();
        let end = scroll(&mut acc, -MAX + 10., &[-1.; 64]);
        assert_eq!(end, -MAX);
    }

    #[test]
    fn follows_keyboard_and_scrollbar_moves() {
        let mut acc = Accumulator::default();
        let a = scroll(&mut acc, row_offset(600_000.), &[-1.; 3]);
        // Something else (Page Down, the scrollbar) moves the offset.
        let jumped = a - 5_000.;
        let end = scroll(&mut acc, jumped, &[-1.; 64]);
        assert!((rows_moved(jumped, end) - 2.).abs() < 0.07);
    }

    #[test]
    fn horizontal_gestures_leave_the_row_alone() {
        let mut acc = Accumulator::default();
        let start = row_offset(600_000.);
        // GPUI locked the gesture to x: y unchanged, x moved.
        observe(&mut acc, start, 0., -0.5, -0.9);
        assert_eq!(acc.reconcile(start, -0.5, MAX), None);
        observe(&mut acc, start, -0.5, -0.5, -0.9);
        assert_eq!(acc.reconcile(start, -1.0, MAX), None);
    }

    #[test]
    fn x_dominant_events_do_not_scroll_rows() {
        let mut acc = Accumulator::default();
        let start = row_offset(600_000.);
        observe(&mut acc, start, 0., -24., -1.);
        assert_eq!(acc.reconcile(start, -24., MAX), None);
    }

    #[test]
    fn mixed_wheel_events_keep_vertical_steps_in_the_same_frame() {
        let mut acc = Accumulator::default();
        let start = row_offset(600_000.);
        // The first event was locked horizontally despite its larger raw y.
        // The next two are separate vertical wheel steps that round to zero.
        observe(&mut acc, start, 0., -0.5, -0.9);
        observe(&mut acc, start, -0.5, 0., -1.);
        observe(&mut acc, start, -0.5, 0., -1.);
        observe(&mut acc, start, -0.5, -24., -1.);
        assert_eq!(acc.reconcile(start, -24.5, MAX), Some(start - 2.));
        assert_eq!(acc.exact, f64::from(start) - 2.);
    }

    #[test]
    fn precise_horizontal_gesture_stays_locked_when_x_cannot_move() {
        let mut acc = Accumulator::default();
        let start = row_offset(600_000.);
        acc.observe(
            start,
            0.,
            point(px(-3.), px(-0.25)),
            Some(TouchPhase::Started),
        );
        for _ in 0..4 {
            acc.observe(start, 0., point(px(0.), px(-0.5)), Some(TouchPhase::Moved));
        }
        assert_eq!(acc.reconcile(start, 0., MAX), None);
    }

    #[test]
    fn follows_edge_bounce() {
        let mut acc = Accumulator::default();
        observe(&mut acc, 0., 0., 0., 30.);
        // Bounce let the offset go past the top.
        assert_eq!(acc.reconcile(12., 0., MAX), None);
        // And its settle back to 0 is taken as is.
        let end = scroll(&mut acc, 0., &[-1.; 3]);
        assert_eq!(end, -3.);
    }

    #[test]
    fn ignores_wheel_input_that_did_not_reach_the_grid() {
        // A popup over the grid took the events: nothing moved.
        let mut acc = Accumulator::default();
        let start = row_offset(600_000.);
        for _ in 0..4 {
            observe(&mut acc, start, 0., 0., -24.);
        }
        assert_eq!(acc.reconcile(start, 0., MAX), None);
    }
}
