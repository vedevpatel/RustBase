//! `--script check`: drives the open window with real GPUI input events
//! (keys, wheel and clicks dispatched through the window, so key bindings,
//! focus and hit testing all take part) and checks selection, scrolling and
//! focus at the ends of a million-row grid. Prints one line per check and exits
//! with status 1 if any fail.
//!
//! Events go through `Window::dispatch_event`, not the OS, so macOS does not
//! block them, but they skip AppKit itself. Trackpad momentum, IME and screen
//! reader output still need a person; see the README.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::table::TableDelegate as _;
use gpui_kit::*;

use super::{GridPane, thousands};
use crate::grid::Workload;

/// The grid's row height in pixels.
const ROW_HEIGHT: f64 = 30.;

/// Toolbar children, in render order.
const NARROW: usize = 0;
const WIDE: usize = 1;
const LAST_ROW: usize = 2;

#[derive(Debug, Clone)]
struct Snapshot {
    workload: Workload,
    selected: Option<(usize, usize)>,
    rows: Range<usize>,
    cols: Range<usize>,
    row_count: usize,
    col_count: usize,
    /// Columns the table itself reports: what keyboard navigation and
    /// assistive technology can reach.
    table_cols: usize,
    /// The body's vertical scroll offset as GPUI stores it (negative down).
    offset_y: f64,
    /// The scrolling body's bounds.
    viewport: Bounds<Pixels>,
    focused: bool,
}

impl Snapshot {
    fn last_row(&self) -> usize {
        self.row_count - 1
    }

    fn selection_visible(&self) -> bool {
        self.selected
            .is_some_and(|(r, c)| self.rows.contains(&r) && self.cols.contains(&c))
    }
}

struct Driver {
    pane: WeakEntity<GridPane>,
    window: AnyWindowHandle,
    failures: usize,
    checks: usize,
}

impl Driver {
    fn check(&mut self, name: &str, ok: bool, s: &Snapshot) {
        self.checks += 1;
        if ok {
            eprintln!("check: PASS {name}");
        } else {
            self.failures += 1;
            eprintln!(
                "check: FAIL {name}: selected {:?}, rows {:?}, cols {:?}, focused {}, {:?}",
                s.selected, s.rows, s.cols, s.focused, s.workload
            );
        }
    }

    /// Waits until the window has drawn `n` more frames.
    ///
    /// GPUI stops drawing while the window is covered, minimized or on
    /// another Space. If no frame arrives within 2 s the window is brought to
    /// the front once; if it still draws nothing the run stops with status 2,
    /// because every later check would read stale state.
    async fn frames(&self, n: u32, cx: &mut AsyncApp) {
        for _ in 0..n {
            if self.one_frame(cx).await {
                continue;
            }
            let _ = cx.update_window(self.window, |_, window, _| window.activate_window());
            if !self.one_frame(cx).await {
                eprintln!(
                    "check: STOPPED the window is not drawing; it must stay visible and uncovered"
                );
                std::process::exit(2);
            }
        }
    }

    async fn one_frame(&self, cx: &mut AsyncApp) -> bool {
        let drawn = Rc::new(Cell::new(false));
        let flag = drawn.clone();
        let _ = cx.update_window(self.window, |_, window, _| {
            window.on_next_frame(move |_, _| flag.set(true));
            window.refresh();
        });
        for _ in 0..400 {
            if drawn.get() {
                return true;
            }
            cx.background_executor()
                .timer(Duration::from_millis(5))
                .await;
        }
        false
    }

