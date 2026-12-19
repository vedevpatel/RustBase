//! Native event checks, seeded timings and screenshots for the filter builder
//! (P2.1c.2). The sort fixture's key, pointer and probe helpers are reused.

use std::time::{Duration, Instant};

use gpui_kit::*;

use super::sort::{enable_probes, probe};
use super::{Fixture, check};
use crate::postgres::{FixtureDraft, PostgresPane};

impl Fixture {
    fn filter_act(
        &self,
        pane: &Entity<PostgresPane>,
        cx: &mut AsyncApp,
        action: impl FnOnce(&mut PostgresPane, &mut Window, &mut Context<PostgresPane>),
    ) -> Result<(), String> {
        cx.update_window(self.window, |_, window, cx| {
            pane.update(cx, |pane, cx| action(pane, window, cx))
        })
        .map_err(|_| "the filter fixture window closed".to_owned())
    }

    /// Native interaction, then the seeded timing run. Input to presentation
    /// is the marker pair `<name> input` and `<name> drawn`; the trace's frame
    /// events give frame start to presentation.
    pub(super) async fn filter_smoke(
        &self,
        pane: &Entity<PostgresPane>,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        use crate::metrics::{arm_drawn, disarm_drawn, drawn_pending, mark};
        let timer = cx.background_executor().clone();
        let mut seed = 42_u32;
        let mut interval = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            timer.timer(Duration::from_millis(u64::from(70 + seed % 151)))
        };
        let counts =
            |cx: &mut AsyncApp| self.read(cx, |_, _, cx| pane.read(cx).fixture_sort_reads());
        let presented = async |cx: &mut AsyncApp, what: &str| {
            let until = Instant::now() + Duration::from_secs(2);
            while drawn_pending() {
                if Instant::now() >= until {
                    disarm_drawn();
                    return Err(format!(
                        "filter smoke did not render the expected state: {what}"
                    ));
                }
                cx.background_executor()
                    .timer(Duration::from_millis(9))
                    .await;
            }
            Ok(())
        };
        let focused = |cx: &mut AsyncApp| {
            self.read(cx, |_, window, cx| {
                pane.read(cx).fixture_filter_focused(window, cx)
            })
        };
        let in_grid = |cx: &mut AsyncApp| {
            self.read(cx, |_, window, cx| {
                pane.read(cx)
                    .fixture_grid_focus(cx)
                    .is_some_and(|handle| handle.is_focused(window))
            })
        };
        let settle = async |cx: &mut AsyncApp| {
            for _ in 0..200 {
                if !self.read(cx, |_, _, cx| pane.read(cx).status().reading)? {
                    return Ok::<(), String>(());
                }
                cx.background_executor()
                    .timer(Duration::from_millis(10))
                    .await;
            }
            Err("a filter read never settled".to_string())
        };
        let executor = cx.background_executor().clone();
        let sleep = |ms| executor.timer(Duration::from_millis(ms));

        self.resize(1280., 800., cx).await?;
        // A covered window gets no frames, and the timings would be empty.
        self.update(cx, |_, window, _| window.activate_window())?;
        self.filter_act(pane, cx, |p, w, c| {
            p.fixture_open_table("app", "orders", w, c)
        })?;
        sleep(600).await;
        self.filter_act(pane, cx, |p, w, c| {
            w.focus(&p.fixture_grid_focus(c).unwrap(), c)
        })?;
        sleep(400).await;

        // Keyboard: F opens, focus is inside, Escape restores the grid.
        self.sort_key("f", cx)?;
        self.frames(3, cx).await;
        check(focused(cx)?, "F did not move focus into the filter builder")?;
        self.sort_key("escape", cx)?;
        self.frames(3, cx).await;
        check(
            !focused(cx)? && in_grid(cx)?,
            "Escape did not close the filter builder and restore the grid's focus",
        )?;

        // Opening, editing and dismissing send nothing.
        let before = counts(cx)?;
        for _ in 0..8 {
            interval().await;
            arm_drawn("filter-open drawn", "filter-editor|".into());
            mark("filter-open input");
            self.sort_key("f", cx)?;
            presented(cx, "filter-open drawn").await?;
            interval().await;
            arm_drawn("filter-edit drawn", "filter-editor|2".into());
            mark("filter-edit input");
            self.filter_act(pane, cx, |p, w, c| p.fixture_filter_add(w, c))?;
            presented(cx, "filter-edit drawn").await?;
            interval().await;
            arm_drawn("filter-dismiss drawn", "filter-pane|false|false|0".into());
            mark("filter-dismiss input");
            self.sort_key("escape", cx)?;
            presented(cx, "filter-dismiss drawn").await?;
        }
        check(
            before == counts(cx)?,
            "opening, editing or dismissing the filter draft sent a read",
        )?;

