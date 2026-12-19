//! The page cache, prefetching and deduplication (P2.1b.2) through the
//! relay: how navigation feels at each added round trip, with the cache
//! and prefetching on and off.
//!
//! Headless: the pane's own routing (`browser::flow::PageFlow`) runs here
//! as the pane runs it, one event at a time under a lock, and "presented"
//! means the page is ready to draw; a prefetch is planned one 60 Hz frame
//! later, as the pane plans it after the frame that presented the page.
//! Native presentation is measured separately (the postgres fixture's trace).
//! `off` reads every page directly, as main does; `on` is this branch.
//!
//! Settings: `RUSTBASE_CACHE_OUT` (directory, required),
//! `RUSTBASE_CACHE_RTTS` (default `0,20,50,100,200`), `RUSTBASE_CACHE_SEED`
//! (default 42; seeds the RTT order and every interval between actions),
//! `RUSTBASE_CACHE_WORKLOADS` (comma-separated names: only those, at every
//! RTT given; default: the full set, each at the RTTs it is defined for).
//! Run it through `scripts/bench-cache.sh`. Nothing here asserts on timing.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::relay::{Config, Relay, Snapshot, SplitMix64};
use crate::grid::GridSource as _;
use crate::postgres::browser::flow::{How, PageFlow, Route};
use crate::postgres::browser::paging::{Paging, Step};
use crate::postgres::connection::{
    Budget, Endpoint, Password, ReadError, ReadKind, Session, TablePage, observe, runtime,
};
use crate::postgres::keyset::{PageAsk, Target, ViewRequest};
use crate::postgres::page_cache;
use crate::postgres::page_read::{self, PageRequest};

/// One 60 Hz frame: the pane plans a prefetch on the frame after the one
/// that presented the page.
const FRAME: Duration = Duration::from_micros(16_667);

const PROVISION: &str = "
    DROP SCHEMA IF EXISTS p21b2_bench CASCADE;
    CREATE SCHEMA p21b2_bench;
    GRANT USAGE ON SCHEMA p21b2_bench TO rustbase_reader;
    CREATE TABLE p21b2_bench.items (
        id bigint PRIMARY KEY, sku text, qty integer, price numeric(10, 2), note text
    );
    INSERT INTO p21b2_bench.items
    SELECT i, 'SKU-' || lpad(i::text, 8, '0'), i % 17, (i % 10000) / 100.0, 'item note ' || i
    FROM generate_series(1, 50000) AS i;
    CREATE TABLE p21b2_bench.blocked (id integer PRIMARY KEY, name text);
    INSERT INTO p21b2_bench.blocked SELECT i, 'name ' || i FROM generate_series(1, 300) AS i;
    CREATE TABLE p21b2_bench.other (id integer PRIMARY KEY, name text);
    INSERT INTO p21b2_bench.other SELECT i, 'name ' || i FROM generate_series(1, 300) AS i;
    CREATE TABLE p21b2_bench.cold1 (id integer PRIMARY KEY, a text, b integer);
    CREATE TABLE p21b2_bench.cold2 (id integer PRIMARY KEY, a text, b integer);
    CREATE TABLE p21b2_bench.cold3 (id integer PRIMARY KEY, a text, b integer);
    INSERT INTO p21b2_bench.cold1 SELECT i, 'a' || i, i FROM generate_series(1, 1000) AS i;
    INSERT INTO p21b2_bench.cold2 SELECT i, 'a' || i, i FROM generate_series(1, 1000) AS i;
    INSERT INTO p21b2_bench.cold3 SELECT i, 'a' || i, i FROM generate_series(1, 1000) AS i;
    CREATE TABLE p21b2_bench.wide (
        id integer PRIMARY KEY, c1 text, c2 text, c3 text, c4 text, c5 text, c6 text,
        c7 text, c8 text, c9 text
    );
    INSERT INTO p21b2_bench.wide
    SELECT i, repeat('a', 600), repeat('b', 600), repeat('c', 600), repeat('d', 600),
           repeat('e', 600), repeat('f', 600), repeat('g', 600), repeat('h', 600),
           repeat('i', 600)
    FROM generate_series(1, 30000) AS i;
    GRANT SELECT ON ALL TABLES IN SCHEMA p21b2_bench TO rustbase_reader;
    ANALYZE p21b2_bench.items, p21b2_bench.wide;
