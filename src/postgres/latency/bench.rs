//! The latency baseline: RustBase's existing PostgreSQL operations measured
//! through the relay at several added round trips.
//!
//! Headless: no window, so it does not hold the foreground. Run it through
//! `scripts/bench-latency.py`, which builds a release test binary with the
//! `trace` feature, starts the realistic workload fixture with
//! `scripts/check-postgres.sh` and summarises the output. Settings come from
//! the environment:
//!
//! - `RUSTBASE_LATENCY_OUT`: JSON lines file to write (required).
//! - `RUSTBASE_LATENCY_RTTS`: added round trips in ms, default `0,20,50,100,200`.
//! - `RUSTBASE_LATENCY_SAMPLES`: rounds, default 3. Each round visits every RTT
//!   once, in a seeded random order.
//! - `RUSTBASE_LATENCY_WORKLOADS`: any of `calibrate,connect,pages`.
//! - `RUSTBASE_LATENCY_SEED`: seeds the RTT order and the pauses between
//!   operations (input scheduling), default 42.
//! - `RUSTBASE_LATENCY_JITTER_MS`: optional network jitter, default 0. It has
//!   its own seed stream, separate from input scheduling.
//! - `RUSTBASE_LATENCY_LIMIT_S`: time limit; blocks that would pass it are
//!   skipped and reported, default 280.
//!
//! Nothing here asserts on timing. The only failures are broken setup.

use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::relay::{Config, Relay, Snapshot, SplitMix64};
use crate::grid::GridSource;
use crate::postgres::connection::{Endpoint, Password, Session, TableRef, observe, runtime};
use crate::postgres::keyset::{PageAsk, Seek, Target, ViewRequest};
use crate::postgres::value::{FullValue, ValueLimit, ValueOutcome};

/// The representative tables, from `scripts/fixtures/workloads.sql`.
const PAGED: &str = "app.orders";
const OTHER: &str = "app.users";
/// Paged by keyset (P2.1b.1), as the app opens it: composite key, 200k rows.
/// No other operation reads it first, so its open is a cold visit.
const KEYSET: &str = "app.order_items";

struct Plan {
    out: PathBuf,
    rtts: Vec<u64>,
    samples: usize,
    calibrate: bool,
    connect: bool,
    pages: bool,
    seed: u64,
    jitter: Duration,
    limit: Duration,
}

impl Plan {
    fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let workloads =
            var("RUSTBASE_LATENCY_WORKLOADS").unwrap_or_else(|| "calibrate,connect,pages".into());
        let has = |name: &str| workloads.split(',').any(|workload| workload.trim() == name);
        Self {
            out: var("RUSTBASE_LATENCY_OUT")
                .expect("set RUSTBASE_LATENCY_OUT; run scripts/bench-latency.py")
                .into(),
            rtts: var("RUSTBASE_LATENCY_RTTS")
                .unwrap_or_else(|| "0,20,50,100,200".into())
                .split(',')
                .map(|rtt| rtt.trim().parse().expect("RTTs are whole milliseconds"))
                .collect(),
            samples: var("RUSTBASE_LATENCY_SAMPLES").map_or(3, |n| n.parse().unwrap()),
            calibrate: has("calibrate"),
            connect: has("connect"),
            pages: has("pages"),
            seed: var("RUSTBASE_LATENCY_SEED").map_or(42, |n| n.parse().unwrap()),
            jitter: Duration::from_millis(
                var("RUSTBASE_LATENCY_JITTER_MS").map_or(0, |n| n.parse().unwrap()),
            ),
            limit: Duration::from_secs(
                var("RUSTBASE_LATENCY_LIMIT_S").map_or(280, |n| n.parse().unwrap()),
            ),
        }
    }

    /// Round trips one block makes (theoretical, for the time limit only).
    fn block_round_trips(&self) -> u64 {
        let mut trips = 0;
        if self.calibrate {
            trips += 7 + 1 + 5 + 1 + 1;
        }
        if self.connect || self.pages {
            trips += 14;
        }
        if self.pages {
            // Cold first and switch, warm next, previous, refresh, reopen,
            // then two full values (P2.1d), then keyset: a cold open, next,
            // previous, refresh, last and first (P2.1b.1).
            trips += 2 + 1 + 1 + 1 + 2 + 1 + 2;
            trips += 2 + 1 + 1 + 1 + 1 + 1;
        }
        trips
    }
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

    fn upstream(&self) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], self.port))
    }

    /// The app's own endpoint, pointed at `port` (the relay or the server).
    fn endpoint(&self, host: &str, port: u16) -> Endpoint {
        Endpoint {
            host: host.into(),
            port,
            database: "postgres".into(),
            user: "rustbase_reader".into(),
            ca_file: Some(self.ca.clone()),
        }
    }
}

