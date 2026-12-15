//! `--script catalog-bench`: a smoke measurement of the searchable catalog.
//!
//! Each operation arms a marker, records an input mark, sends the key (or
//! makes the change a key would) and waits for the frame in which the catalog
//! draws the result. `scripts/bench-catalog.py` pairs every input with the end
//! of the first presented frame after that draw, and also times from the start
//! of the drawing frame, so both latencies are reported. Gaps between inputs
//! come from a seeded generator and vary, so no run lands every key on the
//! same point of a frame.
//!
//! Nothing here connects anywhere: the catalogs are installed as a live list
//! would arrive, and no database is read. It is a smoke test, not the
//! switcher benchmark's full harness; see the PR for what it leaves out.

use std::time::{Duration, Instant};

use super::*;
use crate::catalog::{Catalog, CatalogView, synthetic};
use crate::metrics;

const SEED: u64 = 0x05EE_DCA7_A106;
/// Tables per project: a 1,000-table list (the discovery limit), a 311-table
/// one, and a second 1,000-table list.
const SIZES: [usize; 4] = [1_000, 1_000, 311, 1_000];
const SCHEMAS: usize = 12;
const QUERIES: [&str; 10] = [
    "table_0012",
    "users",
    "ord",
    "schema_03",
    "tenant",
    "x",
    "table_00",
    "e_07",
    "orders",
    "0999",
];
const ANSWER_TIMEOUT: Duration = Duration::from_millis(500);

