//! Filtering and sorting at depth (P2.1c.1). Headless; run it through
//! `scripts/bench-filter.sh`, which builds the release test binary, starts
//! the disposable fixture and records the machine.
//!
//! Provisions one disposable 1,000,000-row table in `rustbase_schema`
//! (timed on its own): `grp` and `other` hold 20 values of 50,000 rows each,
//! `maybe` is `grp` with every 13th row NULL, `k` holds 1,000 values, and
//! `label` 100,000 values. Indexes: `(grp DESC, id)`, `(other, id)` (so a
//! mixed order on `other` has no matching index), `(maybe, id)`, `(k, id)`
//! and `(label)`.
//!
//! 1. **Seeks** (the deferred P2.1b.1 finding). Each ordering, at rows
//!    1,000, 500,000 and 998,000, forward (after the row before) and
//!    backward (before the row a page on), read with the single expanded
//!    predicate and with the `UNION ALL` branches: `EXPLAIN (ANALYZE,
//!    BUFFERS)` once after one unmeasured run, then `RUSTBASE_FILTER_SAMPLES`
//!    timed runs of the bare statement. Every page is checked against the
//!    oracle (`ORDER BY … OFFSET`), and the two strategies against each other.
//! 2. **Workloads.** The brief's filtered reads through the app's own read
//!    (`load_view`, local, no added round trip): flights, wall time, the
//!    statement's server time and plan, and the client's cost of building it.
//! 3. **Cached views.** Switching between three views already read: the
//!    pane's routing serves each from the page cache, with no read.
//!
//! Nothing here asserts on timing; it fails only on broken setup or a page
//! that differs from the oracle.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio_postgres::Client;
use tokio_postgres::types::{FromSql, ToSql, Type};

use crate::grid::GridSource as _;
use crate::postgres::browser::flow::{How, PageFlow, Route};
use crate::postgres::connection::{Endpoint, Password, Session, TableRef, observe, runtime};
use crate::postgres::filter::{ColumnRef, Condition, Expr, Filter, Operator};
use crate::postgres::keyset::{
    self, Faults, Ordering, PageAsk, Seek, SortKey, Strategy, Target, ViewRequest, ViewSpec,
};
use crate::postgres::value::{CursorValues, PINNED_SETTINGS, TypedText};

const ROWS: usize = 1_000_000;
const PAGE: usize = 100;
const POSITIONS: [usize; 3] = [1_000, 500_000, 998_000];

const PROVISION: &str = "
    DROP SCHEMA IF EXISTS p21c1_bench CASCADE;
    CREATE SCHEMA p21c1_bench;
    GRANT USAGE ON SCHEMA p21c1_bench TO rustbase_reader;
    CREATE TABLE p21c1_bench.t (
        id bigint PRIMARY KEY, grp int NOT NULL, other int NOT NULL, maybe int,
        k int NOT NULL, label text NOT NULL, note text);
    INSERT INTO p21c1_bench.t
    SELECT i, i % 20, i % 20, CASE WHEN i % 13 = 0 THEN NULL ELSE i % 20 END, i % 1000,
           'label ' || lpad((i % 100000)::text, 6, '0'), 'note ' || i
    FROM generate_series(1, 1000000) AS i;
    CREATE INDEX t_grp_desc_id ON p21c1_bench.t (grp DESC, id);
    CREATE INDEX t_other_id ON p21c1_bench.t (other, id);
    CREATE INDEX t_maybe_id ON p21c1_bench.t (maybe, id);
    CREATE INDEX t_k_id ON p21c1_bench.t (k, id);
    CREATE INDEX t_label ON p21c1_bench.t (label);
    GRANT SELECT ON ALL TABLES IN SCHEMA p21c1_bench TO rustbase_reader;
";