struct Output(BufWriter<File>);

impl Output {
    fn record(&mut self, value: Value) {
        serde_json::to_writer(&mut self.0, &value).unwrap();
        self.0.write_all(b"\n").unwrap();
        self.0.flush().unwrap();
    }
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

/// One timed operation and what the relay saw during it.
fn sample(
    round: usize,
    path: &str,
    rtt: Option<u64>,
    op: &str,
    took: Duration,
    relay: Option<(Snapshot, Snapshot)>,
    extra: Value,
) -> Value {
    let mut record = json!({
        "type": "sample", "round": round, "path": path, "rtt_ms": rtt, "op": op,
        "ms": ms(took),
    });
    if let Some((before, after)) = relay {
        let seen = after.since(&before);
        record["exchanges"] = json!(seen.exchanges);
        record["turnaround_ms"] = json!(ms(seen.turnaround));
        record["bytes_up"] = json!(seen.bytes_up);
        record["bytes_down"] = json!(seen.bytes_down);
    }
    if let (Value::Object(record), Value::Object(extra)) = (&mut record, extra) {
        record.extend(extra);
    }
    record
}

/// Runs one block: every selected workload at one RTT, or directly.
struct Block<'a> {
    fixture: &'a Fixture,
    out: &'a mut Output,
    round: usize,
    rtt: Option<u64>,
    relay: Option<Relay>,
    pauses: &'a mut SplitMix64,
}