    async fn snapshot(&self, cx: &mut AsyncApp) -> Snapshot {
        self.frames(2, cx).await;
        let pane = self.pane.clone();
        cx.update_window(self.window, |_, window, cx| {
            let pane = pane.upgrade().expect("grid pane dropped");
            let pane = pane.read(cx);
            let table = pane.table.read(cx);
            let source = &table.delegate().source;
            Snapshot {
                workload: pane.config.expect("checks use the synthetic grid").workload,
                selected: table.selected_cell(),
                rows: table.visible_range().rows().clone(),
                cols: table.visible_range().cols().clone(),
                row_count: source.row_count(),
                col_count: source.column_count(),
                table_cols: table.delegate().columns_count(cx),
                offset_y: f64::from(
                    table
                        .vertical_scroll_handle
                        .0
                        .borrow()
                        .base_handle
                        .offset()
                        .y
                        .as_f32(),
                ),
                viewport: table.vertical_scroll_handle.0.borrow().base_handle.bounds(),
                focused: pane.focus_handle(cx).is_focused(window),
            }
        })
        .expect("window closed")
    }

    fn dispatch(&self, event: PlatformInput, cx: &mut AsyncApp) {
        let _ = cx.update_window(self.window, |_, window, cx| {
            window.dispatch_event(event, cx);
        });
    }