/// An ordering of the seek comparison.
struct Order {
    name: &'static str,
    /// Leading column and its direction and NULL placement, or none: the
    /// primary key alone.
    lead: Option<(&'static str, bool, bool)>,
    /// The ORDER BY, as the oracle writes it.
    sql: &'static str,
    /// The leading column's text, as the oracle writes it.
    key: &'static str,
}

const ORDERS: [Order; 5] = [
    Order {
        name: "id (default view)",
        lead: None,
        sql: "id",
        key: "id::text",
    },
    Order {
        name: "grp DESC, id (mixed; index grp DESC, id)",
        lead: Some(("grp", true, true)),
        sql: "grp DESC, id",
        key: "grp::text, id::text",
    },
    Order {
        name: "other DESC, id (mixed; only index other, id)",
        lead: Some(("other", true, true)),
        sql: "other DESC, id",
        key: "other::text, id::text",
    },
    Order {
        name: "maybe ASC NULLS LAST, id (nullable; index maybe, id)",
        lead: Some(("maybe", false, false)),
        sql: "maybe ASC NULLS LAST, id",
        key: "maybe::text, id::text",
    },
    Order {
        name: "maybe DESC NULLS LAST, id (mixed, nullable; no matching index)",
        lead: Some(("maybe", true, false)),
        sql: "maybe DESC NULLS LAST, id",
        key: "maybe::text, id::text",
    },
];

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

/// A `json` value's text: its binary form is the text itself.
struct Json(String);

impl<'a> FromSql<'a> for Json {
    fn from_sql(_: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self(std::str::from_utf8(raw)?.to_owned()))
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::JSON
    }
}

/// What one EXPLAIN (ANALYZE, BUFFERS) says: times, buffers, the rows the
/// scans produced or filtered away, and which scans and sorts ran.
fn summarise(plan: &Value) -> Value {
    #[derive(Default)]
    struct Found {
        rows: u64,
        removed: u64,
        nodes: Vec<String>,
        conditions: Vec<String>,
    }
    fn walk(node: &Value, out: &mut Found) {
        let kind = node["Node Type"].as_str().unwrap_or("");
        if kind.contains("Scan") {
            out.rows += node["Actual Rows"].as_u64().unwrap_or(0)
                * node["Actual Loops"].as_u64().unwrap_or(1);
            out.removed += node["Rows Removed by Filter"].as_u64().unwrap_or(0);
            if let Some(cond) = node["Index Cond"].as_str() {
                out.conditions.push(cond.to_owned());
            }
        }
        if kind.contains("Scan") || kind.contains("Sort") || kind.contains("Append") {
            let index = node["Index Name"].as_str().unwrap_or("");
            out.nodes.push(if index.is_empty() {
                kind.to_owned()
            } else {
                format!("{kind} on {index}")
            });
        }
        for child in node["Plans"].as_array().into_iter().flatten() {
            walk(child, out);
        }
    }
    let top = &plan[0];
    let mut found = Found::default();
    walk(&top["Plan"], &mut found);
    json!({
        "execution_ms": top["Execution Time"],
        "planning_ms": top["Planning Time"],
        "shared_hit": top["Plan"]["Shared Hit Blocks"],
        "shared_read": top["Plan"]["Shared Read Blocks"],
        "rows_scanned": found.rows,
        "rows_removed_by_filter": found.removed,
        "nodes": found.nodes,
        "index_conditions": found.conditions,
    })
}

async fn explain(
    client: &Client,
    sql: &str,
    params: &[(&(dyn ToSql + Sync), Type)],
) -> (Value, String) {
    client
        .batch_execute(&format!("BEGIN READ ONLY; {PINNED_SETTINGS}"))
        .await
        .unwrap();
    let json = client
        .query_typed(
            &format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {sql}"),
            params,
        )
        .await
        .unwrap();
    let text = client
        .query_typed(
            &format!("EXPLAIN (ANALYZE, BUFFERS, COSTS OFF) {sql}"),
            params,
        )
        .await
        .unwrap();
    client.batch_execute("COMMIT").await.unwrap();
    let Json(json) = json[0].get(0);
    let text = text
        .iter()
        .map(|row| row.get::<_, String>(0))
        .collect::<Vec<_>>()
        .join("\n");
    (serde_json::from_str(&json).unwrap(), text)
}

/// Runs `sql` once and returns its time and the first column of each row
/// (the key: `id` is the only key column).
async fn run(
    client: &Client,
    sql: &str,
    params: &[(&(dyn ToSql + Sync), Type)],
) -> (Duration, Vec<String>) {
    client
        .batch_execute(&format!("BEGIN READ ONLY; {PINNED_SETTINGS}"))
        .await
        .unwrap();
    let started = Instant::now();
    let rows = client.query_typed(sql, params).await.unwrap();
    let took = started.elapsed();
    client.batch_execute("COMMIT").await.unwrap();
    (
        took,
        rows.iter()
            .map(|row| row.get::<_, Option<String>>(0).unwrap_or_default())
            .collect(),
    )
}