impl Block<'_> {
    fn path(&self) -> &'static str {
        if self.relay.is_some() {
            "relay"
        } else {
            "direct"
        }
    }

    fn port(&self) -> u16 {
        self.relay
            .as_ref()
            .map_or(self.fixture.port, |relay| relay.port())
    }

    fn snapshot(&self) -> Option<Snapshot> {
        self.relay.as_ref().map(Relay::snapshot)
    }

    /// A seeded 2–12 ms pause between operations, so operations do not
    /// start in lockstep with anything periodic. Input scheduling only.
    async fn pause(&mut self) {
        let micros = 2_000 + self.pauses.next() % 10_001;
        tokio::time::sleep(Duration::from_micros(micros)).await;
    }

    /// Times `operation` and records it with the relay's view of it.
    async fn time<T, E: std::fmt::Debug>(
        &mut self,
        op: &str,
        operation: impl Future<Output = Result<T, E>>,
        extra: impl FnOnce(&T, Instant, Duration) -> Value,
    ) -> Option<T> {
        self.pause().await;
        let before = self.snapshot();
        let started = Instant::now();
        let result = operation.await;
        let took = started.elapsed();
        let relay = before.zip(self.snapshot());
        let (value, extra) = match result {
            Ok(value) => {
                let extra = extra(&value, started, took);
                (Some(value), extra)
            }
            Err(error) => (None, json!({ "error": format!("{error:?}") })),
        };
        let record = sample(self.round, self.path(), self.rtt, op, took, relay, extra);
        self.out.record(record);
        value
    }

    /// A raw tokio-postgres client over the same verified TLS, to calibrate
    /// the relay with protocol exchanges whose round trips are known.
    async fn calibrate(&mut self) {
        let (port, ca, password) = (
            self.port(),
            self.fixture.ca.clone(),
            self.fixture.password.clone(),
        );
        let Some(client) = self
            .time(
                "calibrate.connect",
                observe::connect(port, &ca, &password, "postgres"),
                |_, _, _| json!({}),
            )
            .await
        else {
            return;
        };
        // The simple query protocol: one message, one answer, one round trip.
        self.time(
            "calibrate.query",
            client.simple_query("SELECT 1"),
            |_, _, _| json!({}),
        )
        .await;
        self.time(
            "calibrate.sequential5",
            async {
                for _ in 0..5 {
                    client.simple_query("SELECT 1").await?;
                }
                Ok::<_, tokio_postgres::Error>(())
            },
            |_, _, _| json!({}),
        )
        .await;
        // Polled together, tokio-postgres sends all five before reading.
        self.time(
            "calibrate.pipelined5",
            async {
                let (a, b, c, d, e) = tokio::join!(
                    client.simple_query("SELECT 1"),
                    client.simple_query("SELECT 2"),
                    client.simple_query("SELECT 3"),
                    client.simple_query("SELECT 4"),
                    client.simple_query("SELECT 5"),
                );
                a.and(b).and(c).and(d).and(e)
            },
            |_, _, _| json!({}),
        )
        .await;
        // 4 MiB in one answer: many TCP reads and TLS records, one round trip.
        self.time(
            "calibrate.large",
            client.simple_query("SELECT repeat('x', 4194304)"),
            |_, _, _| json!({ "response_bytes": 4_194_304 }),
        )
        .await;
        drop(client);
        self.settle().await;
    }

    /// RustBase's connect, then its page reads on that fresh session.
    async fn app(&mut self, connect: bool, pages: bool) {
        let endpoint = self.fixture.endpoint("localhost", self.port());
        let password = self.fixture.password.clone();
        let session = self
            .time(
                "connect",
                async {
                    Session::connect(&endpoint, &password)
                        .await
                        .map(|(session, _)| session)
                },
                |session, started, _| {
                    json!({
                        "handshake_ms": ms(session.connected_at - started),
                        "catalog_ms": ms(session.catalog_ready_at - session.connected_at),
                        "tables": session.tables.len(),
                    })
                },
            )
            .await;
        let Some(session) = session else { return };
        // `pages` alone still connects first; the connect is recorded either way.
        let _ = connect;
        if pages {
            let table = |name: &str| -> Option<TableRef> {
                session
                    .tables
                    .iter()
                    .find(|table| format!("{}.{}", table.schema(), table.name()) == name)
                    .cloned()
            };
            let (Some(paged), Some(other), Some(keyed)) =
                (table(PAGED), table(OTHER), table(KEYSET))
            else {
                self.out.record(json!({
                    "type": "check", "name": "workload tables present", "ok": false,
                    "detail": "run with RUSTBASE_FIXTURE_WORKLOADS=realistic",
                }));
                return;
            };
            let reader = session.reader.clone();
            let mut pages = Vec::new();
            for (op, table, offset) in [
                ("page.first", &paged, 0),
                ("page.next", &paged, 100),
                ("page.previous", &paged, 0),
                ("page.refresh", &paged, 0),
                ("page.switch", &other, 0),
                ("page.reopen", &paged, 0),
            ] {
                let before = reader.cache_stats();
                let page = self
                    .time(op, reader.load_page(table, offset), |page, _, took| {
                        let after = reader.cache_stats();
                        json!({
                            "decode_ms": ms(page.decode_time),
                            "db_ms": ms(took.saturating_sub(page.decode_time)),
                            "rows": page.row_count(),
                            "columns": page.column_count(),
                            "flights": page.flights,
                            "key_bytes": page.key_bytes(),
                            "cache": {
                                "hits": after.hits - before.hits,
                                "misses": after.misses - before.misses,
                                "invalidations": after.invalidations - before.invalidations,
                                "evictions": after.evictions - before.evictions,
                                "entries": after.entries,
                                "bytes": after.bytes,
                            },
                        })
                    })
                    .await;
                pages.extend(page);
            }
            // Full values by key (P2.1d): `shipping` (jsonb) of the reopened
            // orders page's first row (int8 key), then `raw_user_meta`
            // (jsonb) of the users page's first row (uuid key).
            let values = [
                ("value.orders", pages.last(), 6),
                ("value.users", pages.get(4), 6),
            ];
            for (op, page, col) in values {
                let Some(request) =
                    page.and_then(|page| page.value_request(0, col, ValueLimit::Inline).ok())
                else {
                    continue;
                };
                self.time(op, reader.load_value(&request, None), |outcome, _, _| {
                    let bytes = match outcome {
                        ValueOutcome::Loaded {
                            value: FullValue::Text(text),
                            ..
                        } => text.as_str().len(),
                        _ => 0,
                    };
                    json!({ "value_bytes": bytes, "flights": 1 })
                })
                .await;
            }
            // Keyset pages (P2.1b.1), as the pane asks for them: open, Next,
            // Previous, Refresh (from the first row on screen), Last, First.
            let view = ViewRequest::default();
            let ask = |target| PageAsk::new(target, view.clone());
            let mut on_screen = None;
            for op in [
                "keyset.open",
                "keyset.next",
                "keyset.previous",
                "keyset.refresh",
                "keyset.last",
                "keyset.first",
            ] {
                let cursor = |first: bool| {
                    let page: &crate::postgres::connection::TablePage = on_screen.as_ref()?;
                    let keyset = page.keyset.as_ref()?;
                    let side = if first { &keyset.first } else { &keyset.last };
                    side.clone()?.ok()
                };
                let target = match op {
                    "keyset.open" => Some(Target::Open),
                    "keyset.next" => cursor(false).map(|c| Target::Keyset(Seek::After(c))),
                    "keyset.previous" => cursor(true).map(|c| Target::Keyset(Seek::Before(c))),
                    "keyset.refresh" => cursor(true).map(|c| Target::Keyset(Seek::AtOrAfter(c))),
                    "keyset.last" => Some(Target::Keyset(Seek::Last)),
                    _ => Some(Target::Keyset(Seek::First)),
                };
                let Some(target) = target else {
                    self.out.record(json!({
                        "type": "check", "name": "keyset cursor available", "ok": false,
                        "detail": op,
                    }));
                    break;
                };
                let request = ask(target);
                let page = self
                    .time(op, reader.load_view(&keyed, &request), |page, _, took| {
                        json!({
                            "decode_ms": ms(page.decode_time),
                            "db_ms": ms(took.saturating_sub(page.decode_time)),
                            "rows": page.row_count(),
                            "columns": page.column_count(),
                            "flights": page.flights,
                            "keyset": page.keyset.is_some(),
                        })
                    })
                    .await;
                if page.is_some() {
                    on_screen = page;
                }
            }
        }
        drop(session);
        self.settle().await;
    }

    /// Waits for the relay to close every connection, and records it.
    async fn settle(&mut self) {
        let Some(relay) = &self.relay else {
            tokio::time::sleep(Duration::from_millis(20)).await;
            return;
        };
        for _ in 0..500 {
            if relay.snapshot().active == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let active = relay.snapshot().active;
        self.out.record(json!({
            "type": "check", "name": "connections closed after use", "ok": false,
            "detail": format!("{active} still open 5 s after the client dropped them"),
        }));
    }
}