    async fn key(&self, key: &'static str, cx: &mut AsyncApp) -> Snapshot {
        let keystroke = Keystroke::parse(key).expect("valid keystroke");
        self.dispatch(
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        self.dispatch(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
        self.snapshot(cx).await
    }

    /// The point inside the grid body that wheel events aim at.
    fn grid_point(&self, cx: &mut AsyncApp) -> Point<Pixels> {
        cx.update_window(self.window, |_, window, _| {
            let size = window.viewport_size();
            point(size.width * 0.65, size.height * 0.5)
        })
        .expect("window closed")
    }

    async fn wheel(&self, dx: f32, dy: f32, events: usize, cx: &mut AsyncApp) -> Snapshot {
        let position = self.grid_point(cx);
        for _ in 0..events {
            self.dispatch(
                PlatformInput::Scroll(ScrollEvent {
                    position,
                    delta: ScrollDelta::Pixels(point(px(dx), px(dy))),
                    touch_phase: TouchPhase::Moved,
                    ..Default::default()
                }),
                cx,
            );
            self.frames(1, cx).await;
        }
        self.snapshot(cx).await
    }

    async fn click(&self, button: usize, cx: &mut AsyncApp) -> Snapshot {
        self.frames(1, cx).await;
        let pane = self.pane.clone();
        let bounds = cx
            .update(|cx| {
                pane.upgrade()
                    .map(|p| p.read(cx).toolbar.borrow().get(button).copied())
            })
            .flatten()
            .expect("toolbar laid out");
        self.click_at(bounds.center(), cx).await
    }

    async fn click_at(&self, position: Point<Pixels>, cx: &mut AsyncApp) -> Snapshot {
        let modifiers = Modifiers::default();
        self.dispatch(
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers,
            }),
            cx,
        );
        self.dispatch(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        self.dispatch(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count: 1,
            }),
            cx,
        );
        self.snapshot(cx).await
    }

    async fn scroll_to_row(&self, row: usize, cx: &mut AsyncApp) -> Snapshot {
        let pane = self.pane.clone();
        cx.update(|cx| {
            if let Some(pane) = pane.upgrade() {
                let table = pane.read(cx).table.clone();
                table.update(cx, |t, cx| t.scroll_to_row(row, cx));
            }
        });
        self.snapshot(cx).await
    }

    /// Rows the body moved down between two snapshots.
    fn rows_moved(from: &Snapshot, to: &Snapshot) -> f64 {
        (from.offset_y - to.offset_y) / ROW_HEIGHT
    }

    async fn pixel_steps(&mut self, row: usize, cx: &mut AsyncApp) {
        let start = self.scroll_to_row(row, cx).await;
        self.check(
            &format!("Scroll to row {}", thousands(row)),
            start.rows.contains(&row),
            &start,
        );
        let down = self.wheel(0., -1., 64, cx).await;
        let moved = Self::rows_moved(&start, &down);
        self.check(
            &format!(
                "64 one-pixel steps at row {} move 64 pixels",
                thousands(row)
            ),
            (moved - 64. / ROW_HEIGHT).abs() < 0.1,
            &down,
        );
        let up = self.wheel(0., 1., 64, cx).await;
        self.check(
            &format!("64 one-pixel steps back at row {} return", thousands(row)),
            Self::rows_moved(&start, &up).abs() < 0.1,
            &up,
        );
    }

    async fn pixel_steps_from_the_end(&mut self, cx: &mut AsyncApp) {
        let end = self.scroll_to_row(999_999, cx).await;
        let up = self.wheel(0., 1., 64, cx).await;
        self.check(
            "64 one-pixel steps up from row 999,999 move 64 pixels",
            (Self::rows_moved(&up, &end) - 64. / ROW_HEIGHT).abs() < 0.1,
            &up,
        );
        let down = self.wheel(0., -1., 80, cx).await;
        self.check(
            "One-pixel steps back down stop at the end",
            down.offset_y == end.offset_y && down.rows.end == down.row_count,
            &down,
        );
    }

    async fn fractional_steps(&mut self, row: usize, cx: &mut AsyncApp) {
        let start = self.scroll_to_row(row, cx).await;
        let end = self.wheel(0., -0.25, 256, cx).await;
        self.check(
            &format!(
                "256 quarter-pixel steps at row {} move 64 pixels",
                thousands(row)
            ),
            (Self::rows_moved(&start, &end) - 64. / ROW_HEIGHT).abs() < 0.1,
            &end,
        );
    }

    /// A trackpad fling: deltas decaying to a fraction of a pixel.
    async fn momentum(&mut self, row: usize, cx: &mut AsyncApp) {
        let start = self.scroll_to_row(row, cx).await;
        let deltas: Vec<f32> = (0..120).map(|i| -24. * 0.94f32.powi(i)).collect();
        let total = -f64::from(deltas.iter().sum::<f32>());
        let mut end = start.clone();
        for dy in deltas {
            end = self.wheel(0., dy, 1, cx).await;
        }
        let moved = start.offset_y - end.offset_y;
        self.check(
            &format!(
                "A decaying fling at row {} moves {total:.0} px",
                thousands(row)
            ),
            (moved - total).abs() <= 2.,
            &end,
        );
    }

    /// Keyboard scrolling moves the offset behind the accumulator's back;
    /// wheel steps must continue from wherever it ends up.
    async fn keyboard_then_wheel(&mut self, cx: &mut AsyncApp) {
        let s = self.key("pageup", cx).await;
        self.check(
            "Page Up after wheel input shows the selection",
            s.selection_visible(),
            &s,
        );
        let end = self.wheel(0., -1., 64, cx).await;
        self.check(
            "Wheel steps after Page Up continue from there",
            (Self::rows_moved(&s, &end) - 64. / ROW_HEIGHT).abs() < 0.1,
            &end,
        );
    }

    /// After a fractional scroll deep in the table, a click selects the row
    /// drawn under the pointer.
    async fn hit_test(&mut self, row: usize, cx: &mut AsyncApp) {
        self.scroll_to_row(row, cx).await;
        let s = self.wheel(0., -0.25, 37, cx).await;
        let scroll_top = -s.offset_y;
        let target = s.rows.start + 5;
        let top = f64::from(s.viewport.top().as_f32());
        let y = top + target as f64 * ROW_HEIGHT - scroll_top + ROW_HEIGHT / 2.;
        let x = s.viewport.left() + px(200.);
        let s = self.click_at(point(x, px(y as f32)), cx).await;
        self.check(
            &format!(
                "Click after a fractional scroll at row {} selects the row under it",
                thousands(row)
            ),
            s.selected.map(|(r, _)| r) == Some(target) && s.selection_visible(),
            &s,
        );
    }

    /// Launched straight into the wide grid, the table first reports only the
    /// columns that fit (see `GridPane::new`). Check it reaches all of them.
    async fn wide_launch(&mut self, cx: &mut AsyncApp) {
        let s = self.snapshot(cx).await;
        self.check(
            "Wide launch: the table reports all 500 columns after its first frame",
            s.table_cols == 500 && s.col_count == 500,
            &s,
        );
        // Walk to the last column with the arrow key alone.
        let keystroke = Keystroke::parse("right").expect("valid keystroke");
        for _ in 0..s.col_count - 1 {
            self.dispatch(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
        }
        let s = self.snapshot(cx).await;
        self.check(
            "Wide launch: 499 Right presses reach column 500 and show it",
            s.selected == Some((0, 499)) && s.selection_visible(),
            &s,
        );
        let s = self.key("right", cx).await;
        self.check(
            "Wide launch: Right at column 500 stays there",
            s.selected == Some((0, 499)) && s.selection_visible(),
            &s,
        );
        let s = self.key("home", cx).await;
        self.check(
            "Wide launch: Home returns to column 1",
            s.selected == Some((0, 0)) && s.selection_visible(),
            &s,
        );
        let s = self.key("end", cx).await;
        self.check(
            "Wide launch: End reaches column 500",
            s.selected == Some((0, 499)) && s.selection_visible(),
            &s,
        );
        // Continue with the standard checks from the narrow grid.
        let s = self.click(NARROW, cx).await;
        self.check(
            "Wide launch: Narrow button switches to the narrow grid",
            s.workload == Workload::Narrow && s.focused && s.table_cols == 12,
            &s,
        );
    }

    async fn run(&mut self, cx: &mut AsyncApp) {
        let _ = cx.update_window(self.window, |_, window, _| window.activate_window());
        if self.snapshot(cx).await.workload == Workload::Wide {
            self.wide_launch(cx).await;
        }
        let s = self.snapshot(cx).await;
        self.check(
            "Grid has focus and an active first cell at launch",
            s.focused && s.selected == Some((0, 0)) && s.selection_visible(),
            &s,
        );
        let s = self.key("down", cx).await;
        self.check(
            "Down at launch moves to the next cell",
            s.selected == Some((1, 0)) && s.selection_visible(),
            &s,
        );

        // Narrow grid, last row: keyboard.
        let s = self.click(LAST_ROW, cx).await;
        let last = s.last_row();
        self.check(
            "Last row button selects row 999,999 and shows it",
            s.selected == Some((last, 0)) && s.selection_visible() && s.focused,
            &s,
        );
        let s = self.key("down", cx).await;
        self.check(
            "Down at the last row stays there",
            s.selected == Some((last, 0)) && s.selection_visible(),
            &s,
        );
        let s = self.key("up", cx).await;
        self.check(
            "Up from the last row",
            s.selected == Some((last - 1, 0)) && s.selection_visible(),
            &s,
        );
        let s = self.key("down", cx).await;
        let s2 = self.key("right", cx).await;
        self.check(
            "Right at the last row",
            s.selected == Some((last, 0))
                && s2.selected == Some((last, 1))
                && s2.selection_visible(),
            &s2,
        );
        let _ = self.key("left", cx).await;
        let s = self.key("left", cx).await;
        self.check(
            "Left at the first column stays there",
            s.selected == Some((last, 0)),
            &s,
        );
        let s = self.key("pageup", cx).await;
        let paged = s.selected.map(|(r, _)| r);
        self.check(
            "Page Up from the last row",
            paged.is_some_and(|r| r < last - 5) && s.selection_visible(),
            &s,
        );
        let s = self.key("pagedown", cx).await;
        self.check(
            "Page Down returns to the last row",
            s.selected == Some((last, 0)) && s.selection_visible(),
            &s,
        );
        let s = self.key("end", cx).await;
        self.check(
            "End selects the last column and shows it",
            s.selected == Some((last, s.col_count - 1)) && s.selection_visible(),
            &s,
        );
        let s = self.key("home", cx).await;
        self.check(
            "Home returns to the first column",
            s.selected == Some((last, 0)) && s.selection_visible(),
            &s,
        );

        // Narrow grid, last row: wheel.
        let before = self.snapshot(cx).await;
        let s = self.wheel(0., -24., 20, cx).await;
        self.check(
            "Wheel down past the end stays clamped at the last row",
            s.rows.end == s.row_count && s.rows == before.rows && s.selected == before.selected,
            &s,
        );
        let s = self.wheel(0., 24., 40, cx).await;
        // 40 × 24 px = 960 px.
        let moved = before.rows.start.abs_diff(s.rows.start);
        self.check(
            "Wheel up 960 px moves 32 rows",
            (28..=32).contains(&moved),
            &s,
        );
        let s = self.wheel(0., -24., 40, cx).await;
        self.check(
            "Wheel back down returns to the end",
            s.rows == before.rows,
            &s,
        );
        let s = self.wheel(0., 1., 3, cx).await;
        self.check(
            "One-pixel wheel steps at the end keep the last rows in view",
            s.rows.end >= s.row_count - 1 && s.rows.end <= s.row_count,
            &s,
        );

        // Scroll offsets are f32 pixels: past 2^24 px (row 524,288 at 32 px)
        // only every second pixel is representable. `grid::scroll` keeps the
        // exact position, so small and fractional steps add up everywhere.
        for row in [300_000, 524_288, 600_000, 999_970] {
            self.pixel_steps(row, cx).await;
        }
        self.pixel_steps_from_the_end(cx).await;
        self.fractional_steps(600_000, cx).await;
        self.momentum(800_000, cx).await;
        self.keyboard_then_wheel(cx).await;
        self.hit_test(600_000, cx).await;

        // Switching workloads keeps focus in the grid.
        let s = self.click(WIDE, cx).await;
        self.check(
            "Wide button switches workload, keeps focus and starts on the first cell",
            s.workload == Workload::Wide
                && s.focused
                && s.col_count == 500
                && s.rows.start == 0
                && s.selected == Some((0, 0)),
            &s,
        );
        let s = self.key("down", cx).await;
        self.check(
            "Arrow key straight after switching moves between cells",
            s.selected == Some((1, 0)) && s.selection_visible(),
            &s,
        );
        let s = self.click(LAST_ROW, cx).await;
        self.check(
            "Wide: Last row selects and shows row 999,999",
            s.selected.is_some_and(|(r, _)| r == s.last_row()) && s.selection_visible(),
            &s,
        );
        let s = self.key("end", cx).await;
        self.check(
            "Wide: End at the last row shows column 500",
            s.selected == Some((s.last_row(), 499)) && s.selection_visible(),
            &s,
        );
        let s = self.key("home", cx).await;
        self.check(
            "Wide: Home returns to column 1",
            s.selected == Some((s.last_row(), 0)) && s.selection_visible(),
            &s,
        );
        let s = self.wheel(-120., 0., 10, cx).await;
        self.check(
            "Wide: horizontal wheel scrolls columns",
            s.cols.start > 0 && s.cols.len() < 40,
            &s,
        );
        let s = self.click(NARROW, cx).await;
        self.check(
            "Narrow button switches back and keeps focus in the grid",
            s.workload == Workload::Narrow && s.focused && s.col_count == 12,
            &s,
        );
        let s = self.key("down", cx).await;
        self.check(
            "Arrow key after switching back moves between cells",
            s.selected == Some((1, 0)) && s.selection_visible(),
            &s,
        );
    }
}

/// Runs the checks, prints a summary and exits.
pub fn run(pane: WeakEntity<GridPane>, window: AnyWindowHandle, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut driver = Driver {
            pane,
            window,
            failures: 0,
            checks: 0,
        };
        driver.run(cx).await;
        eprintln!(
            "check: {} of {} passed",
            driver.checks - driver.failures,
            driver.checks
        );
        let code = i32::from(driver.failures > 0);
        cx.update(|cx| {
            if code == 0 {
                cx.quit();
            } else {
                std::process::exit(code);
            }
        });
    })
    .detach();
}