        // Maximum-complexity drafts: building and rendering 32 conditions
        // over four levels still reads nothing.
        for _ in 0..4 {
            self.sort_key("f", cx)?;
            interval().await;
            arm_drawn("filter-max drawn", "filter-editor|32".into());
            mark("filter-max input");
            self.filter_act(pane, cx, |p, w, c| {
                p.fixture_fill_filter(FixtureDraft::Maximum, w, c)
            })?;
            presented(cx, "filter-max drawn").await?;
            // A change at the limit redraws all 32 rows: the steady cost.
            interval().await;
            arm_drawn("filter-max-edit drawn", "filter-editor|32".into());
            mark("filter-max-edit input");
            self.filter_act(pane, cx, |p, w, c| p.fixture_filter_add(w, c))?;
            presented(cx, "filter-max-edit drawn").await?;
            self.sort_key("escape", cx)?;
            interval().await;
        }
        check(
            before == counts(cx)?,
            "a maximum-complexity draft sent a read",
        )?;

        // Applying: cold reads once per new view, cached applications read
        // nothing, and clearing returns to the cached unfiltered first page.
        for round in 0..10_u32 {
            let cold = round < 5;
            let threshold = if cold { round * 7 + 1 } else { 1 };
            interval().await;
            self.sort_key("f", cx)?;
            self.frames(2, cx).await;
            self.filter_act(pane, cx, move |p, w, c| {
                p.fixture_fill_filter(FixtureDraft::Threshold(threshold), w, c)
            })?;
            interval().await;
            let previous = counts(cx)?;
            let name = if cold { "cold" } else { "warm" };
            arm_drawn(
                &format!("filter-{name} drawn"),
                "filter-pane|false|false|1".into(),
            );
            mark(&format!("filter-{name} input"));
            self.filter_act(pane, cx, |p, _, c| p.fixture_filter_apply(c))?;
            presented(cx, "filter apply").await?;
            settle(cx).await?;
            let current = counts(cx)?;
            check(
                current.0 - previous.0 == u64::from(cold),
                "a cold filter read once, or a cached one read again",
            )?;
            interval().await;
            let previous = counts(cx)?;
            arm_drawn("filter-clear drawn", "filter-pane|false|false|0".into());
            mark("filter-clear input");
            self.filter_act(pane, cx, |p, w, c| p.clear_filter(w, c))?;
            presented(cx, "filter-clear drawn").await?;
            settle(cx).await?;
            check(
                counts(cx)?.0 - previous.0 <= 1,
                "clearing a filter read more than once",
            )?;
        }

        sleep(850).await;
        let previous = counts(cx)?;
        mark("filter-idle start");
        sleep(3000).await;
        mark("filter-idle end");
        check(
            counts(cx)? == previous,
            "a settled filtered grid made an unexpected database read",
        )?;