/// Teardown, failure and TLS checks through the relay. Not timing checks.
async fn checks(fixture: &Fixture, out: &mut Output) {
    // A relay whose server is gone: the connect fails promptly as a network
    // failure, and the relay keeps nothing open.
    let closed = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap();
    let relay = Relay::start(closed, Config::rtt(Duration::from_millis(20)))
        .await
        .unwrap();
    let started = Instant::now();
    let error = Session::connect(
        &fixture.endpoint("localhost", relay.port()),
        &fixture.password,
    )
    .await
    .err();
    let took = started.elapsed();
    let stats = relay.snapshot();
    out.record(json!({
        "type": "check", "name": "unreachable server through the relay fails fast",
        "ok": error.is_some() && stats.active == 0 && took < Duration::from_secs(5),
        "detail": format!("{:?} in {:.1} ms; upstream failures {}, open {}",
            error.map(|error| error.to_string()), ms(took), stats.upstream_failures, stats.active),
    }));

    // TLS stays end to end: the certificate names only `localhost`, so
    // asking for 127.0.0.1 through the relay must still be refused.
    let relay = Relay::start(fixture.upstream(), Config::rtt(Duration::ZERO))
        .await
        .unwrap();
    let refused = Session::connect(
        &fixture.endpoint("127.0.0.1", relay.port()),
        &fixture.password,
    )
    .await
    .err();
    let accepted = Session::connect(
        &fixture.endpoint("localhost", relay.port()),
        &fixture.password,
    )
    .await
    .map(|(session, _)| session.tables.len());
    out.record(json!({
        "type": "check", "name": "hostname verification holds through the relay",
        "ok": refused.is_some() && accepted.is_ok(),
        "detail": format!("wrong name: {:?}; right name: {:?}",
            refused.map(|error| error.to_string()), accepted.map_err(|error| error.to_string())),
    }));
}