";

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

/// Uniform in `low..=high` milliseconds, from the seeded stream.
fn between(rng: &mut SplitMix64, low: u64, high: u64) -> Duration {
    Duration::from_micros(low * 1000 + rng.next() % ((high - low) * 1000 + 1))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Every page read from the server, as main does.
    Off,
    /// This branch: cache, prefetch, deduplication.
    On,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
        }
    }
}

/// The pane's state, shared by its events.
struct Live {
    flow: PageFlow<()>,
    paging: Option<Paging>,
    page: Option<Arc<TablePage>>,
    busy: bool,
    table: usize,
}

/// One page shown.
struct Shown {
    took: Duration,
    source: &'static str,
}

/// A pane without a window, on one session through the relay.
struct Pane {
    mode: Mode,
    session: Arc<Session>,
    live: Arc<Mutex<Live>>,
}

impl Pane {
    fn new(mode: Mode, session: Arc<Session>) -> Self {
        let mut flow = PageFlow::new();
        flow.begin_session(&session);
        Self {
            mode,
            session,
            live: Arc::new(Mutex::new(Live {
                flow,
                paging: None,
                page: None,
                busy: false,
                table: 0,
            })),
        }
    }

    fn index(&self, name: &str) -> usize {
        self.session
            .tables
            .iter()
            .position(|table| table.schema() == "p21b2_bench" && table.name() == name)
            .unwrap_or_else(|| panic!("p21b2_bench.{name} is not listed"))
    }

    fn live(&self) -> std::sync::MutexGuard<'_, Live> {
        self.live.lock().unwrap()
    }

    /// Opens `name`, or steps the open table: shows the page as the pane
    /// would, and plans the next prefetch a frame later.
    async fn show(&self, how: How, name: Option<&str>) -> Result<Shown, ReadError> {
        let started = Instant::now();
        let (ask, table, index) = {
            let mut live = self.live();
            if let Some(name) = name {
                live.table = self.index(name);
                live.paging = None;
                live.page = None;
            }
            let ask = match how {
                How::Open => PageAsk::new(Target::Open, ViewRequest::default()),
                How::Step(step) => live
                    .paging
                    .as_ref()
                    .and_then(|paging| paging.ask(step))
                    .expect("the step is offered"),
                How::Retry | How::View => unreachable!(),
            };
            (ask, self.session.tables[live.table].clone(), live.table)
        };
        let reader = &self.session.reader;
        let (page, landed, source) = if self.mode == Mode::Off {
            let page = reader.read_page(&table, &ask, None).await.map(Arc::new)?;
            (page, None, "server")
        } else {
            let route = {
                let mut live = self.live();
                let origin = live.page.clone();
                let route = live.flow.route(
                    &self.session,
                    &table,
                    &ask,
                    how,
                    origin.as_ref(),
                    Instant::now(),
                );
                live.busy = !matches!(route, Route::Hit(_));
                route
            };
            match route {
                Route::Hit(cached) => (cached.page.clone(), cached.landed, "cache"),
                Route::Join { receiver, fallback } => {
                    let answer = page_read::answer(receiver).await;
                    match &*answer {
                        Ok(page) => (page.clone(), None, "joined"),
                        Err(_) => {
                            let result = reader.read_page(&table, &ask, None).await.map(Arc::new);
                            let mut live = self.live();
                            live.flow.read_after_join();
                            live.flow.read_landed(
                                Some(&self.session),
                                &result,
                                fallback,
                                Instant::now(),
                            );
                            (result?, None, "server")
                        }
                    }
                }
                Route::Read(sent) => {
                    let result = reader.read_page(&table, &ask, None).await.map(Arc::new);
                    self.live().flow.read_landed(
                        Some(&self.session),
                        &result,
                        sent,
                        Instant::now(),
                    );
                    (result?, None, "server")
                }
            }
        };
        let took = started.elapsed();
        {
            let mut live = self.live();
            let paging = Paging::after_read_as(live.paging.as_ref(), &page, landed);
            live.paging = Some(paging);
            live.page = Some(page);
            live.busy = false;
        }
        if self.mode == Mode::On {
            let (session, live) = (self.session.clone(), self.live.clone());
            tokio::spawn(async move {
                tokio::time::sleep(FRAME).await;
                prefetch(session, live, index);
            });
        }
        Ok(Shown { took, source })
    }

    /// Waits until no prefetch is in flight (the pane idle).
    async fn settle(&self) {
        while self.mode == Mode::On && self.live().flow.in_flight() > 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    fn reads(&self) -> u64 {
        self.session.reader.page_reads.load(Relaxed)
    }

    /// The user's reads' waits for the connection since `from` (an index).
    fn waits(&self, from: usize) -> (usize, Vec<Duration>) {
        let waits = self.session.reader.lock_waits.lock().unwrap();
        (
            waits.len(),
            waits[from.min(waits.len())..]
                .iter()
                .filter(|(budget, _)| *budget == Budget::Foreground)
                .map(|(_, wait)| *wait)
                .collect(),
        )
    }
}

