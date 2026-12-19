//! Native event and layout checks for the sort gallery.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use super::*;

type Layout = HashMap<(&'static str, usize), (Bounds<Pixels>, Bounds<Pixels>)>;

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static BOUNDS: RefCell<Layout> =
        RefCell::new(HashMap::new());
}

pub(crate) fn sort_probe(
    kind: &'static str,
    index: usize,
) -> Option<impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) + 'static> {
    ENABLED
        .get()
        .then_some(move |bounds, window: &mut Window, _cx: &mut App| {
            BOUNDS.with_borrow_mut(|items| {
                items.insert((kind, index), (bounds, window.content_mask().bounds));
            });
        })
}

pub(super) fn enable_probes() {
    ENABLED.set(true);
    BOUNDS.with_borrow_mut(HashMap::clear);
}

pub(super) fn probe(kind: &'static str, index: usize) -> Result<Bounds<Pixels>, String> {
    BOUNDS
        .with_borrow(|items| items.get(&(kind, index)).copied())
        .map(|(bounds, _)| bounds)
        .ok_or_else(|| format!("no rendered {kind} {index}"))
}

pub(super) fn fully_visible(kind: &'static str, index: usize) -> bool {
    BOUNDS.with_borrow(|items| {
        items.get(&(kind, index)).is_some_and(|(bounds, mask)| {
            bounds.size.height > px(0.)
                && bounds.top() >= mask.top() - px(1.)
                && bounds.bottom() <= mask.bottom() + px(1.)
                && bounds.left() >= mask.left() - px(1.)
                && bounds.right() <= mask.right() + px(1.)
        })
    })
}

impl Fixture {
    pub(super) fn sort_key(&self, key: &'static str, cx: &mut AsyncApp) -> Result<(), String> {
        let mut keystroke = Keystroke::parse(key).map_err(|e| e.to_string())?;
        if key.len() == 1 {
            keystroke.key_char = Some(key.into());
        }
        cx.update_window(self.window, |_, window, cx| {
            window.dispatch_keystroke(keystroke.clone(), cx);
            window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
        })
        .map_err(|_| "the sort fixture window closed".into())
    }

    pub(super) fn sort_click(
        &self,
        position: Point<Pixels>,
        shift: bool,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        self.sort_pointer(position, position, shift, cx)
    }

    pub(super) fn sort_pointer(
        &self,
        start: Point<Pixels>,
        end: Point<Pixels>,
        shift: bool,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        let modifiers = Modifiers {
            shift,
            ..Default::default()
        };
        let movement = |position, pressed_button| {
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                modifiers,
                pressed_button,
            })
        };
        let mut events = vec![
            movement(start, None),
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }),
        ];
        if start != end {
            events.push(movement(
                start + (end - start) / 2.,
                Some(MouseButton::Left),
            ));
            events.push(movement(end, Some(MouseButton::Left)));
        }
        events.push(PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: end,
            modifiers,
            click_count: 1,
        }));
        self.sort_input(events, cx)
    }

    pub(super) fn scroll_sort(
        &self,
        position: Point<Pixels>,
        dy: f32,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        self.sort_input(
            [PlatformInput::Scroll(ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                modifiers: Modifiers::default(),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            })],
            cx,
        )
    }

    fn sort_input(
        &self,
        events: impl IntoIterator<Item = PlatformInput>,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        cx.update_window(self.window, |_, window, cx| {
            for event in events {
                window.dispatch_event(event, cx);
            }
        })
        .map_err(|_| "the sort fixture window closed".into())
    }
}