        // The 500-column picker.
        self.filter_act(pane, cx, |p, w, c| {
            p.fixture_open_table("app", "sort_wide", w, c)
        })?;
        sleep(800).await;
        self.filter_act(pane, cx, |p, w, c| {
            w.focus(&p.fixture_grid_focus(c).unwrap(), c)
        })?;
        enable_probes();
        for _ in 0..6 {
            self.sort_key("f", cx)?;
            interval().await;
            self.filter_act(pane, cx, |p, w, c| p.fixture_filter_add(w, c))?;
            interval().await;
            self.frames(2, cx).await;
            mark("filter-picker input");
            let picker = (1..64)
                .find_map(|id| probe("filter-picker", id).ok())
                .ok_or("no rendered filter picker")?;
            self.sort_click(picker.center(), false, cx)?;
            interval().await;
            mark("filter-picker-search input");
            self.sort_key("z", cx)?;
            sleep(280).await;
            self.sort_key("enter", cx)?;
            interval().await;
            self.filter_act(pane, cx, |p, w, c| p.close_filter(w, c))?;
            interval().await;
        }
        eprintln!("filter smoke read controls passed (seed 42)");
        Ok(())
    }

    /// Screenshots: default builder, nested groups, active chips, validation,
    /// loading, zero results and maximum complexity.
    pub(super) async fn filter_gallery(
        &self,
        dir: &std::path::Path,
        tag: &str,
        pane: &Entity<PostgresPane>,
        cx: &mut AsyncApp,
    ) -> Result<usize, String> {
        use super::gallery::capture_window;
        let executor = cx.background_executor().clone();
        let sleep = |ms| executor.timer(Duration::from_millis(ms));
        let settle = async |cx: &mut AsyncApp| {
            for _ in 0..300 {
                if !self.read(cx, |_, _, cx| pane.read(cx).status().reading)? {
                    return Ok::<(), String>(());
                }
                cx.background_executor()
                    .timer(Duration::from_millis(10))
                    .await;
            }
            Err("a filter read never settled".to_string())
        };
        let mut count = 0;
        self.filter_act(pane, cx, |p, w, c| {
            p.fixture_open_table("app", "orders", w, c)
        })?;
        sleep(700).await;
        // A table reopens with the view it last had: start from none.
        self.filter_act(pane, cx, |p, w, c| p.clear_filter(w, c))?;
        settle(cx).await?;
        sleep(300).await;
        self.filter_act(pane, cx, |p, w, c| {
            w.focus(&p.fixture_grid_focus(c).unwrap(), c)
        })?;
        self.frames(2, cx).await;

        self.sort_key("f", cx)?;
        self.shot(dir, &format!("{tag}-f01-default-builder"), cx)
            .await?;
        count += 1;

        self.filter_act(pane, cx, |p, w, c| {
            p.fixture_fill_filter(FixtureDraft::Nested, w, c)
        })?;
        self.shot(dir, &format!("{tag}-f02-nested-groups"), cx)
            .await?;
        count += 1;

        self.filter_act(pane, cx, |p, w, c| {
            p.fixture_fill_filter(FixtureDraft::Unfinished, w, c)
        })?;
        self.filter_act(pane, cx, |p, _, c| p.fixture_filter_apply(c))?;
        self.shot(dir, &format!("{tag}-f04-validation"), cx).await?;
        count += 1;

        self.filter_act(pane, cx, |p, w, c| {
            p.fixture_fill_filter(FixtureDraft::Rejected, w, c)
        })?;
        self.filter_act(pane, cx, |p, _, c| p.fixture_filter_apply(c))?;
        settle(cx).await?;
        sleep(300).await;
        self.shot(dir, &format!("{tag}-f05-server-rejection"), cx)
            .await?;
        count += 1;

        self.filter_act(pane, cx, |p, w, c| {
            p.fixture_fill_filter(FixtureDraft::Nested, w, c)
        })?;
        self.filter_act(pane, cx, |p, _, c| p.fixture_filter_apply(c))?;
        settle(cx).await?;
        sleep(300).await;
        self.shot(dir, &format!("{tag}-f03-active-chips"), cx)
            .await?;
        count += 1;

        self.sort_key("f", cx)?;
        self.frames(2, cx).await;
        self.filter_act(pane, cx, |p, w, c| {
            p.fixture_fill_filter(FixtureDraft::Maximum, w, c)
        })?;
        self.shot(dir, &format!("{tag}-f07-maximum-complexity"), cx)
            .await?;
        count += 1;
        self.sort_key("escape", cx)?;

        self.sort_key("f", cx)?;
        self.frames(2, cx).await;
        self.filter_act(pane, cx, |p, w, c| {
            p.fixture_fill_filter(FixtureDraft::Zero, w, c)
        })?;
        self.filter_act(pane, cx, |p, _, c| p.fixture_filter_apply(c))?;
        settle(cx).await?;
        sleep(300).await;
        self.shot(dir, &format!("{tag}-f06-zero-results"), cx)
            .await?;
        count += 1;

        // Loading: a filter on the slow table keeps its rows, dimmed.
        let name = format!("slow_sort_{tag}");
        self.filter_act(pane, cx, move |p, w, c| {
            p.fixture_open_table("app", &name, w, c)
        })?;
        self.frames(26, cx).await;
        self.sort_key("f", cx)?;
        self.frames(2, cx).await;
        self.filter_act(pane, cx, |p, w, c| {
            p.fixture_fill_filter(FixtureDraft::Threshold(0), w, c)
        })?;
        self.filter_act(pane, cx, |p, _, c| p.fixture_filter_apply(c))?;
        self.frames(2, cx).await;
        check(
            self.read(cx, |_, _, cx| pane.read(cx).status().reading)?,
            "slow filter was not pending during capture",
        )?;
        capture_window(&dir.join(format!("{tag}-f08-loading.png")))?;
        count += 1;
        self.frames(26, cx).await;
        settle(cx).await?;
        Ok(count)
    }
}