/// Plans and sends a prefetch as the pane does on the frame after a page
/// was presented, and lands it as the pane does.
fn prefetch(session: Arc<Session>, live: Arc<Mutex<Live>>, index: usize) {
    let launched = {
        let mut guard = live.lock().unwrap();
        let state = &mut *guard;
        if state.table != index {
            return;
        }
        let table = session.tables[index].clone();
        let Some(paging) = state.paging.as_ref() else {
            return;
        };
        let Some(planned) = state.flow.plan_prefetch(
            &session,
            &table,
            paging,
            state.page.as_ref(),
            state.busy,
            Instant::now(),
        ) else {
            return;
        };
        let request = PageRequest::new(&session, index, planned.ask.clone()).unwrap();
        let receiver = request.speculate(runtime().unwrap());
        let id = state.flow.launched(planned, receiver.clone(), |_, _| ());
        (id, receiver)
    };
    tokio::spawn(async move {
        let (id, receiver) = launched;
        let answer = page_read::answer(receiver).await;
        let wanted = live
            .lock()
            .unwrap()
            .flow
            .prefetched(Some(&session), id, &answer, Instant::now())
            .1;
        if wanted {
            prefetch(session, live, index);
        }
    });
}

/// What one workload did, in one mode at one RTT.
#[derive(Default)]
struct Run {
    latencies: Vec<f64>,
    sources: Vec<&'static str>,
    reads: u64,
    bytes: (u64, u64),
    waits: Vec<f64>,
    extra: serde_json::Map<String, Value>,
}

impl Run {
    fn record(&mut self, shown: Shown) {
        self.latencies.push(ms(shown.took));
        self.sources.push(shown.source);
    }