impl Fixture {
    pub(super) async fn sort_smoke(
        &self,
        pane: &Entity<crate::postgres::PostgresPane>,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        use crate::metrics::{arm_drawn, disarm_drawn, drawn_pending, mark};
        let timer = cx.background_executor().clone();
        // Seeded xorshift gives the same intervals without synchronizing to vsync.
        let mut seed = 42_u32;
        let mut interval = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            timer.timer(Duration::from_millis(u64::from(70 + seed % 151)))
        };
        let act = |cx: &mut AsyncApp,
                   action: fn(
            &mut crate::postgres::PostgresPane,
            &mut Window,
            &mut Context<crate::postgres::PostgresPane>,
        )| {
            cx.update_window(self.window, |_, window, cx| {
                pane.update(cx, |pane, cx| action(pane, window, cx))
            })
            .map_err(|_| "the sort fixture window closed".to_owned())
        };
        let counts =
            |cx: &mut AsyncApp| self.read(cx, |_, _, cx| pane.read(cx).fixture_sort_reads());
        let presented = async |cx: &mut AsyncApp| {
            let until = Instant::now() + Duration::from_secs(2);
            while drawn_pending() {
                if Instant::now() >= until {
                    disarm_drawn();
                    return Err("sort smoke did not render the expected state".to_string());
                }
                cx.background_executor()
                    .timer(Duration::from_millis(9))
                    .await;
            }
            Ok(())
        };

        self.resize(1280., 800., cx).await?;
        act(cx, |p, w, c| p.fixture_open_table("app", "orders", w, c))?;
        timer.timer(Duration::from_millis(600)).await;
        act(cx, |p, w, c| w.focus(&p.fixture_grid_focus(c).unwrap(), c))?;
        timer.timer(Duration::from_millis(400)).await;
        let before = counts(cx)?;
        for _ in 0..8 {
            interval().await;
            arm_drawn("sort-open drawn", "sort-editor|".into());
            mark("sort-open input");
            self.sort_key("s", cx)?;
            presented(cx).await?;
            interval().await;
            arm_drawn("sort-edit drawn", "sort-editor|1".into());
            mark("sort-edit input");
            act(cx, |p, w, c| p.fixture_add_sort_row(w, c))?;
            presented(cx).await?;
            interval().await;
            arm_drawn("sort-dismiss drawn", "sort-pane|false|false|0".into());
            mark("sort-dismiss input");
            self.sort_key("escape", cx)?;
            presented(cx).await?;
        }
        check(
            before == counts(cx)?,
            "opening, editing or dismissing the draft sent a read",
        )?;

        for (column, name) in (0..5)
            .map(|column| (column, "cold"))
            .chain((0..5).map(|_| (0, "warm")))
        {
            interval().await;
            let previous = counts(cx)?;
            let drawn = format!("sort-{name} drawn");
            arm_drawn(&drawn, "sort-pane|false|false|1".into());
            mark(&format!("sort-{name} input"));
            self.sort_click(probe("header", column)?.center(), false, cx)?;
            presented(cx).await?;
            let current = counts(cx)?;
            let expected = u64::from(name == "cold");
            check(
                current.0 - previous.0 == expected,
                "cold or cached sort read count differed",
            )?;
            interval().await;
            act(cx, |p, w, c| p.fixture_clear_sort(w, c))?;
        }

        timer.timer(Duration::from_millis(850)).await;
        let previous = counts(cx)?;
        mark("sort-idle start");
        timer.timer(Duration::from_secs(3)).await;
        mark("sort-idle end");
        check(
            counts(cx)? == previous,
            "settled sort grid made an unexpected database read",
        )?;

        act(cx, |p, w, c| p.fixture_open_table("app", "sort_wide", w, c))?;
        timer.timer(Duration::from_millis(800)).await;
        act(cx, |p, w, c| w.focus(&p.fixture_grid_focus(c).unwrap(), c))?;
        for _ in 0..6 {
            self.sort_key("s", cx)?;
            interval().await;
            act(cx, |p, w, c| p.fixture_add_sort_row(w, c))?;
            interval().await;
            mark("sort-picker input");
            self.sort_click(probe("picker", 0)?.center(), false, cx)?;
            interval().await;
            mark("sort-picker-search input");
            self.sort_key("z", cx)?;
            timer.timer(Duration::from_millis(280)).await;
            self.sort_key("enter", cx)?;
            interval().await;
            check(
                self.read(cx, |_, _, cx| {
                    pane.read(cx).fixture_sort_draft_column(cx) == Some(500)
                })?,
                "500-column picker failed to select the unique match after typing Z",
            )?;
            act(cx, |p, w, c| p.close_sort(w, c))?;
            interval().await;
        }
        eprintln!("sort smoke read controls passed (seed 42)");
        Ok(())
    }
}