pub fn run_bench(view: WeakEntity<RustBase>, window: AnyWindowHandle, cx: &mut App) {
    let fixture = Fixture {
        view,
        window,
        stray: Default::default(),
    };
    cx.spawn(async move |cx| {
        match fixture.bench(cx).await {
            Ok(()) => eprintln!("catalog bench: done"),
            Err(error) => {
                eprintln!("catalog bench failed: {error}");
                std::process::exit(1);
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// A small seeded generator: xorshift64*, enough to vary gaps and queries.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Rows the list built and rows it holds, taken after each answered input.
#[derive(Default)]
struct Built {
    most: usize,
    rows: usize,
}

impl Fixture {
    /// Arms the marker, marks the input, runs it, and waits for the frame.
    async fn timed(
        &self,
        what: &str,
        id: &str,
        built: &mut Built,
        rng: &mut Rng,
        cx: &mut AsyncApp,
        input: impl FnOnce(&Fixture, &mut AsyncApp) -> Result<(), String>,
    ) -> Result<(), String> {
        metrics::arm_drawn(&format!("catalog drawn: {what}"), format!("catalog|{id}|"));
        metrics::mark(&format!("catalog input: {what}"));
        // The input runs without yielding, so no frame can come between
        // arming and the change: the first draw after it shows the result.
        input(self, cx)?;
        let deadline = Instant::now() + ANSWER_TIMEOUT;
        while metrics::drawn_pending() && Instant::now() < deadline {
            cx.background_executor()
                .timer(Duration::from_millis(2))
                .await;
        }
        if metrics::drawn_pending() {
            metrics::disarm_drawn();
            return Err(format!("no frame answered {what}"));
        }
        let (most, rows) = self.with_pane(id, cx, |pane, _, _| {
            (pane.fixture_built().len(), pane.fixture_view().rows().len())
        })?;
        built.most = built.most.max(most);
        built.rows = built.rows.max(rows);
        // A varied gap before the next input, so inputs land at different
        // points of the display's frame.
        let gap = 25 + rng.below(70);
        cx.background_executor()
            .timer(Duration::from_millis(gap))
            .await;
        Ok(())
    }

    async fn bench(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let mut rng = Rng(SEED);
        self.frames(3, cx).await;
        self.resize(1280., 800., cx).await?;

        // --- Filter computation alone, off the UI --------------------------
        for tables in [311, 1_000, 10_000] {
            let mut view = CatalogView::new(std::sync::Arc::new(Catalog::new(
                synthetic(tables, SCHEMAS)
                    .iter()
                    .map(|(s, n)| (s.as_str(), n.as_str())),
            )));
            let mut micros = Vec::new();
            for round in 0..200 {
                let query = QUERIES[rng.below(QUERIES.len() as u64) as usize];
                // Each keystroke's prefix, then the clear.
                for end in (1..=query.len()).chain(std::iter::once(0)) {
                    let started = Instant::now();
                    view.set_query(&query[..end]);
                    micros.push(started.elapsed().as_secs_f64() * 1e6);
                }
                let _ = round;
            }
            micros.sort_by(f64::total_cmp);
            let at = |p: f64| micros[((micros.len() - 1) as f64 * p) as usize];
            eprintln!(
                "filter compute, {tables} tables: n={} p50={:.0}us p95={:.0}us p99={:.0}us max={:.0}us",
                micros.len(),
                at(0.5),
                at(0.95),
                at(0.99),
                micros[micros.len() - 1]
            );
        }

        // --- Four populated projects ---------------------------------------
        self.update(cx, |view, _, cx| view.open_switcher_fixture(cx))?;
        self.frames(2, cx).await;
        let ids: Vec<String> = self.read(cx, |view, _, cx| {
            view.workspace()
                .read(cx)
                .profiles()
                .iter()
                .map(|profile| profile.id.clone())
                .take(SIZES.len())
                .collect()
        })?;
        for (id, &tables) in ids.iter().zip(&SIZES) {
            let list = synthetic(tables, SCHEMAS);
            self.update(cx, |view, window, cx| {
                view.fixture_open_project(id, window, cx);
            })?;
            self.frames(2, cx).await;
            self.change_pane(id, cx, |pane, _, cx| {
                pane.fixture_install_catalog(&list, true, cx)
            })?;
            self.frames(2, cx).await;
        }
        let mut built = Built::default();

        // Switching between populated catalogs.
        metrics::mark("catalog phase: switch");
        for round in 0..40 {
            let id = ids[(round + 1) % ids.len()].clone();
            self.timed("switch", &id, &mut built, &mut rng, cx, |me, cx| {
                me.update(cx, |view, window, cx| {
                    view.fixture_open_project(&id, window, cx);
                })
            })
            .await?;
        }

        let id = ids[0].clone();
        self.update(cx, |view, window, cx| {
            view.fixture_open_project(&id, window, cx);
        })?;
        self.frames(3, cx).await;

        // Typing and clearing.
        metrics::mark("catalog phase: type");
        for _ in 0..10 {
            let query = QUERIES[rng.below(QUERIES.len() as u64) as usize];
            self.update(cx, |view, window, cx| view.focus_catalog_search(window, cx))?;
            self.frames(2, cx).await;
            for c in query.chars() {
                let key: &'static str = Box::leak(c.to_string().into_boxed_str());
                self.timed("type", &id, &mut built, &mut rng, cx, |me, cx| {
                    me.press(key, cx)
                })
                .await?;
            }
            self.timed("clear", &id, &mut built, &mut rng, cx, |me, cx| {
                me.press("escape", cx)
            })
            .await?;
        }

        // Moving through filtered results.
        metrics::mark("catalog phase: navigate");
        self.update(cx, |view, window, cx| view.focus_catalog_search(window, cx))?;
        self.frames(2, cx).await;
        self.type_text("table_00", cx).await?;
        self.frames(2, cx).await;
        for round in 0..60 {
            let key = if round < 40 { "down" } else { "up" };
            self.timed("navigate", &id, &mut built, &mut rng, cx, |me, cx| {
                me.press(key, cx)
            })
            .await?;
        }
        self.press("escape", cx)?;
        self.frames(3, cx).await;

        // Collapsing and expanding a schema from the keyboard.
        metrics::mark("catalog phase: schemas");
        self.change_pane(&id, cx, |pane, window, cx| {
            pane.fixture_focus_list(window, cx);
            pane.fixture_cursor_header(0, cx);
        })?;
        self.frames(2, cx).await;
        for _ in 0..20 {
            self.timed("collapse", &id, &mut built, &mut rng, cx, |me, cx| {
                me.press("left", cx)
            })
            .await?;
            self.timed("expand", &id, &mut built, &mut rng, cx, |me, cx| {
                me.press("right", cx)
            })
            .await?;
        }

        // Opening the catalog in the compact drawer.
        metrics::mark("catalog phase: drawer");
        self.resize(900., 600., cx).await?;
        self.update(cx, |view, window, cx| {
            view.close_drawer(window, cx);
            window.focus(&view.focus, cx);
        })?;
        self.frames(3, cx).await;
        for _ in 0..15 {
            self.timed("open", &id, &mut built, &mut rng, cx, |me, cx| {
                me.press("/", cx)
            })
            .await?;
            self.press("escape", cx)?;
            self.press("escape", cx)?;
            self.frames(2, cx).await;
        }
        self.resize(1280., 800., cx).await?;

        // Idle, with a populated catalog on screen and nothing happening.
        metrics::mark("catalog phase: idle begin");
        cx.background_executor()
            .timer(Duration::from_secs(10))
            .await;
        metrics::mark("catalog phase: idle end");
        eprintln!(
            "catalog bench: at most {} rows built of up to {} in the list",
            built.most, built.rows
        );
        Ok(())
    }
}