    fn json(&self, workload: &str, mode: Mode, rtt: u64, pane: &Pane) -> Value {
        let mut sorted = self.latencies.clone();
        sorted.sort_by(f64::total_cmp);
        let pick = |q: f64| -> Option<f64> {
            (!sorted.is_empty()).then(|| sorted[((sorted.len() - 1) as f64 * q).round() as usize])
        };
        let count = |source: &str| self.sources.iter().filter(|s| **s == source).count();
        let (navigation, cache) = {
            let live = pane.live();
            (live.flow.navigation(), live.flow.cache_stats())
        };
        let mut waits = self.waits.clone();
        waits.sort_by(f64::total_cmp);
        let mut record = json!({
            "workload": workload, "mode": mode.name(), "rtt_ms": rtt,
            "n": self.latencies.len(),
            "p50_ms": pick(0.5), "p95_ms": pick(0.95), "max_ms": sorted.last(),
            "cache": count("cache"), "joined": count("joined"), "server": count("server"),
            "db_reads": self.reads,
            "bytes_up": self.bytes.0, "bytes_down": self.bytes.1,
            "foreground_waits": waits.len(),
            "wait_total_ms": waits.iter().sum::<f64>(),
            "wait_max_ms": waits.last(),
            "prefetches": navigation.prefetches,
            "prefetch_used": cache.prefetched_used,
            "prefetch_unused": cache.prefetched_unused,
            "prefetch_discarded": navigation.prefetch_discarded,
            "prefetch_failed": navigation.prefetch_failures,
            "cache_bytes": cache.bytes, "cache_peak_bytes": cache.peak_bytes,
            "cache_entries": cache.entries, "evicted": cache.evicted,
        });
        if let Value::Object(record) = &mut record {
            record.extend(self.extra.clone());
        }
        record
    }
}

/// Runs `actions` on a pane and records what the relay and the session saw.
struct Bench {
    relay: Relay,
    rng: SplitMix64,
    records: Vec<Value>,
    rtt: u64,
    /// One session per mode at this RTT, shared by its workloads (each has
    /// its own pane and cache partition). Cold opens run first.
    sessions: [Option<Arc<Session>>; 2],
    /// The tables' owner, directly (not through the relay): takes locks.
    owner: Arc<tokio_postgres::Client>,
    /// `RUSTBASE_CACHE_WORKLOADS`, if set.
    only: Option<Vec<String>>,
}

impl Bench {
    fn snapshot(&self) -> Snapshot {
        self.relay.snapshot()
    }

    async fn session(&mut self, fixture: &Fixture, mode: Mode) -> Arc<Session> {
        let slot = &mut self.sessions[mode as usize];
        if slot.is_none() {
            let session = Session::connect(&fixture.endpoint(self.relay.port()), &fixture.password)
                .await
                .unwrap()
                .0;
            *slot = Some(Arc::new(session));
        }
        slot.clone().unwrap()
    }

    /// Whether `workload` runs: listed, or `default` when nothing is.
    fn selected(&self, workload: &str, default: bool) -> bool {
        self.only
            .as_ref()
            .map_or(default, |only| only.iter().any(|name| name == workload))
    }

    /// Runs `workload` in both modes, in a seeded order.
    async fn both(&mut self, fixture: &Fixture, workload: &'static str, steps: Workload) {
        let modes = if self.rng.next().is_multiple_of(2) {
            [Mode::Off, Mode::On]
        } else {
            [Mode::On, Mode::Off]
        };
        self.modes(fixture, workload, steps, &modes).await;
    }

    /// Runs `workload` in `modes`, in that order.
    async fn modes(
        &mut self,
        fixture: &Fixture,
        workload: &'static str,
        steps: Workload,
        modes: &[Mode],
    ) {
        for &mode in modes {
            let session = self.session(fixture, mode).await;
            let pane = Pane::new(mode, session);
            let mut run = Run::default();
            let before = (self.snapshot(), pane.reads(), pane.waits(0).0);
            steps(self, &pane, &mut run).await;
            pane.settle().await;
            let after = self.snapshot().since(&before.0);
            run.reads = pane.reads() - before.1;
            run.bytes = (after.bytes_up, after.bytes_down);
            run.waits = pane.waits(before.2).1.into_iter().map(ms).collect();
            let record = run.json(workload, mode, self.rtt, &pane);
            eprintln!("{record}");
            self.records.push(record);
        }
    }
}