/// The ids of rows `from..from + PAGE` in `order`: the oracle. (The output
/// column is renamed so that `ORDER BY id` means the column, not its text.)
async fn oracle(owner: &Client, order: &str, filter: &str, from: usize) -> Vec<String> {
    owner
        .query(
            &format!(
                "SELECT id::text AS shown FROM p21c1_bench.t WHERE {filter} ORDER BY {order} \
                 OFFSET {from} LIMIT {PAGE}"
            ),
            &[],
        )
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect()
}

#[test]
#[ignore = "benchmark: run through scripts/bench-filter.sh"]
fn filtering_and_sorting_at_depth() {
    let out: PathBuf = std::env::var_os("RUSTBASE_FILTER_OUT")
        .expect("set RUSTBASE_FILTER_OUT; run scripts/bench-filter.sh")
        .into();
    std::fs::create_dir_all(&out).unwrap();
    let samples: usize = std::env::var("RUSTBASE_FILTER_SAMPLES")
        .ok()
        .map_or(5, |n| n.parse().unwrap());
    let port: u16 = std::env::var("RUSTBASE_TEST_PG_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let ca: PathBuf = std::env::var_os("RUSTBASE_TEST_PG_CA").unwrap().into();
    let password = Password::new(
        std::env::var("RUSTBASE_TEST_PG_PASSWORD")
            .unwrap()
            .into_bytes(),
    );
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            runtime()
                .unwrap()
                .block_on(Box::pin(bench(out, samples, port, ca, password)));
        })
        .unwrap()
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

