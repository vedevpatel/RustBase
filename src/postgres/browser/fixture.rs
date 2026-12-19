//! Native-window checks and timing markers for the disposable fixture.
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::grid::GridSource as _;

use super::{Link, Password, PostgresPane, ReadError, ReadKind, Step, TablePage};
use crate::postgres::connection::observe;
use crate::{grid::Cell, metrics};
use gpui_kit::*;
use tokio_util::task::AbortOnDropHandle;

pub fn run_fixture(pane: WeakEntity<PostgresPane>, window: AnyWindowHandle, cx: &mut App) {
    let fixture = Fixture { pane, window };
    cx.spawn(async move |cx| {
        match fixture.run(cx).await {
            Ok(()) => eprintln!("postgres fixture: pages drawn, selection and footer follow paging, stale session results rejected, read and connect lifecycles hold, reads stop on the server and close the connection once a cancel has gone out, saved projects connect and fall back"),
            Err(error) => {
                eprintln!("postgres fixture failed: {error}");
                std::process::exit(1);
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

struct Fixture {
    pane: WeakEntity<PostgresPane>,
    window: AnyWindowHandle,
}

/// What a footer last drew, and how many times it had drawn by then. A new
/// table gets a new footer, whose count starts again.
struct Shown {
    footer: EntityId,
    draws: u64,
    value: Option<String>,
    tooltip: Option<String>,
}

impl Fixture {
    fn update<T>(
        &self,
        cx: &mut AsyncApp,
        update: impl FnOnce(&mut PostgresPane, &mut Window, &mut Context<PostgresPane>) -> T,
    ) -> Result<T, String> {
        cx.update_window(self.window, |_, window, cx| {
            self.pane.update(cx, |pane, cx| update(pane, window, cx))
        })
        .and_then(|result| result)
        .map_err(|_| "The PostgreSQL fixture window closed.".into())
    }

    async fn wait_for<T>(
        &self,
        cx: &mut AsyncApp,
        label: &str,
        ready: impl Fn(&PostgresPane, &App) -> Option<T>,
    ) -> Result<T, String> {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(20) {
            match self.update(cx, |pane, _, cx| match &pane.error {
                Some(error) => Err(error.clone()),
                None => Ok(ready(pane, cx)),
            })?? {
                Some(value) => return Ok(value),
                None => {
                    cx.background_executor()
                        .timer(Duration::from_millis(5))
                        .await
                }
            }
        }
        Err(format!("Timed out waiting for {label}."))
    }

    async fn run(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let port = std::env::var("RUSTBASE_TEST_PG_PORT")
            .map_err(|_| "Missing fixture PostgreSQL port.")?;
        let ca = std::env::var("RUSTBASE_TEST_PG_CA").map_err(|_| "Missing fixture CA path.")?;
        let password = Password::new(
            std::env::var("RUSTBASE_TEST_PG_PASSWORD")
                .map_err(|_| "Missing fixture password.")?
                .into_bytes(),
        );
        let password = std::str::from_utf8(&password).map_err(|_| "Invalid fixture password.")?;
        let suffix = std::env::var("RUSTBASE_TEST_PG_TENANT")
            .ok()
            .map(|tenant| format!(".{tenant}"))
            .unwrap_or_default();
        let reader = format!("rustbase_reader{suffix}");
        let reader_name = reader.clone();
        let other = format!("rustbase_other{suffix}");
        cx.background_executor()
            .timer(Duration::from_millis(200))
            .await;
        sample_footprint("postgres footprint before connect");
        self.update(cx, |pane, window, cx| {
            for (field, value) in [
                (&pane.form.host, "localhost"),
                (&pane.form.port, &port),
                (&pane.form.user, &reader),
                (&pane.form.password, password),
                (&pane.form.ca_file, &ca),
            ] {
                field.update(cx, |state, cx| state.set_value(value, window, cx));
            }
            pane.connect(window, cx);
        })?;

        let (payloads, wide) = self
            .wait_for(cx, "the first catalog", |pane, _| {
                let session = pane.session.as_ref()?;
                let payloads = session
                    .tables
                    .iter()
                    .position(|table| table.label() == "Demo Space.Payloads")?;
                let wide = session
                    .tables
                    .iter()
                    .position(|table| table.label() == "Demo Space.Wide")?;
                Some((payloads, wide))
            })
            .await?;
        sample_footprint("postgres footprint catalog");
        if !self.update(cx, |pane, _, _| pane.link.is_online())? {
            return Err("A live session was not reported online.".into());
        }

        self.update(cx, |pane, window, cx| pane.load_at(payloads, 0, window, cx))?;
        self.wait_for_cell(cx, 0, 0, "1").await?;
        sample_footprint("postgres footprint first page");
        let (grid, focus) = self.update(cx, |pane, window, cx| {
            let grid = pane.page.as_ref().unwrap().grid.clone();
            let focus = grid.read(cx).focus_handle(cx);
            grid.update(cx, |view, cx| view.fixture_select(3, 1, 278., cx));
            pane.step_page(true, window, cx);
            (grid, focus)
        })?;
        self.wait_for_cell(cx, 100, 0, "101").await?;
        let preserved = self.update(cx, |pane, window, cx| {
            pane.page.as_ref().unwrap().grid == grid
                && focus.is_focused(window)
                && grid.read(cx).fixture_selection(cx) == Some((3, 1, 278.))
        })?;
        if !preserved {
            return Err("Paging lost the grid's focus, selection or resized column.".into());
        }
        sample_footprint("postgres footprint next page");
        self.update(cx, |pane, window, cx| pane.load_at(wide, 0, window, cx))?;
        self.wait_for_cell(cx, 0, 0, "1").await?;
        sample_footprint("postgres footprint wide page");
        self.check_selection_across_pages(cx).await?;
        self.check_keyset_navigation(cx).await?;
        self.check_page_cache(cx, payloads).await?;
        self.check_repeated_requests(cx, payloads, wide).await?;
        self.check_sorting(cx).await?;

        // Capture a real result from the first connection. Deliver it late
        // through the same callback that handles worker completions.
        let (reader, old_table) = self.update(cx, |pane, _, _| {
            let session = pane
                .session
                .as_ref()
                .expect("first session is still active");
            (session.reader.clone(), session.tables[wide].clone())
        })?;
        let stale = AbortOnDropHandle::new(
            super::connection::runtime()?
                .spawn(async move { reader.load_page(&old_table, 50).await }),
        )
        .await
        .map_err(|_| "Fixture read worker stopped.")?
        .map_err(|error| error.message)?;

        // A read in flight goes with the session that started it: nothing is
        // left running, and nothing arrives afterwards.
        let (first_read, cleared, stale_draft) = self.update(cx, |pane, window, cx| {
            pane.open_sort(window, cx);
            let draft = pane.sort_editor.clone().expect("editor on first session");
            draft.update(cx, |editor, cx| editor.add(window, cx));
            pane.load_at(pane.selected_table.unwrap(), 50, window, cx);
            let read = pane.reads.active();
            pane.disconnect(cx);
            let cleared = pane.session.is_none()
                && pane.page.is_none()
                && pane.selected_table.is_none()
                && !pane.busy()
                && !pane.sort_open();
            (read, cleared, draft)
        })?;
        let first_read = first_read.ok_or("A page read did not start.")?;
        if !cleared {
            return Err("Disconnecting during a read left the read or the session behind.".into());
        }
        self.expect_quiet(cx, "a read stopped by a disconnect")
            .await?;

        let cleared = self.update(cx, |pane, window, cx| {
            pane.form
                .user
                .update(cx, |state, cx| state.set_value(other.clone(), window, cx));
            pane.form
                .password
                .update(cx, |state, cx| state.set_value(password, window, cx));
            pane.connect(window, cx);
            pane.complete_read(
                first_read,
                Err(ReadError::disconnected("stale error")),
                None,
                window,
                cx,
            );
            pane.connecting.is_some() && pane.error.is_none()
        })?;
        if !cleared {
            return Err("A disconnected session affected the next connection attempt.".into());
        }

        self.wait_for(cx, "the second role's catalog", |pane, _| {
            let session = pane.session.as_ref()?;
            (session.role == "rustbase_other"
                && session.tables.len() == 1
                && session.tables[0].label() == "Demo Space.Other session")
                .then_some(())
        })
        .await?;
        // The first session's read answers while the second session's own
        // read is in flight: it must neither show nor end that read.
        let untouched = self.update(cx, |pane, window, cx| {
            pane.load_at(0, 0, window, cx);
            let current = pane.reads.active();
            pane.complete_read(first_read, Ok(Arc::new(stale)), None, window, cx);
            current.is_some()
                && pane.reads.active() == current
                && pane.page.is_none()
                && pane.error.is_none()
        })?;
        if !untouched {
            return Err("An old result was taken for the second session's read.".into());
        }
        self.wait_for_cell(cx, 0, 1, "second role only").await?;
        // And once it has landed, an old failure must not end the session.
        let unchanged = self.update(cx, |pane, window, cx| {
            let previous = pane.page.as_ref().map(|page| page.grid.entity_id());
            let navigation = pane.fixture_navigation().0;
            stale_draft.update(cx, |editor, cx| editor.apply(cx));
            assert_eq!(pane.fixture_navigation().0, navigation);
            assert!(pane.applied_view().ordering.keys().is_empty());
            pane.complete_read(
                first_read,
                Err(ReadError::disconnected("stale error")),
                None,
                window,
                cx,
            );
            previous == pane.page.as_ref().map(|page| page.grid.entity_id())
                && pane.error.is_none()
                && pane.session.is_some()
        })?;
        if !unchanged {
            return Err("An old result replaced or ended the second session.".into());
        }
        self.wait_for_cell(cx, 0, 1, "second role only").await?;
        self.update(cx, |pane, _, cx| pane.disconnect(cx))?;
        self.check_connect_cancelled(cx, password).await?;
        self.check_rejected_read(cx, &other, password).await?;
        self.check_stops(cx, &port, &ca, &reader_name, password)
            .await?;
        self.check_failure_states(cx, &reader_name, password)
            .await?;
        self.check_projects(cx, &reader_name, password).await
    }

    /// A selected coordinate keeps its place when the next page replaces the
    /// rows underneath it, so the footer, its tooltip and copy must follow the
    /// new rows. Fidelity.Paged has 130 rows: `code` is distinct per row and
    /// `kind` is the same on every row, which tells a stale footer from a
    /// correct one and a stale row number from a stale value.
    async fn check_selection_across_pages(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let (paged, empty) = self.update(cx, |pane, _, _| {
            let tables = &pane.session.as_ref().expect("session is active").tables;
            let find = |label: &str| tables.iter().position(|table| table.label() == label);
            (find("Fidelity.Paged"), find("Demo Space.Empty"))
        })?;
        let (paged, empty) = paged
            .zip(empty)
            .ok_or("The pagination fixture tables are missing.")?;
        const CODE: usize = 1;
        const KIND: usize = 2;

        self.update(cx, |pane, window, cx| pane.load_at(paged, 0, window, cx))?;
        self.wait_for_page(cx, 0, 100).await?;

        // Same coordinates, different rows underneath.
        self.pick(cx, 7, CODE)?;
        let first = self
            .expect(
                cx,
                "page 1",
                Some((7, CODE)),
                Some(("code", "code-008", 8)),
                None,
            )
            .await?;
        self.page(cx, true, 100, 30).await?;
        let second = self
            .expect(
                cx,
                "page 2",
                Some((7, CODE)),
                Some(("code", "code-108", 108)),
                Some(&first),
            )
            .await?;
        if first.value == second.value || first.tooltip == second.tooltip {
            return Err(
                "The two pages did not differ at the selected cell, so the check proves nothing."
                    .into(),
            );
        }
        // Back: the first page's own value returns.
        self.page(cx, false, 0, 100).await?;
        self.expect(
            cx,
            "back on page 1",
            Some((7, CODE)),
            Some(("code", "code-008", 8)),
            Some(&second),
        )
        .await?;

        // Negative control: a value that is the same on both pages must still
        // report each page's own absolute row.
        self.pick(cx, 7, KIND)?;
        let same_first = self
            .expect(
                cx,
                "constant column, page 1",
                Some((7, KIND)),
                Some(("kind", "same", 8)),
                None,
            )
            .await?;
        self.page(cx, true, 100, 30).await?;
        let same_second = self
            .expect(
                cx,
                "constant column, page 2",
                Some((7, KIND)),
                Some(("kind", "same", 108)),
                Some(&same_first),
            )
            .await?;
        if same_first.value != same_second.value || same_first.tooltip == same_second.tooltip {
            return Err("The constant column should keep its value and change its row.".into());
        }
        self.page(cx, false, 0, 100).await?;

        // A shorter final page clamps the row and keeps the column.
        self.pick(cx, 99, CODE)?;
        let last = self
            .expect(
                cx,
                "last row of page 1",
                Some((99, CODE)),
                Some(("code", "code-100", 100)),
                None,
            )
            .await?;
        self.page(cx, true, 100, 30).await?;
        let clamped = self
            .expect(
                cx,
                "clamped on the short page",
                Some((29, CODE)),
                Some(("code", "code-130", 130)),
                Some(&last),
            )
            .await?;
        self.page(cx, false, 0, 100).await?;
        self.expect(
            cx,
            "back after clamping",
            Some((29, CODE)),
            Some(("code", "code-030", 30)),
            Some(&clamped),
        )
        .await?;

        // Past the end the page is empty. Nothing may stay selected, shown or copyable.
        self.load(cx, paged, 200).await?;
        self.wait_for_page(cx, 200, 0).await?;
        self.expect(cx, "an empty page", None, None, Some(&clamped))
            .await?;
        self.load(cx, paged, 0).await?;
        self.wait_for_page(cx, 0, 100).await?;
        let reset = self
            .expect(
                cx,
                "after the empty page",
                Some((0, 0)),
                Some(("id", "1", 1)),
                None,
            )
            .await?;

        // A table with other columns resets the selection, and an empty one clears it.
        self.pick(cx, 5, CODE)?;
        self.load(cx, empty, 0).await?;
        self.wait_for_page(cx, 0, 0).await?;
        self.expect(cx, "an empty table", None, None, Some(&reset))
            .await?;
        self.load(cx, paged, 0).await?;
        self.wait_for_page(cx, 0, 100).await?;
        self.expect(
            cx,
            "after the empty table",
            Some((0, 0)),
            Some(("id", "1", 1)),
            None,
        )
        .await
        .map(|_| ())
    }

    /// First, Last and back, through the pane's own steps, with what the
    /// footer offers at each page (P2.1b.1). Fidelity.Paged has 130 rows,
    /// so Last shows rows 31–130 with no number, and Previous from there
    /// reaches the start with less than a page: it shows just rows 1–30,
    /// never rows already seen again. Direction changes keep the grid's
    /// focus, selection and column width, and each step is one read.
    async fn check_keyset_navigation(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let paged = self
            .update(cx, |pane, _, _| {
                let tables = &pane.session.as_ref()?.tables;
                tables
                    .iter()
                    .position(|table| table.label() == "Fidelity.Paged")
            })?
            .ok_or("Fidelity.Paged is missing.")?;
        // label, First, Previous, Next, Last enabled.
        type Footer = (String, bool, bool, bool, bool);
        let footer = |pane: &PostgresPane| -> Option<Footer> {
            let pages = pane.status().pages?;
            pages.ends.then_some((
                pages.label,
                pages.can_go_first,
                pages.can_go_back,
                pages.can_go_forward,
                pages.can_go_last,
            ))
        };
        let open = (
            Some(0),
            100,
            ("Rows 1–100".to_owned(), false, false, true, true),
        );
        let last = (
            None,
            100,
            ("Last 100 rows".to_owned(), true, true, false, false),
        );
        let start = (
            Some(0),
            30,
            ("Rows 1–30".to_owned(), false, false, true, true),
        );
        let rest = (
            Some(30),
            100,
            ("Rows 31–130".to_owned(), true, true, false, false),
        );
        let tail = (
            Some(100),
            30,
            ("Rows 101–130".to_owned(), true, true, false, false),
        );
        // Place, rows and footer expected after a step.
        type Shown = (Option<usize>, usize, Footer);
        let steps: [(Option<Step>, Shown); 8] = [
            (None, open.clone()),
            (Some(Step::Last), last),
            (Some(Step::Previous), start.clone()),
            (Some(Step::Next), rest),
            (Some(Step::Previous), start),
            (Some(Step::First), open.clone()),
            (Some(Step::Next), tail),
            (Some(Step::Previous), open),
        ];
        let mut kept: Option<(Entity<crate::grid::GridPane>, FocusHandle)> = None;
        for (step, (position, rows, expected)) in steps {
            match step {
                None => self.load(cx, paged, 0).await?,
                Some(step) => self.update(cx, |pane, window, cx| {
                    let grid = pane.page.as_ref().expect("a page").grid.clone();
                    let focus = grid.read(cx).focus_handle(cx);
                    grid.update(cx, |view, cx| view.fixture_select(3, 1, 278., cx));
                    kept = Some((grid, focus));
                    pane.go(step, window, cx)
                })?,
            }
            let (place, shown) = self
                .wait_for(cx, "the keyset page", |pane, _| {
                    let place = pane.fixture_place()?;
                    (!pane.busy() && place == (position, rows)).then(|| (place, footer(pane)))
                })
                .await?;
            if shown.as_ref() != Some(&expected) {
                return Err(format!(
                    "After {step:?} at {place:?} the footer showed {shown:?}, expected {expected:?}."
                ));
            }
            if let Some((grid, focus)) = kept.take() {
                let held = self.update(cx, |pane, window, cx| {
                    pane.page.as_ref().unwrap().grid == grid
                        && focus.is_focused(window)
                        && grid.read(cx).fixture_selection(cx) == Some((3, 1, 278.))
                })?;
                if !held {
                    return Err(format!(
                        "{step:?} lost the grid's focus, selection or resized column."
                    ));
                }
            }
        }
        Ok(())
    }

    /// The page cache and prefetching in the window (P2.1b.2). Payloads has
    /// 205 rows: pages of 100, 100 and 5. Once a page is presented, the next
    /// one is prefetched; Next then shows it in the same update, with no
    /// read in flight and no loading state, keeping the grid, its focus,
    /// selection and column width. Nothing is prefetched past the end. Going
    /// back is served from the cache. Idle, nothing more runs. A step while
    /// its page is prefetched joins it. Refresh reads.
    async fn check_page_cache(&self, cx: &mut AsyncApp, payloads: usize) -> Result<(), String> {
        // Counted from here: earlier checks prefetched too.
        let base = self.update(cx, |pane, window, cx| {
            pane.fixture_forget_pages();
            let (base, _, cache) = pane.fixture_navigation();
            pane.load_at(payloads, 0, window, cx);
            (base, cache)
        })?;
        let (base, base_cache) = base;
        self.wait_for_page(cx, 0, 100).await?;
        let prefetched = |count: u64| {
            move |pane: &PostgresPane, _: &App| {
                let (navigation, in_flight, _) = pane.fixture_navigation();
                (navigation.prefetches >= base.prefetches + count && in_flight == 0)
                    .then_some(navigation)
            }
        };
        let before = self
            .wait_for(cx, "the first prefetch", prefetched(1))
            .await?;
        type Hit = (bool, Option<(Option<usize>, usize)>, bool, bool);
        let step = |step: Step| {
            move |pane: &mut PostgresPane,
                  window: &mut Window,
                  cx: &mut Context<PostgresPane>|
                  -> Hit {
                let grid = pane.page.as_ref().expect("a page").grid.clone();
                let focus = grid.read(cx).focus_handle(cx);
                grid.update(cx, |view, cx| view.fixture_select(3, 1, 278., cx));
                let hits = pane.fixture_navigation().0.cache_hits;
                pane.go(step, window, cx);
                let shown_at_once = !pane.busy()
                    && pane.status().caption.is_none()
                    && pane.fixture_navigation().0.cache_hits == hits + 1;
                let kept = pane.page.as_ref().unwrap().grid == grid
                    && focus.is_focused(window)
                    && grid.read(cx).fixture_selection(cx) == Some((3, 1, 278.));
                (
                    shown_at_once,
                    pane.fixture_place(),
                    kept,
                    pane.status().pages.is_some(),
                )
            }
        };
        let expect_hit = |what: &str, hit: Hit, place: (Option<usize>, usize)| {
            if hit != (true, Some(place), true, true) {
                return Err(format!(
                    "{what} was not shown from the cache at once with the grid kept: {hit:?}"
                ));
            }
            Ok(())
        };
        let hit = self.update(cx, step(Step::Next))?;
        expect_hit("Next to a prefetched page", hit, (Some(100), 100))?;
        self.wait_for(cx, "the second prefetch", prefetched(2))
            .await?;
        let hit = self.update(cx, step(Step::Next))?;
        expect_hit("Next to the last page", hit, (Some(200), 5))?;
        // At the end: nothing to prefetch forward.
        cx.background_executor()
            .timer(Duration::from_millis(300))
            .await;
        let (navigation, in_flight, _) = self.update(cx, |pane, _, _| pane.fixture_navigation())?;
        if navigation.prefetches != base.prefetches + 2 || in_flight != 0 {
            return Err(format!(
                "A prefetch went past the end: {navigation:?}, {in_flight}"
            ));
        }
        let hit = self.update(cx, step(Step::Previous))?;
        expect_hit("Previous by adjacency", hit, (Some(100), 100))?;
        let hit = self.update(cx, step(Step::Previous))?;
        expect_hit("Previous to the first page", hit, (Some(0), 100))?;
        // Idle: nothing is read or prefetched while the reader does nothing.
        let (idle, _, _) = self.update(cx, |pane, _, _| pane.fixture_navigation())?;
        cx.background_executor()
            .timer(Duration::from_millis(500))
            .await;
        let (later, in_flight, cache) = self.update(cx, |pane, _, _| pane.fixture_navigation())?;
        if later != idle || in_flight != 0 {
            return Err(format!("Work continued while idle: {idle:?} → {later:?}"));
        }
        if idle.reads != before.reads || cache.prefetched_used != base_cache.prefetched_used + 2 {
            return Err(format!(
                "Cached steps read the server: {before:?} → {idle:?}, {cache:?}"
            ));
        }
        // A step while its page is being prefetched joins the prefetch: on
        // the pane's own executor, within the request's deadline, with no
        // read of its own. Forward first (a read: the cache is emptied), so
        // the prefetch goes the same way.
        self.update(cx, |pane, window, cx| {
            pane.fixture_forget_pages();
            pane.go(Step::Next, window, cx);
        })?;
        self.wait_for_page(cx, 100, 100).await?;
        let (ahead, _, _) = self.update(cx, |pane, window, cx| {
            pane.fixture_forget_pages();
            let before = pane.fixture_navigation();
            pane.prefetch(window, cx);
            pane.go(Step::Next, window, cx);
            before
        })?;
        self.wait_for_page(cx, 200, 5).await?;
        let (joined, _, _) = self.update(cx, |pane, _, _| pane.fixture_navigation())?;
        if joined.joined != ahead.joined + 1
            || joined.reads != ahead.reads
            || joined.prefetches != ahead.prefetches + 1
        {
            return Err(format!(
                "Next did not join the prefetch in flight: {ahead:?} → {joined:?}"
            ));
        }
        // Refresh reads, and says so while it does.
        let refreshing = self.update(cx, |pane, window, cx| {
            pane.refresh(window, cx);
            pane.busy()
        })?;
        self.wait_for_page(cx, 200, 5).await?;
        let (after, _, _) = self.update(cx, |pane, _, _| pane.fixture_navigation())?;
        if !refreshing || after.authoritative != idle.authoritative + 1 {
            return Err(format!(
                "Refresh did not read the server: {idle:?} → {after:?}"
            ));
        }
        let (total, peak) = PostgresPane::fixture_cache_total();
        eprintln!(
            "postgres fixture: page cache {cache:?}; app total {total} B, peak {peak} B; {after:?}"
        );
        Ok(())
    }

    async fn load(&self, cx: &mut AsyncApp, table: usize, offset: usize) -> Result<(), String> {
        self.update(cx, |pane, window, cx| {
            pane.load_at(table, offset, window, cx)
        })
    }

    async fn page(
        &self,
        cx: &mut AsyncApp,
        forward: bool,
        offset: usize,
        rows: usize,
    ) -> Result<(), String> {
        self.update(cx, |pane, window, cx| pane.step_page(forward, window, cx))?;
        self.wait_for_page(cx, offset, rows).await
    }

    async fn wait_for_page(
        &self,
        cx: &mut AsyncApp,
        offset: usize,
        rows: usize,
    ) -> Result<(), String> {
        self.wait_for(cx, "the requested page", |pane, _| {
            let page = pane.page.as_ref()?;
            (!pane.busy() && page.paging.position() == Some(offset) && page.paging.rows() == rows)
                .then_some(())
        })
        .await
    }

    fn pick(&self, cx: &mut AsyncApp, row: usize, col: usize) -> Result<(), String> {
        self.update(cx, |pane, _, cx| {
            let grid = pane.page.as_ref().expect("a page is open").grid.clone();
            grid.update(cx, |view, cx| view.fixture_pick(row, col, cx));
        })
    }

    /// Checks the selection, then waits for the footer to be drawn again with
    /// the expected value and tooltip (or empty), and checks what copy gives.
    /// `stale` is what the footer said before the page changed; it must have
    /// been replaced by a draw, not merely differ from the expectation.
    async fn expect(
        &self,
        cx: &mut AsyncApp,
        step: &str,
        selection: Option<(usize, usize)>,
        footer: Option<(&str, &str, usize)>,
        stale: Option<&Shown>,
    ) -> Result<Shown, String> {
        let fail = |what: &str| format!("{step}: {what}");
        let started = Instant::now();
        loop {
            let seen = self.update(cx, |pane, _, cx| {
                let grid = pane.page.as_ref().expect("a page is open").grid.read(cx);
                let status = pane.selected_value(cx).expect("the grid has a footer");
                let (draws, drawn) = status.read(cx).fixture_drawn();
                let footer = status.entity_id();
                (
                    grid.fixture_cell(cx),
                    grid.fixture_copy(cx),
                    footer,
                    draws,
                    drawn,
                )
            })?;
            let (selected, copy, footer_id, draws, drawn) = seen;
            if selected != selection {
                return Err(fail(&format!(
                    "selected {selected:?}, expected {selection:?}"
                )));
            }
            let shown = drawn;
            let want = footer.map(|(column, value, row)| {
                (value.to_owned(), format!("{column} · Row {row}\n{value}"))
            });
            let fresh = stale.is_none_or(|stale| footer_id != stale.footer || draws > stale.draws);
            if shown == want && fresh {
                let expected_copy = footer.map(|(_, value, _)| Some(value.to_owned()));
                if copy != expected_copy {
                    return Err(fail(&format!(
                        "copy gave {copy:?}, expected {expected_copy:?}"
                    )));
                }
                return Ok(Shown {
                    footer: footer_id,
                    draws,
                    value: shown.as_ref().map(|shown| shown.0.clone()),
                    tooltip: shown.map(|shown| shown.1),
                });
            }
            if started.elapsed() > Duration::from_secs(10) {
                return Err(fail(&format!(
                    "the footer showed {shown:?} after {draws} draws, expected {want:?} (fresh: {fresh})"
                )));
            }
            cx.background_executor()
                .timer(Duration::from_millis(5))
                .await;
        }
    }

    /// Real failures drive the same states the project switcher uses: a
    /// rejected login waits for the user, an unreachable server will retry.
    async fn check_failure_states(
        &self,
        cx: &mut AsyncApp,
        user: &str,
        password: &str,
    ) -> Result<(), String> {
        let closed_port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .and_then(|listener| listener.local_addr())
            .map_err(|_| "No free port for the unreachable-server check.")?
            .port()
            .to_string();
        let real_port = self.update(cx, |pane, _, cx| {
            pane.form.port.read(cx).value().to_string()
        })?;
        for (port, secret, expected) in [
            (&real_port, "definitely-not-the-password", "needs password"),
            (&closed_port, password, "offline"),
            (&real_port, password, "online"),
        ] {
            self.update(cx, |pane, window, cx| {
                for (field, value) in [
                    (&pane.form.port, port.as_str()),
                    (&pane.form.user, user),
                    (&pane.form.password, secret),
                ] {
                    field.update(cx, |state, cx| state.set_value(value, window, cx));
                }
                pane.connect(window, cx);
            })?;
            let started = Instant::now();
            loop {
                let (pending, link) = self.update(cx, |pane, _, _| (pane.busy(), pane.link))?;
                if !pending {
                    let matches = match expected {
                        "needs password" => link == Link::NeedsPassword,
                        "offline" => matches!(link, Link::Offline { attempts: 1, .. }),
                        _ => link.is_online(),
                    };
                    if !matches {
                        return Err(format!("Expected {expected}, found {link:?}."));
                    }
                    break;
                }
                if started.elapsed() > Duration::from_secs(20) {
                    return Err(format!("Timed out waiting for {expected}."));
                }
                cx.background_executor()
                    .timer(Duration::from_millis(5))
                    .await;
            }
            // A rejected login must not retry by itself.
            if expected == "needs password" {
                let due = self.update(cx, |pane, _, _| {
                    pane.link.due(crate::supabase::store::now() + 3_600)
                })?;
                if due {
                    return Err("A rejected login was due for an automatic retry.".into());
                }
            }
            self.update(cx, |pane, _, cx| pane.disconnect(cx))?;
        }
        Ok(())
    }

    /// Saved projects: a missing password asks instead of guessing, a saved
    /// one connects by itself, and the tables from last time stay visible
    /// while the server is unreachable.
    async fn check_projects(
        &self,
        cx: &mut AsyncApp,
        user: &str,
        password: &str,
    ) -> Result<(), String> {
        use std::cell::RefCell;
        use std::rc::Rc;

        use super::{Endpoint, PaneEvent};
        use crate::supabase::cache::CatalogSnapshot;
        use crate::supabase::credentials::SecretStore as _;
        use crate::supabase::store::Profile;

        let (port, ca, secrets) = self.update(cx, |pane, _, cx| {
            (
                pane.form.port.read(cx).value().to_string(),
                pane.form.ca_file.read(cx).value().to_string(),
                pane.secrets.clone(),
            )
        })?;
        let closed_port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .and_then(|listener| listener.local_addr())
            .map_err(|_| "No free port for the unreachable-server check.")?
            .port();
        let endpoint = |port: &str| Endpoint {
            host: "localhost".into(),
            port: port.parse().unwrap(),
            database: "postgres".into(),
            user: user.to_owned(),
            ca_file: Some(ca.clone().into()),
        };
        let profile = |port: &str| Profile::new(None, None, "fixture project", &endpoint(port));
        type Seen = Rc<RefCell<(Vec<Link>, Vec<CatalogSnapshot>)>>;

        // Opens a project pane and records what it announces.
        let open = |profile: Profile,
                    saved: Option<(Arc<CatalogSnapshot>, i64)>,
                    cx: &mut AsyncApp| {
            let secrets = secrets.clone();
            let seen: Seen = Rc::default();
            let watcher = seen.clone();
            let pane = cx
                .update_window(self.window, |_, window, cx| {
                    let pane = cx.new(|cx| {
                        PostgresPane::for_profile(&profile, saved, Link::Idle, secrets, window, cx)
                    });
                    cx.subscribe(&pane, move |_, event: &PaneEvent, _| match event {
                        PaneEvent::Link(link) => watcher.borrow_mut().0.push(*link),
                        PaneEvent::Catalog(snapshot) => {
                            watcher.borrow_mut().1.push(snapshot.clone())
                        }
                        PaneEvent::Save(_)
                        | PaneEvent::PageSettled(_)
                        | PaneEvent::CatalogDismissed => {}
                    })
                    .detach();
                    pane
                })
                .map_err(|_| "The fixture window closed.".to_string())?;
            Ok::<_, String>((pane, seen))
        };
        let settle =
            async |pane: &Entity<PostgresPane>, cx: &mut AsyncApp| -> Result<Link, String> {
                let started = Instant::now();
                loop {
                    let state = cx.update(|cx| {
                        let pane = pane.read(cx);
                        (pane.busy(), pane.link)
                    });
                    if !state.0 && !matches!(state.1, Link::Idle | Link::Connecting { .. }) {
                        return Ok(state.1);
                    }
                    if started.elapsed() > Duration::from_secs(20) {
                        return Err("Timed out waiting for a project to settle.".into());
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(5))
                        .await;
                }
            };
        let activate = |pane: &Entity<PostgresPane>, active: bool, cx: &mut AsyncApp| {
            cx.update_window(self.window, |_, window, cx| {
                pane.update(cx, |pane, cx| pane.set_active(active, window, cx))
            })
            .map_err(|_| "The fixture window closed.".to_string())
        };

        // 1. Nothing saved: ask for the password, do not try an empty one.
        let (first, first_seen) = open(profile(&port), None, cx)?;
        activate(&first, true, cx)?;
        let link = settle(&first, cx).await?;
        let asked = cx.update(|cx| {
            let pane = first.read(cx);
            link == Link::NeedsPassword
                && pane.session.is_none()
                && !link.due(crate::supabase::store::now() + 3_600)
        });
        if !asked {
            return Err(format!("A project without a saved password was {link:?}."));
        }

        // 2. Typing it connects, saves it, and announces the tables.
        let typed = password.to_owned();
        cx.update_window(self.window, |_, window, cx| {
            first.update(cx, |pane, cx| {
                pane.form
                    .password
                    .update(cx, |state, cx| state.set_value(typed, window, cx));
                pane.connect(window, cx);
            })
        })
        .map_err(|_| "The fixture window closed.".to_string())?;
        let link = settle(&first, cx).await?;
        if !link.is_online() {
            return Err(format!("A project with its password was {link:?}."));
        }
        let key = endpoint(&port).keychain_key();
        let stored = secrets
            .read(&key)
            .await
            .map_err(|error| error.to_string())?;
        if stored
            .is_none_or(|(owner, secret)| owner != user || secret.as_slice() != password.as_bytes())
        {
            return Err("The typed password was not saved for the project.".into());
        }
        let snapshot = first_seen
            .borrow()
            .1
            .last()
            .cloned()
            .ok_or("A live project did not announce its tables.")?;
        if !snapshot
            .tables
            .iter()
            .any(|t| t.schema == "Demo Space" && t.name == "Payloads")
        {
            return Err("The announced tables are missing the demo table.".into());
        }
        let links = first_seen.borrow().0.clone();
        if !matches!(links.first(), Some(Link::Connecting { .. }))
            || links.last() != Some(&Link::Online)
        {
            return Err(format!("Unexpected link sequence {links:?}."));
        }

        // 3. The next pane for the same project connects with the saved password.
        let cached = Arc::new(snapshot);
        let (second, _) = open(
            profile(&port),
            Some((cached.clone(), crate::supabase::store::now() - 120)),
            cx,
        )?;
        let cached_shown = cx.update(|cx| second.read(cx).saved.is_some());
        activate(&second, true, cx)?;
        let link = settle(&second, cx).await?;
        if !cached_shown || !link.is_online() {
            return Err(format!("A project with a saved password was {link:?}."));
        }
        self.check_release_during_read(&second, cx).await?;

        // 4. Unreachable: the last tables stay, and a project in the
        //    background does not retry.
        let (offline, offline_seen) = open(
            profile(&closed_port.to_string()),
            Some((cached.clone(), crate::supabase::store::now() - 60)),
            cx,
        )?;
        let key = endpoint(&closed_port.to_string()).keychain_key();
        secrets
            .write(&key, user, password.as_bytes())
            .await
            .map_err(|error| error.to_string())?;
        activate(&offline, true, cx)?;
        let link = settle(&offline, cx).await?;
        activate(&offline, false, cx)?;
        let kept = cx.update(|cx| {
            let pane = offline.read(cx);
            pane.saved
                .as_ref()
                .is_some_and(|saved| saved.snapshot.tables.len() == cached.tables.len())
                && pane.session.is_none()
        });
        if !matches!(link, Link::Offline { attempts: 1, .. }) || !kept {
            return Err(format!(
                "An unreachable project was {link:?}, kept tables: {kept}."
            ));
        }
        if offline_seen.borrow().0.last() != Some(&link) {
            return Err("The offline state was not announced.".into());
        }

        // 5. A saved password the server rejects waits for the user.
        let (rejected, _) = open(profile(&port), None, cx)?;
        secrets
            .write(
                &endpoint(&port).keychain_key(),
                user,
                b"definitely-not-the-password",
            )
            .await
            .map_err(|error| error.to_string())?;
        activate(&rejected, true, cx)?;
        let link = settle(&rejected, cx).await?;
        if link != Link::NeedsPassword || link.due(crate::supabase::store::now() + 3_600) {
            return Err(format!("A rejected saved password was {link:?}."));
        }
        Ok(())
    }

    /// Requests made while a read is in flight are ignored, as before the
    /// read had its own slot: the read keeps its id, its table and its page,
    /// and the next request after it lands starts a new read.
    async fn check_repeated_requests(
        &self,
        cx: &mut AsyncApp,
        payloads: usize,
        wide: usize,
    ) -> Result<(), String> {
        let (first, ignored) = self.update(cx, |pane, window, cx| {
            // A cached page would be shown at once, with no read in flight.
            pane.fixture_forget_pages();
            pane.load_at(payloads, 0, window, cx);
            let first = pane.reads.active();
            pane.load_at(wide, 0, window, cx);
            pane.load_at(payloads, 100, window, cx);
            pane.step_page(true, window, cx);
            pane.refresh(window, cx);
            let ignored = pane.reads.active() == first && pane.selected_table == Some(payloads);
            (first, ignored)
        })?;
        if first.is_none() || !ignored {
            return Err("A request made during a read replaced the read in flight.".into());
        }
        self.wait_for_cell(cx, 0, 0, "1").await?;
        let next = self.update(cx, |pane, window, cx| {
            pane.load_at(wide, 0, window, cx);
            pane.reads.active()
        })?;
        if next.is_none() || next == first {
            return Err("No new read started once the first had landed.".into());
        }
        self.wait_for_cell(cx, 0, 0, "1").await
    }

    /// P2.1c.2 sorting, through the controls' own entry points: header clicks,
    /// the popover's draft, Apply and Cancel. `Fidelity.Paged` has 130 rows
    /// whose `code` runs with `id`, so the order shows in the first row.
    async fn check_sorting(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let (paged, other) = self
            .update(cx, |pane, _, _| {
                let tables = &pane.session.as_ref()?.tables;
                let paged = tables.iter().position(|t| t.label() == "Fidelity.Paged")?;
                let other = tables
                    .iter()
                    .position(|t| t.label() == "Demo Space.Composite")?;
                Some((paged, other))
            })?
            .ok_or("Fidelity.Paged or Demo Space.Composite is missing.")?;
        let first_is = |text: &'static str| {
            move |pane: &PostgresPane, cx: &App| {
                let page = pane.page.as_ref()?;
                if pane.busy() {
                    return None;
                }
                match page.grid.read(cx).first_rendered_cell(0, cx) {
                    Some(Cell::Text(value)) if value == text => Some(()),
                    _ => None,
                }
            }
        };
        let (id, code) = (0, 1);
        let ordering = |pane: &PostgresPane| -> Vec<(i16, bool)> {
            pane.applied_view()
                .ordering
                .keys()
                .iter()
                .map(|key| (key.attnum, key.descending))
                .collect()
        };

        self.update(cx, |pane, window, cx| pane.load_at(paged, 0, window, cx))?;
        self.wait_for(cx, "the unsorted first page", first_is("1"))
            .await?;
        let (attnum_id, attnum_code) = self.update(cx, |pane, _, _| {
            let meta = pane.page.as_ref().unwrap().shown.meta().clone();
            (meta.columns[id].attnum, meta.columns[code].attnum)
        })?;

        // 1. Opening, editing and cancelling the popover reads nothing.
        let before = self.update(cx, |pane, _, _| pane.fixture_navigation().0)?;
        let drafted = self.update(cx, |pane, window, cx| {
            // A person who pressed S was in the grid.
            let grid_focus = pane.page.as_ref().unwrap().grid.read(cx).focus_handle(cx);
            window.focus(&grid_focus, cx);
            pane.open_sort(window, cx);
            let editor = pane.sort_editor.clone().expect("the popover opens");
            editor.update(cx, |editor, cx| {
                editor.add(window, cx);
                editor.toggle_direction(0, window, cx);
                editor.toggle_nulls(0, cx);
            });
            let drafted = editor.read(cx).draft().len();
            let focused = editor.read(cx).focus_handle().is_focused(window);
            pane.close_sort(window, cx);
            let grid_focus = pane.page.as_ref().unwrap().grid.read(cx).focus_handle(cx);
            (
                drafted,
                focused,
                grid_focus.is_focused(window),
                pane.applied_view().ordering.keys().len(),
            )
        })?;
        let after = self.update(cx, |pane, _, _| pane.fixture_navigation().0)?;
        if drafted != (1, true, true, 0) || after != before {
            return Err(format!(
                "Editing and cancelling a sort changed something: {drafted:?}, reads {} -> {}.",
                before.reads, after.reads
            ));
        }

        // 2. Header clicks cycle ascending, descending, unsorted.
        self.update(cx, |pane, window, cx| {
            pane.header_sort(code, false, window, cx)
        })?;
        self.wait_for(cx, "ascending by code", first_is("1"))
            .await?;
        let asc = self.update(cx, |pane, _, _| ordering(pane))?;
        self.update(cx, |pane, window, cx| {
            pane.header_sort(code, false, window, cx)
        })?;
        self.wait_for(cx, "descending by code", first_is("130"))
            .await?;
        let desc = self.update(cx, |pane, _, _| ordering(pane))?;
        let reads = self.update(cx, |pane, _, _| pane.fixture_navigation().0)?;
        // The unsorted first page was cached when the table opened.
        self.update(cx, |pane, window, cx| {
            pane.header_sort(code, false, window, cx)
        })?;
        self.wait_for(cx, "unsorted again", first_is("1")).await?;
        let unsorted = self.update(cx, |pane, _, _| ordering(pane))?;
        let back = self.update(cx, |pane, _, _| pane.fixture_navigation().0)?;
        if asc != [(attnum_code, false)] || desc != [(attnum_code, true)] || !unsorted.is_empty() {
            return Err(format!(
                "The header cycle went {asc:?}, {desc:?}, {unsorted:?}."
            ));
        }
        if back.reads != reads.reads || back.cache_hits != reads.cache_hits + 1 {
            return Err("Returning to a cached view read the table again.".into());
        }

        // 3. Shift-click adds a secondary sort; priorities show on the page.
        self.update(cx, |pane, window, cx| {
            pane.header_sort(code, false, window, cx)
        })?;
        self.wait_for(cx, "ascending by code", first_is("1"))
            .await?;
        self.update(cx, |pane, window, cx| {
            pane.header_sort(id, true, window, cx)
        })?;
        self.wait_for(cx, "ascending by code, then id", first_is("1"))
            .await?;
        let marks = self.update(cx, |pane, _, _| {
            let page = pane.page.as_ref().unwrap();
            (
                page.shown.sort_mark(code).map(|m| (m.priority, m.of)),
                page.shown.sort_mark(id).map(|m| (m.priority, m.of)),
            )
        })?;
        if marks != (Some((1, 2)), Some((2, 2))) {
            return Err(format!("Sort priorities were {marks:?}."));
        }

        // 4. Apply from the popover: reorder, flip, and the view changes once.
        self.update(cx, |pane, window, cx| {
            pane.open_sort(window, cx);
            let editor = pane.sort_editor.clone().unwrap();
            editor.update(cx, |editor, cx| {
                editor.move_up(1, window, cx);
                editor.toggle_direction(0, window, cx);
                editor.apply(cx);
            });
        })?;
        self.wait_for(cx, "descending by id, then code", first_is("130"))
            .await?;
        let (applied, open) = self.update(cx, |pane, _, _| (ordering(pane), pane.sort_open()))?;
        if applied != [(attnum_id, true), (attnum_code, false)] || open {
            return Err(format!("Apply left {applied:?}, popover open: {open}."));
        }

        // A rejected sort keeps the exact prior rows, indicators and ordering.
        self.update(cx, |pane, window, cx| {
            let before = pane.page.as_ref().unwrap().shown.clone();
            let announced = pane.view_announcement.clone();
            pane.view_pending = true;
            pane.view_pending_announce = true;
            pane.apply_page(Err(ReadError::columns_changed()), None, window, cx);
            assert!(Arc::ptr_eq(&pane.page.as_ref().unwrap().shown, &before));
            assert_eq!(ordering(pane), [(attnum_id, true), (attnum_code, false)]);
            assert_eq!(pane.view_announcement, announced);
            assert!(!pane.view_pending && !pane.view_pending_announce);
            assert!(pane.error.is_some());
        })?;

        // 5. A change asked for during a read is ignored, never queued.
        let ignored = self.update(cx, |pane, window, cx| {
            pane.refresh(window, cx);
            let reading = pane.busy();
            pane.header_sort(code, false, window, cx);
            reading && ordering(pane) == [(attnum_id, true), (attnum_code, false)]
        })?;
        if !ignored {
            return Err("A sort asked for during a read was not ignored.".into());
        }
        self.wait_for(cx, "the refresh", first_is("130")).await?;

        // Leave a changed draft on A. B has a different meaning for attnum 2.
        let stale = self.update(cx, |pane, window, cx| {
            pane.open_sort(window, cx);
            let editor = pane.sort_editor.clone().unwrap();
            editor.update(cx, |editor, cx| editor.toggle_direction(1, window, cx));
            pane.header_sort(id, false, window, cx);
            assert_eq!(ordering(pane), [(attnum_id, true), (attnum_code, false)]);
            pane.open_from_catalog(other, None, window, cx);
            editor
        })?;
        self.wait_for(cx, "the other table", |pane, _| {
            (!pane.busy() && pane.selected_table == Some(other) && pane.page.is_some())
                .then_some(())
        })
        .await?;
        let other_view = self.update(cx, |pane, window, cx| {
            let meta = pane.page.as_ref().unwrap().shown.meta();
            let stale_column = &stale.read(cx).meta().columns[code];
            assert_eq!(meta.columns[code].attnum, stale_column.attnum);
            assert_ne!(meta.columns[code].name, stale_column.name);
            assert!(!pane.sort_open(), "table switch kept A's draft open");
            pane.open_sort(window, cx);
            let fresh = pane.sort_editor.clone().unwrap();
            stale.update(cx, |editor, cx| editor.apply(cx));
            assert_eq!(pane.sort_editor.as_ref(), Some(&fresh));
            pane.close_sort(window, cx);
            ordering(pane)
        })?;
        self.update(cx, |pane, window, cx| {
            pane.open_from_catalog(paged, None, window, cx)
        })?;
        self.wait_for(cx, "the first table, as it was left", first_is("130"))
            .await?;
        let back = self.update(cx, |pane, _, _| ordering(pane))?;
        if !other_view.is_empty() || back != [(attnum_id, true), (attnum_code, false)] {
            return Err(format!(
                "Switching tables lost a view: {other_view:?}, {back:?}."
            ));
        }

        // 7. Clear returns to the key order, and a session's end forgets it.
        self.update(cx, |pane, window, cx| {
            pane.open_sort(window, cx);
            pane.sort_editor.clone().unwrap().update(cx, |editor, cx| {
                editor.clear(window, cx);
                editor.apply(cx);
            });
        })?;
        self.wait_for(cx, "the unsorted page", first_is("1"))
            .await?;
        let cleared = self.update(cx, |pane, _, _| (ordering(pane), pane.views.len()))?;
        if cleared != (Vec::new(), 0) {
            return Err(format!("Clear left {cleared:?}."));
        }
        self.update(cx, |pane, window, cx| {
            pane.open_sort(window, cx);
            let editor = pane.sort_editor.clone().unwrap();
            editor.update(cx, |editor, cx| editor.add(window, cx));
            pane.set_active(false, window, cx);
            pane.set_active(true, window, cx);
            editor.update(cx, |editor, cx| editor.apply(cx));
            assert!(!pane.sort_open());
            assert!(ordering(pane).is_empty());
        })?;
        let keyless = self.update(cx, |pane, _, _| {
            pane.session
                .as_ref()
                .unwrap()
                .tables
                .iter()
                .position(|table| table.label() == "Fidelity.Keyless")
                .expect("keyless table in fixture")
        })?;
        self.update(cx, |pane, window, cx| {
            pane.open_from_catalog(keyless, None, window, cx)
        })?;
        self.wait_for(cx, "unordered keyless preview", |pane, _| {
            let page = pane.page.as_ref()?;
            (pane.selected_table == Some(keyless) && !pane.busy() && !page.shown.ordered)
                .then_some(())
        })
        .await?;
        self.update(cx, |pane, window, cx| {
            pane.header_sort(0, false, window, cx)
        })?;
        self.wait_for(cx, "the sorted keyless table", first_is("a"))
            .await?;
        self.update(cx, |pane, window, cx| pane.fixture_clear_sort(window, cx))?;
        self.wait_for(cx, "the keyless ordering announcement", |pane, _| {
            (pane.view_announcement == "Sorting cleared. Rows have no guaranteed order."
                && !pane.busy())
            .then_some(())
        })
        .await?;
        Ok(())
    }

    /// Waits past the time a local read or connection takes, then checks
    /// that nothing arrived: no session, no rows, no error, nothing running.
    async fn expect_quiet(&self, cx: &mut AsyncApp, what: &str) -> Result<(), String> {
        cx.background_executor()
            .timer(Duration::from_millis(500))
            .await;
        let quiet = self.update(cx, |pane, _, _| {
            pane.session.is_none()
                && pane.page.is_none()
                && pane.error.is_none()
                && !pane.busy()
                && pane.link == Link::Idle
        })?;
        if quiet {
            Ok(())
        } else {
            Err(format!("Something arrived after {what}."))
        }
    }

    /// Cancelling a connection attempt drops it: no session appears later.
    /// A second request while it is pending is ignored (a real one would
    /// replace the password field).
    async fn check_connect_cancelled(
        &self,
        cx: &mut AsyncApp,
        password: &str,
    ) -> Result<(), String> {
        let (repeated_ignored, cancelled) = self.update(cx, |pane, window, cx| {
            pane.form
                .password
                .update(cx, |state, cx| state.set_value(password, window, cx));
            pane.connect(window, cx);
            let field = pane.form.password.entity_id();
            pane.connect(window, cx);
            let repeated_ignored =
                pane.connecting.is_some() && pane.form.password.entity_id() == field;
            pane.disconnect(cx);
            (repeated_ignored, !pane.busy() && pane.link == Link::Idle)
        })?;
        if !repeated_ignored {
            return Err("A second connection request replaced the attempt in flight.".into());
        }
        if !cancelled {
            return Err("Disconnecting during a connection attempt left it running.".into());
        }
        self.expect_quiet(cx, "a cancelled connection attempt")
            .await
    }

    /// A read the server refuses leaves the session usable: the error is
    /// shown, the read is over, and the next read starts and lands. In
    /// `rustbase_slow`, `rustbase_other` may read `refused_rows`, whose row
    /// policy raises, and `slow_rows`, where no policy lets it see a row.
    async fn check_rejected_read(
        &self,
        cx: &mut AsyncApp,
        user: &str,
        password: &str,
    ) -> Result<(), String> {
        self.update(cx, |pane, window, cx| {
            for (field, value) in [
                (&pane.form.database, "rustbase_slow"),
                (&pane.form.user, user),
                (&pane.form.password, password),
            ] {
                field.update(cx, |state, cx| state.set_value(value, window, cx));
            }
            pane.connect(window, cx);
        })?;
        let (refused, empty) = self
            .wait_for(cx, "the refused table's catalog", |pane, _| {
                let tables = &pane.session.as_ref()?.tables;
                let find = |label: &str| tables.iter().position(|table| table.label() == label);
                find("public.refused_rows").zip(find("public.slow_rows"))
            })
            .await?;
        self.update(cx, |pane, window, cx| pane.load_at(refused, 0, window, cx))?;
        let started = Instant::now();
        let (error, live) = loop {
            let state = self.update(cx, |pane, _, _| {
                (!pane.busy()).then(|| (pane.error.clone(), pane.session.is_some()))
            })?;
            if let Some(state) = state {
                break state;
            }
            if started.elapsed() > Duration::from_secs(20) {
                return Err("Timed out waiting for the refused read.".into());
            }
            cx.background_executor()
                .timer(Duration::from_millis(5))
                .await;
        };
        if !error.is_some_and(|error| error.contains("SQLSTATE P0001")) || !live {
            return Err("A refused read did not report its error on a live session.".into());
        }
        let restarted = self.update(cx, |pane, window, cx| {
            pane.load_at(empty, 0, window, cx);
            pane.reads.active().is_some() && pane.error.is_none()
        })?;
        if !restarted {
            return Err("No read could start after a refused one.".into());
        }
        self.wait_for(cx, "the read after the refused one", |pane, _| {
            let page = pane.page.as_ref()?;
            (!pane.busy() && pane.selected_table == Some(empty) && page.paging.rows() == 0)
                .then_some(())
        })
        .await?;
        self.update(cx, |pane, window, cx| {
            pane.disconnect(cx);
            pane.form
                .database
                .update(cx, |state, cx| state.set_value("postgres", window, cx));
        })
    }

    /// The app closes a project, to make room or because its account was
    /// removed, while the project is reading: the read stops with it, and its
    /// result, delivered late, changes nothing.
    async fn check_release_during_read(
        &self,
        pane: &Entity<PostgresPane>,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        let closed = |cx: &mut AsyncApp| {
            cx.update(|cx| {
                let pane = pane.read(cx);
                pane.page.is_none() && pane.error.is_none() && !pane.fixture_has_work()
            })
        };
        let read = cx
            .update_window(self.window, |_, window, cx| {
                pane.update(cx, |pane, cx| {
                    pane.load_at(0, 0, window, cx);
                    let read = pane.reads.active();
                    pane.release();
                    read
                })
            })
            .map_err(|_| "The fixture window closed.".to_string())?
            .ok_or("A project's page read did not start.")?;
        if !closed(cx) {
            return Err("Closing a project left its read running.".into());
        }
        cx.background_executor()
            .timer(Duration::from_millis(500))
            .await;
        cx.update_window(self.window, |_, window, cx| {
            pane.update(cx, |pane, cx| {
                pane.complete_read(read, Ok(Arc::new(TablePage::synthetic())), None, window, cx)
            })
        })
        .map_err(|_| "The fixture window closed.".to_string())?;
        if !closed(cx) {
            return Err("A closed project's read delivered rows.".into());
        }
        Ok(())
    }

    /// Stop, through the pane, against reads the server is seen running (an
    /// observer watches pg_stat_activity in `rustbase_cancel`): rows already
    /// shown stay, repeated and stale stops do nothing, the session takes the
    /// next read, and disconnecting or closing the project during a read
    /// ends its statement on the server instead of leaving it to the 10 s
    /// statement timeout.
    async fn check_stops(
        &self,
        cx: &mut AsyncApp,
        port: &str,
        ca: &str,
        user: &str,
        password: &str,
    ) -> Result<(), String> {
        let port: u16 = port.parse().map_err(|_| "Bad fixture port.")?;
        let watcher = Observer::connect(port, ca, password).await?;
        let locker = Observer::connect(port, ca, password).await?;
        let connect = |cx: &mut AsyncApp| {
            self.update(cx, |pane, window, cx| {
                for (field, value) in [
                    (&pane.form.database, "rustbase_cancel"),
                    (&pane.form.user, user),
                    (&pane.form.password, password),
                ] {
                    field.update(cx, |state, cx| state.set_value(value, window, cx));
                }
                pane.connect(window, cx);
            })
        };
        connect(cx)?;
        let (paged, sleepy) = self
            .wait_for(cx, "the cancellation database's catalog", |pane, _| {
                let tables = &pane.session.as_ref()?.tables;
                let find = |label: &str| tables.iter().position(|table| table.label() == label);
                find("public.paged").zip(find("public.sleepy"))
            })
            .await?;

        // 1. A page read blocked on a lock is stopped. A second Stop sends
        //    nothing more.
        self.load(cx, paged, 0).await?;
        self.wait_for_page(cx, 0, 100).await?;
        locker
            .execute("BEGIN; LOCK TABLE public.paged IN ACCESS EXCLUSIVE MODE")
            .await?;
        let reading = self.update(cx, |pane, window, cx| {
            pane.step_page(true, window, cx);
            let status = pane.status();
            status.reading && !status.stopping
        })?;
        if !reading {
            return Err("A page read did not offer Stop.".into());
        }
        watcher
            .until(cx, "the read to wait on the lock", |activity| {
                activity.wait_event_type.as_deref() == Some("Lock")
            })
            .await?;
        let repeated = self.update(cx, |pane, _, cx| {
            let read = pane.reads.active();
            pane.stop_read(cx);
            let stopping = pane.status();
            pane.stop_read(cx);
            let again = pane.status();
            stopping.stopping && !stopping.reading && again.stopping && pane.reads.active() == read
        })?;
        if !repeated {
            return Err("Stop did not show Stopping, or a second Stop changed the read.".into());
        }
        // The request went out, so the connection is closed rather than
        // trusted (see `cancel`): the work area says the read stopped, names
        // the table, and does not call the server unreachable.
        self.closed_after_stop(cx, "the stopped page read", "public.paged")
            .await?;
        watcher
            .cleared(cx, "after the stop closed the connection")
            .await?;
        locker.execute("COMMIT").await?;
        connect(cx)?;
        self.wait_for(cx, "the session", |pane, _| {
            pane.session.as_ref().map(|_| ())
        })
        .await?;
        self.load(cx, paged, 100).await?;
        self.wait_for_page(cx, 100, 100).await?;
        watcher
            .until(cx, "the new session idle outside a transaction", |a| {
                a.idle()
            })
            .await?;

        // 2. A slow read is stopped the same way. A stale id from it cannot
        //    stop a read on the next session.
        self.load(cx, sleepy, 0).await?;
        watcher.until(cx, "the slow read", reads_sleepy).await?;
        let first = self.update(cx, |pane, _, cx| {
            let read = pane.reads.active();
            pane.stop_read(cx);
            read
        })?;
        self.closed_after_stop(cx, "the slow read to stop", "public.sleepy")
            .await?;
        watcher.gone(cx, "after the stop").await?;
        connect(cx)?;
        self.wait_for(cx, "the session", |pane, _| {
            pane.session.as_ref().map(|_| ())
        })
        .await?;
        self.load(cx, sleepy, 0).await?;
        watcher
            .until(cx, "the next slow read", reads_sleepy)
            .await?;
        let ignored = self.update(cx, |pane, _, _| {
            let first = first.expect("the first read had an id");
            !pane.reads.request_stop(first) && pane.status().reading
        })?;
        if !ignored {
            return Err("A finished read's id stopped the next read.".into());
        }
        watcher
            .still(cx, "running after a stale stop", reads_sleepy)
            .await?;

        // 3. Disconnect stays available while stopping, and ends it.
        self.update(cx, |pane, _, cx| {
            pane.stop_read(cx);
            pane.close_session(cx);
        })?;
        watcher
            .gone(cx, "after a disconnect while stopping")
            .await?;

        // 4. Disconnecting during a read cancels it on the server.
        connect(cx)?;
        self.wait_for(cx, "the session", |pane, _| {
            pane.session.as_ref().map(|_| ())
        })
        .await?;
        self.load(cx, sleepy, 0).await?;
        watcher.until(cx, "the slow read", reads_sleepy).await?;
        self.update(cx, |pane, _, cx| pane.close_session(cx))?;
        watcher.gone(cx, "after a disconnect").await?;

        // 5. So does closing the project (eviction, or removing its account).
        connect(cx)?;
        self.wait_for(cx, "the session", |pane, _| {
            pane.session.as_ref().map(|_| ())
        })
        .await?;
        self.load(cx, sleepy, 0).await?;
        watcher.until(cx, "the slow read", reads_sleepy).await?;
        let released = self.update(cx, |pane, _, _| {
            pane.release();
            !pane.fixture_has_work()
        })?;
        if !released {
            return Err("Closing a project left work running.".into());
        }
        watcher.gone(cx, "after the project closed").await?;
        if self.update(cx, |pane, _, _| pane.page.is_some() || pane.busy())? {
            return Err("A closed project's read delivered rows.".into());
        }
        self.update(cx, |pane, window, cx| {
            pane.disconnect(cx);
            pane.form
                .database
                .update(cx, |state, cx| state.set_value("postgres", window, cx));
        })
    }

    /// Waits for a stopped read to settle, and checks that its connection
    /// was closed: a "read stopped" card for `table`, no rows, and a link
    /// that is not offline (no automatic retry).
    async fn closed_after_stop(
        &self,
        cx: &mut AsyncApp,
        what: &str,
        table: &str,
    ) -> Result<(), String> {
        let started = Instant::now();
        loop {
            let state = self.update(cx, |pane, _, _| {
                (!pane.busy()).then(|| {
                    (
                        pane.session.is_none(),
                        pane.stopped.as_ref().map(|stopped| stopped.kind),
                        pane.stopped
                            .as_ref()
                            .and_then(|stopped| stopped.table.clone()),
                        pane.page.is_none(),
                        pane.link,
                    )
                })
            })?;
            if let Some((closed, kind, stopped_table, no_rows, link)) = state {
                let ok = closed
                    && kind == Some(ReadKind::StoppedAndClosed { timed_out: None })
                    && stopped_table.as_deref() == Some(table)
                    && no_rows
                    && !matches!(link, Link::Offline { .. });
                return if ok {
                    Ok(())
                } else {
                    Err(format!(
                        "{what}: expected the stop to close the connection, found closed {closed}, \
                         {kind:?}, table {stopped_table:?}, no rows {no_rows}, {link:?}"
                    ))
                };
            }
            if started.elapsed() > Duration::from_secs(20) {
                return Err(format!("Timed out waiting for {what}."));
            }
            cx.background_executor()
                .timer(Duration::from_millis(5))
                .await;
        }
    }

    async fn wait_for_cell(
        &self,
        cx: &mut AsyncApp,
        offset: usize,
        column: usize,
        text: &str,
    ) -> Result<(), String> {
        self.wait_for(cx, "the requested row to draw", |pane, cx| {
            let page = pane.page.as_ref()?;
            if pane.busy() || page.paging.position() != Some(offset) {
                return None;
            }
            match page.grid.read(cx).first_rendered_cell(column, cx) {
                Some(Cell::Text(value)) if value == text => Some(()),
                _ => None,
            }
        })
        .await
    }
}

/// The reader's statement on the slow table is running. Opened, it pages by
/// keyset (P2.1b.1): the statement running is then the FETCH from the page
/// cursor, whose text does not name the table; only `sleepy` is read here
/// while a read is awaited.
fn reads_sleepy(activity: &observe::Activity) -> bool {
    activity.running("sleepy") || activity.running("FETCH ALL FROM rustbase_page")
}

fn sample_footprint(name: &'static str) {
    if let Some(bytes) = metrics::footprint_bytes() {
        metrics::counter(name, bytes as f64 / 1_048_576.);
    }
}

/// An independent `rustbase_observer` connection to `rustbase_cancel`, run on
/// the PostgreSQL runtime, that watches `rustbase_reader`'s backends.
struct Observer {
    client: Arc<tokio_postgres::Client>,
}

impl Observer {
    async fn connect(port: u16, ca: &str, password: &str) -> Result<Self, String> {
        let (ca, password) = (std::path::PathBuf::from(ca), password.to_owned());
        let client = AbortOnDropHandle::new(super::connection::runtime()?.spawn(async move {
            observe::connect(port, &ca, password.as_bytes(), "rustbase_cancel").await
        }))
        .await
        .map_err(|_| "The observer task stopped.")??;
        Ok(Self {
            client: Arc::new(client),
        })
    }

    async fn execute(&self, sql: &'static str) -> Result<(), String> {
        let client = self.client.clone();
        AbortOnDropHandle::new(
            super::connection::runtime()?
                .spawn(async move { client.batch_execute(sql).await.map_err(|e| e.to_string()) }),
        )
        .await
        .map_err(|_| "The observer task stopped.")?
    }

    /// The reader's backends and what each is doing.
    async fn readers(&self) -> Result<Vec<observe::Activity>, String> {
        let client = self.client.clone();
        let found = AbortOnDropHandle::new(super::connection::runtime()?.spawn(async move {
            observe::backends_of(&client, "rustbase_reader", "rustbase_cancel").await
        }))
        .await
        .map_err(|_| "The observer task stopped.")??;
        Ok(found.into_iter().map(|(_, activity)| activity).collect())
    }

    /// Polls until a reader backend matches. The observation is the
    /// synchronization, not a fixed wait.
    async fn until(
        &self,
        cx: &mut AsyncApp,
        what: &str,
        matches: impl Fn(&observe::Activity) -> bool,
    ) -> Result<(), String> {
        let started = Instant::now();
        loop {
            if self.readers().await?.iter().any(&matches) {
                return Ok(());
            }
            if started.elapsed() > Duration::from_secs(15) {
                return Err(format!("The server never showed {what}."));
            }
            cx.background_executor()
                .timer(Duration::from_millis(2))
                .await;
        }
    }

    /// A reader backend still matches.
    async fn still(
        &self,
        _: &mut AsyncApp,
        what: &str,
        matches: impl Fn(&observe::Activity) -> bool,
    ) -> Result<(), String> {
        if self.readers().await?.iter().any(matches) {
            Ok(())
        } else {
            Err(format!("The read was not {what}."))
        }
    }

    /// No reader backend is left at all: the closed connection's backend has
    /// gone, so nothing could take a late cancel.
    async fn cleared(&self, cx: &mut AsyncApp, when: &str) -> Result<(), String> {
        let started = Instant::now();
        loop {
            if self.readers().await?.is_empty() {
                return Ok(());
            }
            if started.elapsed() > Duration::from_secs(3) {
                return Err(format!("A reader backend was still there {when}."));
            }
            cx.background_executor()
                .timer(Duration::from_millis(2))
                .await;
        }
    }

    /// No reader backend is running the slow read any more, well within the
    /// 10 s statement timeout that would otherwise end it.
    async fn gone(&self, cx: &mut AsyncApp, when: &str) -> Result<(), String> {
        let started = Instant::now();
        loop {
            if !self.readers().await?.iter().any(reads_sleepy) {
                return Ok(());
            }
            if started.elapsed() > Duration::from_secs(3) {
                return Err(format!(
                    "The slow read was still running on the server {:?} {when}.",
                    started.elapsed()
                ));
            }
            cx.background_executor()
                .timer(Duration::from_millis(2))
                .await;
        }
    }
}