type Workload = for<'a> fn(
    &'a mut Bench,
    &'a Pane,
    &'a mut Run,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + 'a>>;

fn cold_open<'a>(
    _: &'a mut Bench,
    pane: &'a Pane,
    run: &'a mut Run,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + 'a>> {
    Box::pin(async move {
        for name in ["cold1", "cold2", "cold3"] {
            run.record(pane.show(How::Open, Some(name)).await.unwrap());
            pane.settle().await;
        }
    })
}

/// `steps` Next steps from the open page, `low..=high` ms apart (seeded),
/// each after the previous page was shown.
async fn sequential(bench: &mut Bench, pane: &Pane, run: &mut Run, steps: usize, gap: (u64, u64)) {
    pane.show(How::Open, Some("items")).await.unwrap();
    for _ in 0..steps {
        tokio::time::sleep(between(&mut bench.rng, gap.0, gap.1)).await;
        run.record(pane.show(How::Step(Step::Next), None).await.unwrap());
    }
}

fn sequential_500<'a>(
    bench: &'a mut Bench,
    pane: &'a Pane,
    run: &'a mut Run,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + 'a>> {
    Box::pin(sequential(bench, pane, run, 8, (400, 600)))
}

fn sequential_100<'a>(
    bench: &'a mut Bench,
    pane: &'a Pane,
    run: &'a mut Run,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + 'a>> {
    Box::pin(sequential(bench, pane, run, 12, (80, 120)))
}

/// Right after each page is shown (a frame and a little more), the next:
/// every step finds its prefetch in flight.
fn matching_in_flight<'a>(
    bench: &'a mut Bench,
    pane: &'a Pane,
    run: &'a mut Run,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + 'a>> {
    Box::pin(sequential(bench, pane, run, 8, (18, 22)))
}

/// Forward and back, 30–70 ms apart: 60 % Next, 40 % Previous (seeded),
/// never past the start.
fn rapid<'a>(
    bench: &'a mut Bench,
    pane: &'a Pane,
    run: &'a mut Run,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + 'a>> {
    Box::pin(async move {
        pane.show(How::Open, Some("items")).await.unwrap();
        let mut path = String::new();
        for _ in 0..24 {
            tokio::time::sleep(between(&mut bench.rng, 30, 70)).await;
            let back = bench.rng.next() % 10 < 4
                && pane.live().paging.as_ref().unwrap().can(Step::Previous);
            let step = if back { Step::Previous } else { Step::Next };
            path.push(if back { 'P' } else { 'N' });
            run.record(pane.show(How::Step(step), None).await.unwrap());
        }
        run.extra.insert("path".into(), json!(path));
    })
}

/// A user's read of another table, sent just after a prefetch starts,
/// against the same read with nothing in flight.
fn unrelated_during_prefetch<'a>(
    bench: &'a mut Bench,
    pane: &'a Pane,
    run: &'a mut Run,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + 'a>> {
    Box::pin(async move {
        let other = pane.index("other");
        let table = pane.session.tables[other].clone();
        let open = PageAsk::new(Target::Open, ViewRequest::default());
        // Warm its metadata, so each read is one flight.
        pane.session
            .reader
            .read_page(&table, &open, None)
            .await
            .unwrap();
        pane.show(How::Open, Some("items")).await.unwrap();
        let mut alone = Vec::new();
        for _ in 0..5 {
            pane.settle().await;
            tokio::time::sleep(between(&mut bench.rng, 20, 40)).await;
            let started = Instant::now();
            pane.session
                .reader
                .read_page(&table, &open, None)
                .await
                .unwrap();
            alone.push(ms(started.elapsed()));
            pane.show(How::Step(Step::Next), None).await.unwrap();
            // The prefetch starts a frame after the page; send just after.
            tokio::time::sleep(FRAME + between(&mut bench.rng, 1, 3)).await;
            let started = Instant::now();
            pane.session
                .reader
                .read_page(&table, &open, None)
                .await
                .unwrap();
            run.latencies.push(ms(started.elapsed()));
            run.sources.push("server");
        }
        alone.sort_by(f64::total_cmp);
        run.extra.insert("alone_ms".into(), json!(alone));
    })
}