#[test]
#[ignore = "benchmark: run through scripts/bench-latency.py"]
fn latency_baseline() {
    let plan = Plan::from_env();
    let fixture = Fixture::from_env();
    let mut out = Output(BufWriter::new(File::create(&plan.out).unwrap()));
    let started = Instant::now();
    runtime().unwrap().block_on(async {
        let observer = observe::connect(fixture.port, &fixture.ca, &fixture.password, "postgres")
            .await
            .unwrap();
        let version: String = observer
            .query_one("SELECT current_setting('server_version')", &[])
            .await
            .unwrap()
            .get(0);
        drop(observer);
        out.record(json!({
            "type": "meta", "server_version": version, "rtts_ms": plan.rtts,
            "samples": plan.samples, "seed": plan.seed, "jitter_ms": ms(plan.jitter),
            "workloads": {"calibrate": plan.calibrate, "connect": plan.connect, "pages": plan.pages},
            "tables": {"paged": PAGED, "other": OTHER},
            "relay": {"handshake": true, "chunk": Config::rtt(Duration::ZERO).chunk,
                      "queue": Config::rtt(Duration::ZERO).queue},
        }));
        checks(&fixture, &mut out).await;

        let mut order = SplitMix64(plan.seed);
        let mut pauses = SplitMix64(plan.seed ^ 0xA5A5_A5A5);
        let mut network_seed = SplitMix64(plan.seed.rotate_left(17));
        let mut skipped = Vec::new();
        for round in 0..plan.samples {
            // Direct first in every round: the reference for the relay at 0.
            let mut blocks: Vec<Option<u64>> = plan.rtts.iter().copied().map(Some).collect();
            for i in (1..blocks.len()).rev() {
                blocks.swap(i, (order.next() % (i as u64 + 1)) as usize);
            }
            blocks.insert(0, None);
            for rtt in blocks {
                let cost = Duration::from_millis(rtt.unwrap_or(0) * plan.block_round_trips())
                    + Duration::from_secs(1);
                if started.elapsed() + cost > plan.limit {
                    skipped.push(json!({ "round": round, "rtt_ms": rtt }));
                    continue;
                }
                let relay = match rtt {
                    Some(rtt) => {
                        let mut config = Config::rtt(Duration::from_millis(rtt));
                        config.jitter = plan.jitter;
                        config.seed = network_seed.next();
                        Some(Relay::start(fixture.upstream(), config).await.unwrap())
                    }
                    None => None,
                };
                let mut block = Block {
                    fixture: &fixture,
                    out: &mut out,
                    round,
                    rtt,
                    relay,
                    pauses: &mut pauses,
                };
                if plan.calibrate {
                    block.calibrate().await;
                }
                if plan.connect || plan.pages {
                    block.app(plan.connect, plan.pages).await;
                }
            }
        }
        out.record(json!({
            "type": "end", "elapsed_s": started.elapsed().as_secs_f64(), "skipped": skipped,
        }));
    });
}