async fn bench(out: PathBuf, samples: usize, port: u16, ca: PathBuf, password: Password) {
    let owner = observe::connect_as("rustbase_owner", port, &ca, &password, "rustbase_schema")
        .await
        .unwrap();
    let version: String = owner
        .query_one("SELECT current_setting('server_version')", &[])
        .await
        .unwrap()
        .get(0);
    let provisioning = Instant::now();
    owner.batch_execute(PROVISION).await.unwrap();
    owner
        .batch_execute("VACUUM ANALYZE p21c1_bench.t")
        .await
        .unwrap();
    let provisioning = provisioning.elapsed();
    eprintln!(
        "provisioned {ROWS} rows in {:.1} s",
        provisioning.as_secs_f64()
    );

    let benchmark = Instant::now();
    let endpoint = Endpoint {
        host: "localhost".into(),
        port,
        database: "rustbase_schema".into(),
        user: "rustbase_reader".into(),
        ca_file: Some(ca.clone()),
    };
    let (session, _) = Session::connect(&endpoint, &password).await.unwrap();
    let reader = session.reader.clone();
    let table: TableRef = session
        .tables
        .iter()
        .find(|table| table.schema() == "p21c1_bench" && table.name() == "t")
        .unwrap()
        .clone();
    let opened = reader.load_page(&table, 0).await.unwrap();
    let meta = opened.meta().clone();
    let column = |name: &str| {
        meta.columns
            .iter()
            .position(|column| column.name == name)
            .unwrap()
    };
    let mut plans = String::new();
    let mut mismatches = 0;

    // 1. Seeks.
    let mut seeks = Vec::new();
    for order in &ORDERS {
        let ordering = match order.lead {
            None => Ordering::default(),
            Some((name, descending, nulls_first)) => {
                let attnum = meta.columns[column(name)].attnum;
                let key = if descending {
                    SortKey::descending(attnum)
                } else {
                    SortKey::ascending(attnum)
                };
                Ordering::by([key.nulls_first(nulls_first)])
            }
        };
        let probe = reader
            .load_view(
                &table,
                &PageAsk::new(
                    Target::Keyset(Seek::First),
                    ViewRequest::new(ordering.clone(), None),
                ),
            )
            .await
            .unwrap();
        let template = probe.keyset.as_ref().unwrap().front.clone().unwrap().1;
        let strategies: &[Option<Strategy>] = match order.lead {
            None => &[None],
            Some(_) => &[Some(Strategy::Single), Some(Strategy::Union)],
        };
        for position in POSITIONS {
            let expected = oracle(&owner, order.sql, "true", position).await;
            let cursor_at = async |at: usize| {
                let texts: Vec<Option<String>> = owner
                    .query_one(
                        &format!(
                            "SELECT ARRAY[{}] FROM p21c1_bench.t ORDER BY {} OFFSET {at} LIMIT 1",
                            order.key, order.sql
                        ),
                        &[],
                    )
                    .await
                    .unwrap()
                    .get(0);
                let types: Vec<u32> = match order.lead {
                    None => vec![20],
                    Some(_) => vec![23, 20],
                };
                template.forged(CursorValues::forged(
                    texts
                        .iter()
                        .zip(&types)
                        .map(|(text, &oid)| {
                            text.as_deref().map(|text| TypedText::forged(oid, text))
                        })
                        .collect(),
                ))
            };
            let seeks_here = [
                ("forward", Seek::After(cursor_at(position - 1).await)),
                ("backward", Seek::Before(cursor_at(position + PAGE).await)),
            ];
            for (direction, seek) in &seeks_here {
                let mut pages: Vec<Vec<String>> = Vec::new();
                for strategy in strategies {
                    let mut view = ViewRequest::new(ordering.clone(), None);
                    view.faults = Faults {
                        strategy: *strategy,
                        ..Faults::default()
                    };
                    let spec = ViewSpec::resolve(0, &meta, &view).unwrap();
                    let query = keyset::page_query(&spec, seek);
                    let (declare, _) = meta.keyset_select(
                        &spec.sort_columns(),
                        &query.branches,
                        &query.order,
                        PAGE + 1,
                        0,
                    );
                    let sql = declare.split_once(" CURSOR FOR ").unwrap().1.to_owned();
                    let params = query.params();
                    let (_, mut keys) = run(&owner, &sql, &params).await;
                    keys.truncate(PAGE);
                    if *direction == "backward" {
                        keys.reverse();
                    }
                    if keys != expected {
                        mismatches += 1;
                        eprintln!(
                            "{} {direction} at {position}, {:?}: differs from the oracle",
                            order.name, query.strategy
                        );
                    }
                    pages.push(keys);
                    let (plan, text) = explain(&owner, &sql, &params).await;
                    let mut times = Vec::with_capacity(samples);
                    for _ in 0..samples {
                        times.push(ms(run(&owner, &sql, &params).await.0));
                    }
                    let min = times.iter().copied().fold(f64::INFINITY, f64::min);
                    let max = times.iter().copied().fold(0.0, f64::max);
                    let _ = writeln!(
                        plans,
                        "### {} · {direction} · row {position} · {:?}\n\n```\n{text}\n```\n",
                        order.name, query.strategy
                    );
                    seeks.push(json!({
                        "order": order.name, "position": position, "direction": direction,
                        "strategy": format!("{:?}", query.strategy),
                        "branches": query.branches.len(), "samples": samples,
                        "wall_ms": {"median": median(&mut times), "min": min, "max": max},
                        "explain": summarise(&plan),
                    }));
                }
                if pages.windows(2).any(|pair| pair[0] != pair[1]) {
                    mismatches += 1;
                    eprintln!(
                        "{} {direction} at {position}: strategies differ",
                        order.name
                    );
                }
            }
        }
    }

    // 2. Workloads through the app's own read.
    let attnum = |name: &str| meta.columns[column(name)].attnum;
    let col = |name: &str| ColumnRef::of(&meta, column(name));
    let c = |name: &str, operator: Operator, value: &str| {
        Expr::Condition(Condition::value(col(name), operator, value))
    };
    let workloads: Vec<(&str, Ordering, Expr, &str, &str)> = vec![
        (
            "selective indexed equality (k = 7, 1,000 rows)",
            Ordering::default(),
            c("k", Operator::Equal, "7"),
            "k = 7",
            "id",
        ),
        (
            "indexed range (100 <= k < 200, 10 %)",
            Ordering::default(),
            Expr::all([
                c("k", Operator::GreaterOrEqual, "100"),
                c("k", Operator::Less, "200"),
            ]),
            "k >= 100 AND k < 200",
            "id",
        ),
        (
            "duplicate-heavy, mixed (grp = 3 or 4, grp DESC, id)",
            Ordering::by([SortKey::descending(attnum("grp"))]),
            Expr::Condition(Condition::list(col("grp"), Operator::In, ["3", "4"])),
            "grp IN (3, 4)",
            "grp DESC, id",
        ),
        (
            "combined (grp = 3, k >= 500, maybe not null)",
            Ordering::by([SortKey::descending(attnum("grp"))]),
            Expr::all([
                c("grp", Operator::Equal, "3"),
                c("k", Operator::GreaterOrEqual, "500"),
                Expr::Condition(Condition::unary(col("maybe"), Operator::IsNotNull)),
            ]),
            "grp = 3 AND k >= 500 AND maybe IS NOT NULL",
            "grp DESC, id",
        ),
        (
            "text prefix, indexed (label starts with 'label 01234')",
            Ordering::default(),
            c(
                "label",
                Operator::StartsWith { ignore_case: false },
                "label 01234",
            ),
            "label LIKE 'label 01234%'",
            "id",
        ),
        (
            "text contains, no usable index (label contains '9999')",
            Ordering::default(),
            c("label", Operator::Contains { ignore_case: false }, "9999"),
            "strpos(label, '9999') > 0",
            "id",
        ),
    ];
    let mut reads = Vec::new();
    for (name, ordering, expr, sql_filter, sql_order) in &workloads {
        let view = ViewRequest::new(ordering.clone(), Some(Filter::new(expr.clone()).unwrap()));
        let first_ask = PageAsk::new(Target::Keyset(Seek::First), view.clone());
        let first = reader.load_view(&table, &first_ask).await.unwrap();
        let total: i64 = owner
            .query_one(
                &format!("SELECT count(*) FROM p21c1_bench.t WHERE {sql_filter}"),
                &[],
            )
            .await
            .unwrap()
            .get(0);
        // Next from the first page, and a page deep in the filtered rows.
        let found = first.keyset.as_ref().unwrap();
        let mut steps = vec![("first", Seek::First)];
        if let Some((_, back)) = found.back.clone()
            && found.after
        {
            steps.push(("next", Seek::After(back)));
        }
        let deep = (total as usize * 9 / 10).saturating_sub(PAGE);
        if deep > PAGE {
            let lead = sql_order.split(' ').next().unwrap();
            let texts: Vec<String> = owner
                .query_one(
                    &format!(
                        "SELECT ARRAY[{}] FROM p21c1_bench.t WHERE {sql_filter} ORDER BY {sql_order} \
                         OFFSET {} LIMIT 1",
                        if lead == "id" {
                            "id::text".to_owned()
                        } else {
                            format!("{lead}::text, id::text")
                        },
                        deep - 1
                    ),
                    &[],
                )
                .await
                .unwrap()
                .get(0);
            let types: Vec<u32> = if lead == "id" { vec![20] } else { vec![23, 20] };
            let template = found.front.clone().unwrap().1;
            let at = template.forged(CursorValues::forged(
                texts
                    .iter()
                    .zip(&types)
                    .map(|(text, &oid)| Some(TypedText::forged(oid, text)))
                    .collect(),
            ));
            steps.push(("deep", Seek::After(at)));
        }
        for (step, seek) in steps {
            let ask = PageAsk::new(Target::Keyset(seek.clone()), view.clone());
            let mut wall = Vec::new();
            let mut flights = 0;
            let mut shown = Vec::new();
            for _ in 0..samples {
                let started = Instant::now();
                let page = reader.load_view(&table, &ask).await.unwrap();
                wall.push(ms(started.elapsed()));
                flights = page.flights;
                shown = (0..page.row_count())
                    .map(|row| page.cell(row, 0).raw().into_owned())
                    .collect::<Vec<_>>();
            }
            let from = match step {
                "first" => 0,
                "next" => first.row_count(),
                _ => deep,
            };
            if shown != oracle(&owner, sql_order, sql_filter, from).await {
                mismatches += 1;
                eprintln!("{name} {step}: differs from the oracle");
            }
            // The statement alone, on the server, and the client's cost of
            // building it (resolving the view, writing the filter and the
            // seek).
            let spec = ViewSpec::resolve(0, &meta, &view).unwrap();
            let query = keyset::page_query(&spec, &seek);
            let (declare, _) = meta.keyset_select(
                &spec.sort_columns(),
                &query.branches,
                &query.order,
                PAGE + 1,
                0,
            );
            let sql = declare.split_once(" CURSOR FOR ").unwrap().1.to_owned();
            let (plan, text) = explain(&owner, &sql, &query.params()).await;
            let builds = 2_000;
            let started = Instant::now();
            let mut bytes = 0;
            for _ in 0..builds {
                let spec = ViewSpec::resolve(0, &meta, &view).unwrap();
                let query = keyset::page_query(&spec, &seek);
                let (sql, _) = meta.keyset_select(
                    &spec.sort_columns(),
                    &query.branches,
                    &query.order,
                    PAGE + 1,
                    0,
                );
                bytes += sql.len() + query.params().len();
            }
            let build_us = started.elapsed().as_secs_f64() * 1e6 / builds as f64;
            let _ = writeln!(plans, "### {name} · {step}\n\n```\n{text}\n```\n");
            reads.push(json!({
                "workload": name, "step": step, "matching_rows": total, "samples": samples,
                "flights": flights, "app_wall_ms_median": median(&mut wall),
                "strategy": format!("{:?}", query.strategy),
                "client_build_us": build_us, "statement_bytes": bytes / builds,
                "explain": summarise(&plan),
            }));
        }
    }

    // 3. Switching between cached views: the pane's routing, no read.
    let mut flow: PageFlow<()> = PageFlow::new();
    flow.begin_session(&session);
    let views: Vec<ViewRequest> = workloads[..3]
        .iter()
        .map(|(_, ordering, expr, _, _)| {
            ViewRequest::new(ordering.clone(), Some(Filter::new(expr.clone()).unwrap()))
        })
        .collect();
    for view in &views {
        let ask = PageAsk::new(Target::Open, view.clone());
        let Route::Read(sent) = flow.route(&session, &table, &ask, How::View, None, Instant::now())
        else {
            panic!("a view not read yet was served");
        };
        let result = reader.read_page(&table, &ask, None).await.map(Arc::new);
        assert!(flow.read_landed(Some(&session), &result, sent, Instant::now()));
    }
    let before = reader.page_reads.load(std::sync::atomic::Ordering::Relaxed);
    let switches = 300;
    let mut hits = Vec::with_capacity(switches);
    for i in 0..switches {
        let ask = PageAsk::new(Target::Open, views[i % views.len()].clone());
        let started = Instant::now();
        let route = flow.route(&session, &table, &ask, How::View, None, Instant::now());
        hits.push(started.elapsed().as_secs_f64() * 1e6);
        assert!(matches!(route, Route::Hit(_)), "switch {i} was not cached");
    }
    let after = reader.page_reads.load(std::sync::atomic::Ordering::Relaxed);
    let cache = json!({
        "views": views.len(), "switches": switches,
        "route_us": {"median": median(&mut hits), "max": hits.iter().copied().fold(0.0, f64::max)},
        "database_reads": after - before,
    });

    let benchmark = benchmark.elapsed();
    drop(session);
    owner
        .batch_execute("DROP SCHEMA p21c1_bench CASCADE")
        .await
        .unwrap();
    let report = json!({
        "server_version": version,
        "rows": ROWS,
        "page_rows": PAGE,
        "samples": samples,
        "provisioning_s": provisioning.as_secs_f64(),
        "benchmark_s": benchmark.as_secs_f64(),
        "mismatches": mismatches,
        "seeks": seeks,
        "workloads": reads,
        "cached_views": cache,
    });
    std::fs::write(
        out.join("results.json"),
        serde_json::to_string_pretty(&report).unwrap(),
    )
    .unwrap();
    std::fs::write(out.join("plans.md"), plans).unwrap();
    eprintln!(
        "benchmark {:.1} s (provisioning {:.1} s apart)",
        benchmark.as_secs_f64(),
        provisioning.as_secs_f64()
    );
    assert_eq!(mismatches, 0, "a page differed from the oracle");
}