fn repeated_refresh<'a>(
    bench: &'a mut Bench,
    pane: &'a Pane,
    run: &'a mut Run,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + 'a>> {
    Box::pin(async move {
        pane.show(How::Open, Some("items")).await.unwrap();
        pane.settle().await;
        pane.show(How::Step(Step::Next), None).await.unwrap();
        for _ in 0..5 {
            tokio::time::sleep(between(&mut bench.rng, 100, 300)).await;
            run.record(pane.show(How::Step(Step::Refresh), None).await.unwrap());
        }
    })
}

/// After a short burst of navigation, two idle seconds: the reads in that
/// time (at most the one prefetch of the page on screen).
fn idle<'a>(
    bench: &'a mut Bench,
    pane: &'a Pane,
    run: &'a mut Run,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + 'a>> {
    Box::pin(async move {
        pane.show(How::Open, Some("items")).await.unwrap();
        for _ in 0..3 {
            tokio::time::sleep(between(&mut bench.rng, 40, 60)).await;
            run.record(pane.show(How::Step(Step::Next), None).await.unwrap());
        }
        let before = pane.reads();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let first = pane.reads() - before;
        let before = pane.reads();
        tokio::time::sleep(Duration::from_secs(1)).await;
        run.extra.insert("idle_reads_first_2s".into(), json!(first));
        run.extra
            .insert("idle_reads_next_1s".into(), json!(pane.reads() - before));
    })
}

/// A long session over wide pages (about 0.5 MiB each): 160 pages forward,
/// then 40 seeded steps either way, 0–4 ms apart. Memory stays within the
/// project budget; old pages are evicted.
fn long_session<'a>(
    bench: &'a mut Bench,
    pane: &'a Pane,
    run: &'a mut Run,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + 'a>> {
    Box::pin(async move {
        pane.show(How::Open, Some("wide")).await.unwrap();
        let mut peak_total = 0;
        for index in 0..200 {
            tokio::time::sleep(between(&mut bench.rng, 0, 4)).await;
            let back = index >= 160
                && bench.rng.next().is_multiple_of(2)
                && pane.live().paging.as_ref().unwrap().can(Step::Previous);
            let step = if back { Step::Previous } else { Step::Next };
            run.record(pane.show(How::Step(step), None).await.unwrap());
            peak_total = peak_total.max(page_cache::shared().total_bytes());
            let page = pane.live().page.clone().unwrap();
            run.extra
                .insert("page_bytes".into(), json!(page.heap_bytes()));
            run.extra.insert(
                "page_cells".into(),
                json!(page.row_count() * page.column_count()),
            );
        }
        run.extra.insert("app_peak_bytes".into(), json!(peak_total));
    })
}

/// A prefetch blocked on a lock holds the connection until the server's
/// speculative statement timeout ends it (P2.1b.2 review). Ten trials,
/// alternately: a read of the user's of another table sent behind it (how
/// long it took in all, and that it succeeded), and the same read stopped
/// while it waits (how long until the stop was acknowledged). After each,
/// the session reads again, on the same connection. The pane's mode does
/// not matter: run it once.
fn blocked_prefetch<'a>(
    bench: &'a mut Bench,
    pane: &'a Pane,
    run: &'a mut Run,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + 'a>> {
    Box::pin(async move {
        let reader = pane.session.reader.clone();
        let blocked = pane.session.tables[pane.index("blocked")].clone();
        let other = pane.session.tables[pane.index("other")].clone();
        let open = PageAsk::new(Target::Open, ViewRequest::default());
        // Warm both tables' metadata: each read is then one flight.
        reader.read_page(&other, &open, None).await.unwrap();
        reader.read_page(&blocked, &open, None).await.unwrap();
        let connection = reader.id();
        let (mut stops, mut prefetches) = (Vec::new(), Vec::new());
        let (mut timeouts, mut failures, mut unexpected) = (0, 0, Vec::new());
        for trial in 0..10 {
            bench
                .owner
                .batch_execute("BEGIN; LOCK TABLE p21b2_bench.blocked IN ACCESS EXCLUSIVE MODE")
                .await
                .unwrap();
            let started = Instant::now();
            let prefetch = {
                let (reader, blocked, open) = (reader.clone(), blocked.clone(), open.clone());
                tokio::spawn(async move { reader.read_page_speculatively(&blocked, &open).await })
            };
            // The user acts once the prefetch is blocked on the server: its
            // statements take half a round trip to arrive (seeded margin).
            tokio::time::sleep(
                Duration::from_millis(bench.rtt / 2) + between(&mut bench.rng, 20, 40),
            )
            .await;
            if trial % 2 == 1 {
                let (stop, request) = tokio::sync::oneshot::channel();
                let requested = reader.lock_requests.load(Relaxed);
                let user = {
                    let (reader, other, open) = (reader.clone(), other.clone(), open.clone());
                    tokio::spawn(
                        async move { reader.read_page(&other, &open, Some(request)).await },
                    )
                };
                while reader.lock_requests.load(Relaxed) == requested {
                    tokio::time::sleep(Duration::from_micros(200)).await;
                }
                let asked = Instant::now();
                let _ = stop.send(());
                let stopped = user.await.unwrap();
                stops.push(ms(asked.elapsed()));
                if !stopped.is_err_and(|error| error.kind == ReadKind::Stopped) {
                    failures += 1;
                }
            } else {
                let asked = Instant::now();
                let result = reader.read_page(&other, &open, None).await;
                run.latencies.push(ms(asked.elapsed()));
                run.sources.push("server");
                if result.is_err() {
                    failures += 1;
                }
            }
            match prefetch.await.unwrap() {
                Err(error) if error.kind == ReadKind::ServerCancelled => timeouts += 1,
                Err(error) => unexpected.push(error.message),
                Ok(_) => unexpected.push("the prefetch read its page".into()),
            }
            prefetches.push(ms(started.elapsed()));
            bench.owner.batch_execute("ROLLBACK").await.unwrap();
            // The speculative timeout cost nothing: the same connection reads.
            let again = reader.read_page(&other, &open, None).await;
            if again.is_err() || reader.id() != connection {
                failures += 1;
            }
        }
        run.extra.insert("stop_ack_ms".into(), json!(stops));
        run.extra
            .insert("prefetch_end_ms".into(), json!(prefetches));
        run.extra
            .insert("speculative_timeouts".into(), json!(timeouts));
        run.extra
            .insert("foreground_failures".into(), json!(failures));
        run.extra
            .insert("unexpected_prefetch_outcomes".into(), json!(unexpected));
    })
}

struct Fixture {
    port: u16,
    ca: PathBuf,
    password: Password,
}

impl Fixture {
    fn from_env() -> Self {
        Self {
            port: std::env::var("RUSTBASE_TEST_PG_PORT")
                .expect("run through scripts/check-postgres.sh")
                .parse()
                .unwrap(),
            ca: std::env::var_os("RUSTBASE_TEST_PG_CA").unwrap().into(),
            password: Password::new(
                std::env::var("RUSTBASE_TEST_PG_PASSWORD")
                    .unwrap()
                    .into_bytes(),
            ),
        }
    }

    fn endpoint(&self, port: u16) -> Endpoint {
        Endpoint {
            host: "localhost".into(),
            port,
            database: "rustbase_schema".into(),
            user: "rustbase_reader".into(),
            ca_file: Some(self.ca.clone()),
        }
    }
}

#[test]
#[ignore = "benchmark; run scripts/bench-cache.sh"]
fn page_cache_navigation() {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(|| runtime().unwrap().block_on(Box::pin(run_all())))
        .unwrap()
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

async fn run_all() {
    let var = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    let out: PathBuf = var("RUSTBASE_CACHE_OUT")
        .expect("set RUSTBASE_CACHE_OUT; run scripts/bench-cache.sh")
        .into();
    let mut rtts: Vec<u64> = var("RUSTBASE_CACHE_RTTS")
        .unwrap_or_else(|| "0,20,50,100,200".into())
        .split(',')
        .map(|rtt| rtt.trim().parse().unwrap())
        .collect();
    let seed: u64 = var("RUSTBASE_CACHE_SEED").map_or(42, |seed| seed.parse().unwrap());
    let only: Option<Vec<String>> = var("RUSTBASE_CACHE_WORKLOADS").map(|names| {
        names
            .split(',')
            .map(|name| name.trim().to_owned())
            .collect()
    });
    let fixture = Fixture::from_env();
    let owner = observe::connect_as(
        "rustbase_owner",
        fixture.port,
        &fixture.ca,
        &fixture.password,
        "rustbase_schema",
    )
    .await
    .unwrap();
    let provisioning = Instant::now();
    owner.batch_execute(PROVISION).await.unwrap();
    let owner = Arc::new(owner);
    let provisioning = provisioning.elapsed();
    let mut order = SplitMix64(seed);
    for index in (1..rtts.len()).rev() {
        rtts.swap(index, (order.next() % (index as u64 + 1)) as usize);
    }
    let started = Instant::now();
    let mut records = Vec::new();
    let upstream = std::net::SocketAddr::from(([127, 0, 0, 1], fixture.port));
    for &rtt in &rtts {
        let relay = Relay::start(upstream, Config::rtt(Duration::from_millis(rtt)))
            .await
            .unwrap();
        let mut bench = Bench {
            relay,
            rng: SplitMix64(seed ^ rtt),
            records: Vec::new(),
            rtt,
            sessions: [None, None],
            owner: owner.clone(),
            only: only.clone(),
        };
        let every: [(&'static str, Workload, bool); 6] = [
            ("cold_open", cold_open, true),
            ("sequential_500", sequential_500, true),
            ("sequential_100", sequential_100, true),
            ("rapid", rapid, true),
            ("matching_in_flight", matching_in_flight, true),
            ("repeated_refresh", repeated_refresh, true),
        ];
        let some: [(&'static str, Workload, bool); 3] = [
            ("idle", idle, rtt == 50 || rtt == 200),
            (
                "unrelated_during_prefetch",
                unrelated_during_prefetch,
                rtt == 50 || rtt == 200,
            ),
            ("long_session", long_session, rtt == 0),
        ];
        for (name, workload, default) in every.into_iter().chain(some) {
            if bench.selected(name, default) {
                bench.both(&fixture, name, workload).await;
            }
        }
        if bench.selected("blocked_prefetch", rtt == 50 || rtt == 200) {
            bench
                .modes(&fixture, "blocked_prefetch", blocked_prefetch, &[Mode::On])
                .await;
        }
        records.extend(bench.records);
    }
    let took = started.elapsed();
    std::fs::create_dir_all(&out).unwrap();
    let mut raw = String::new();
    for record in &records {
        writeln!(raw, "{record}").unwrap();
    }
    std::fs::write(out.join("raw.jsonl"), raw).unwrap();
    std::fs::write(
        out.join("timing.txt"),
        format!(
            "provisioning: {:.1} s\nbenchmark: {:.1} s\nseed: {seed}\nrtt order: {rtts:?}\n",
            provisioning.as_secs_f64(),
            took.as_secs_f64()
        ),
    )
    .unwrap();
}
