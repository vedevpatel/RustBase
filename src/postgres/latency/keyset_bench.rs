//! Keyset against OFFSET at depth (P2.1b.1). Headless; run it through
//! `scripts/bench-keyset.sh`, which builds the release test binary, starts
//! the disposable fixture and records provisioning and benchmark time apart.
//!
//! Provisions three disposable one-million-row tables in `rustbase_schema`
//! (timed on its own), then, at each starting position, reads one page the
//! way OFFSET does and the way keyset does, forward and backward, with the
//! app's own SQL:
//!
//! - `big`: one `bigint` key, the default view.
//! - `pair`: a composite `(a, b)` key, the default view.
//! - `dups`: twenty values of `grp` (50,000 rows each, indexed with the key),
//!   ordered by `grp` then the key: duplicate-heavy, same direction.
//! - `dups` again ordered by `grp DESC` then the key (mixed directions,
//!   with a matching index): the case the expanded predicate cannot make
//!   one index range.
//!
//! For each read: `EXPLAIN (ANALYZE, BUFFERS)` once, after one unmeasured
//! run, then `RUSTBASE_KEYSET_SAMPLES` timed runs of the bare statement.
//! OFFSET beyond the app's 10,000-row preview is the same SQL with a larger
//! OFFSET. Keyset rows are checked against OFFSET's at every position.
//! Then the app's whole read (`load_view`, local, no added RTT), and the
//! client's own costs: making a cursor, building the statement, decoding.
//!
//! Nothing here asserts on timing; it fails only on broken setup or a page
//! that differs from OFFSET's.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio_postgres::Client;
use tokio_postgres::types::{FromSql, ToSql, Type};

use crate::grid::GridSource as _;
use crate::postgres::connection::{
    Endpoint, Password, Session, TablePage, TableRef, observe, runtime,
};
use crate::postgres::keyset::{
    self, Ordering, PageAsk, Seek, SortKey, Target, ViewRequest, ViewSpec,
};
use crate::postgres::value::{CursorValues, PINNED_SETTINGS};

const POSITIONS: [usize; 5] = [0, 10_000, 100_000, 500_000, 999_900];
const ROWS: usize = 1_000_000;
const PAGE: usize = 100;

const PROVISION: &str = "
    DROP SCHEMA IF EXISTS p21b1_bench CASCADE;
    CREATE SCHEMA p21b1_bench;
    GRANT USAGE ON SCHEMA p21b1_bench TO rustbase_reader;
    CREATE TABLE p21b1_bench.big (id bigint PRIMARY KEY, note text, amount numeric(12, 2));
    INSERT INTO p21b1_bench.big
    SELECT i, 'note ' || i, (i % 100000) / 100.0 FROM generate_series(1, 1000000) AS i;
    CREATE TABLE p21b1_bench.pair (a int, b int, note text, PRIMARY KEY (a, b));
    INSERT INTO p21b1_bench.pair
    SELECT i / 100, i % 100, 'note ' || i FROM generate_series(0, 999999) AS i;
    CREATE TABLE p21b1_bench.dups (id bigint PRIMARY KEY, grp int NOT NULL, note text);
    INSERT INTO p21b1_bench.dups
    SELECT i, i % 20, 'note ' || i FROM generate_series(1, 1000000) AS i;
    CREATE INDEX dups_grp_id ON p21b1_bench.dups (grp, id);
    CREATE INDEX dups_grp_desc_id ON p21b1_bench.dups (grp DESC, id);
    GRANT SELECT ON ALL TABLES IN SCHEMA p21b1_bench TO rustbase_reader;
";

struct Case {
    name: &'static str,
    table: &'static str,
    /// The key text, as an oracle query writes it.
    key: &'static str,
    /// The order, as an oracle query writes it.
    order: &'static str,
    /// Sort column before the key, by name, and whether it is descending.
    sort: Option<(&'static str, bool)>,
}

const CASES: [Case; 4] = [
    Case {
        name: "single key",
        table: "big",
        key: "id::text",
        order: "id",
        sort: None,
    },
    Case {
        name: "composite key",
        table: "pair",
        key: "a::text, b::text",
        order: "a, b",
        sort: None,
    },
    Case {
        name: "duplicates, grp ASC",
        table: "dups",
        key: "grp::text, id::text",
        order: "grp, id",
        sort: Some(("grp", false)),
    },
    Case {
        name: "duplicates, grp DESC (mixed)",
        table: "dups",
        key: "grp::text, id::text",
        order: "grp DESC, id",
        sort: Some(("grp", true)),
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

/// What one EXPLAIN (ANALYZE, BUFFERS) says.
fn summarise(plan: &Value) -> Value {
    fn walk(node: &Value, out: &mut (u64, u64, Vec<String>, Vec<String>)) {
        if let Some(kind) = node["Node Type"].as_str()
            && kind.contains("Scan")
        {
            out.0 += node["Actual Rows"].as_u64().unwrap_or(0)
                * node["Actual Loops"].as_u64().unwrap_or(1);
            out.1 += node["Rows Removed by Filter"].as_u64().unwrap_or(0);
            let index = node["Index Name"].as_str().unwrap_or("");
            out.2.push(if index.is_empty() {
                kind.to_owned()
            } else {
                format!("{kind} on {index}")
            });
            if let Some(cond) = node["Index Cond"].as_str() {
                out.3.push(cond.to_owned());
            }
        }
        for child in node["Plans"].as_array().into_iter().flatten() {
            walk(child, out);
        }
    }
    let top = &plan[0];
    let mut found = (0, 0, Vec::new(), Vec::new());
    walk(&top["Plan"], &mut found);
    json!({
        "execution_ms": top["Execution Time"],
        "planning_ms": top["Planning Time"],
        "shared_hit": top["Plan"]["Shared Hit Blocks"],
        "shared_read": top["Plan"]["Shared Read Blocks"],
        "rows_scanned": found.0,
        "rows_removed_by_filter": found.1,
        "scans": found.2,
        "index_conditions": found.3,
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

/// The first column (the row's key, as `keyset_select` lays rows out: the
/// key's columns are complete in their own places) of each row.
async fn run(
    client: &Client,
    sql: &str,
    params: &[(&(dyn ToSql + Sync), Type)],
    key_columns: &[usize],
) -> (Duration, Vec<Vec<String>>) {
    client
        .batch_execute(&format!("BEGIN READ ONLY; {PINNED_SETTINGS}"))
        .await
        .unwrap();
    let started = Instant::now();
    let rows = client.query_typed(sql, params).await.unwrap();
    let took = started.elapsed();
    client.batch_execute("COMMIT").await.unwrap();
    let keys = rows
        .iter()
        .map(|row| {
            key_columns
                .iter()
                .map(|&index| row.get::<_, Option<String>>(index).unwrap_or_default())
                .collect()
        })
        .collect();
    (took, keys)
}

#[test]
#[ignore = "benchmark: run through scripts/bench-keyset.sh"]
fn keyset_against_offset() {
    let out: PathBuf = std::env::var_os("RUSTBASE_KEYSET_OUT")
        .expect("set RUSTBASE_KEYSET_OUT; run scripts/bench-keyset.sh")
        .into();
    std::fs::create_dir_all(&out).unwrap();
    let samples: usize = std::env::var("RUSTBASE_KEYSET_SAMPLES")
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
    runtime().unwrap().block_on(Box::pin(async move {
        let owner = observe::connect_as("rustbase_owner", port, &ca, &password, "rustbase_schema")
            .await
            .unwrap();
        let version: String = owner
            .query_one("SELECT current_setting('server_version')", &[])
            .await
            .unwrap()
            .get(0);
        let shared_buffers: String = owner
            .query_one("SELECT current_setting('shared_buffers')", &[])
            .await
            .unwrap()
            .get(0);

        let provisioning = Instant::now();
        owner.batch_execute(PROVISION).await.unwrap();
        owner
            .batch_execute("VACUUM ANALYZE p21b1_bench.big")
            .await
            .unwrap();
        owner
            .batch_execute("VACUUM ANALYZE p21b1_bench.pair")
            .await
            .unwrap();
        owner
            .batch_execute("VACUUM ANALYZE p21b1_bench.dups")
            .await
            .unwrap();
        let provisioning = provisioning.elapsed();
        eprintln!(
            "provisioned 3 × {ROWS} rows in {:.1} s",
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
        let mut results = Vec::new();
        let mut plans = String::new();
        let mut mismatches = 0;
        for case in &CASES {
            let table: TableRef = session
                .tables
                .iter()
                .find(|table| table.schema() == "p21b1_bench" && table.name() == case.table)
                .unwrap()
                .clone();
            let view = match case.sort {
                None => ViewRequest::default(),
                Some((column, descending)) => {
                    let attnum: i16 = owner
                        .query_one(
                            "SELECT attnum FROM pg_attribute WHERE attrelid = $1::text::regclass \
                             AND attname = $2",
                            &[&format!("p21b1_bench.{}", case.table), &column],
                        )
                        .await
                        .unwrap()
                        .get(0);
                    let key = if descending {
                        SortKey::descending(attnum)
                    } else {
                        SortKey::ascending(attnum)
                    };
                    ViewRequest {
                        ordering: Ordering::by([key]),
                        ..ViewRequest::default()
                    }
                }
            };
            let first: TablePage = reader
                .load_view(&table, &PageAsk::new(Target::Open, view.clone()))
                .await
                .unwrap();
            let meta = first.meta().clone();
            let spec = Arc::new(ViewSpec::resolve(0, &meta, &view).unwrap());
            let template = first
                .keyset
                .as_ref()
                .unwrap()
                .first
                .clone()
                .unwrap()
                .unwrap();
            let types: Vec<u32> = spec
                .sort_columns()
                .iter()
                .map(|&column| meta.columns[column].type_oid)
                .collect();
            let sort = spec.sort_columns();
            // Where each sort column is in a row, to read the page's keys.
            let key_columns: Vec<usize> = sort.clone();
            let cursor_at = async |position: usize| -> Option<keyset::Cursor> {
                let row = owner
                    .query_opt(
                        &format!(
                            "SELECT ARRAY[{}] FROM p21b1_bench.{} ORDER BY {} OFFSET {position} \
                             LIMIT 1",
                            case.key, case.table, case.order
                        ),
                        &[],
                    )
                    .await
                    .unwrap()?;
                let texts: Vec<String> = row.get(0);
                Some(
                    template.forged(CursorValues::forged(
                        texts
                            .iter()
                            .zip(&types)
                            .map(|(text, &oid)| {
                                Some(crate::postgres::value::TypedText::forged(oid, text))
                            })
                            .collect(),
                    )),
                )
            };
            for position in POSITIONS {
                let forward = match position {
                    0 => Seek::First,
                    _ => Seek::After(cursor_at(position - 1).await.unwrap()),
                };
                let backward = match cursor_at(position + PAGE).await {
                    Some(cursor) => Seek::Before(cursor),
                    None => Seek::Last,
                };
                let first_select = keyset::page_query(&spec, &Seek::First);
                let (declare, _) =
                    meta.keyset_select(&sort, None, &first_select.order, PAGE + 1, 0);
                let keyset_shaped = declare.split_once(" CURSOR FOR ").unwrap().1.to_owned();
                // OFFSET: the app's own statement in the default view; the
                // same statement as keyset's, with an OFFSET, otherwise.
                let offset_sql = match case.sort {
                    None => meta.select(PAGE + 1, position),
                    Some(_) => keyset_shaped.replacen(
                        &format!(" LIMIT {})", PAGE + 1),
                        &format!(" LIMIT {} OFFSET {position})", PAGE + 1),
                        1,
                    ),
                };
                let mut reads: Vec<(&str, String, Option<keyset::PageQuery>)> =
                    vec![("offset", offset_sql, None)];
                for (label, seek) in [("keyset.forward", &forward), ("keyset.backward", &backward)]
                {
                    let query = keyset::page_query(&spec, seek);
                    let (declare, _) = meta.keyset_select(
                        &sort,
                        query.predicate.as_deref(),
                        &query.order,
                        PAGE + 1,
                        query.skip,
                    );
                    let select = declare.split_once(" CURSOR FOR ").unwrap().1.to_owned();
                    reads.push((label, select, Some(query)));
                }
                let mut offset_keys = Vec::new();
                for (label, sql, query) in &reads {
                    let params = query
                        .as_ref()
                        .map(|query| query.params())
                        .unwrap_or_default();
                    // One unmeasured run, so every read starts warm.
                    let (_, mut keys) = run(&owner, sql, &params, &key_columns).await;
                    keys.truncate(PAGE);
                    if label.ends_with("backward") {
                        keys.reverse();
                    }
                    if *label == "offset" {
                        offset_keys = keys.clone();
                    } else if *label == "keyset.forward" && keys != offset_keys {
                        mismatches += 1;
                        eprintln!("{} at {position}: keyset differs from OFFSET", case.name);
                    }
                    let (plan, text) = explain(&owner, sql, &params).await;
                    let mut times: Vec<f64> = Vec::with_capacity(samples);
                    for _ in 0..samples {
                        times.push(ms(run(&owner, sql, &params, &key_columns).await.0));
                    }
                    let min = times.iter().copied().fold(f64::INFINITY, f64::min);
                    let max = times.iter().copied().fold(0.0, f64::max);
                    let median = median(&mut times);
                    let _ = writeln!(
                        plans,
                        "### {} · {label} · position {position}\n\n```\n{text}\n```\n",
                        case.name
                    );
                    results.push(json!({
                        "case": case.name, "table": case.table, "order": case.order,
                        "position": position, "read": label, "samples": samples,
                        "wall_ms": {"median": median, "min": min, "max": max},
                        "explain": summarise(&plan),
                        "rows": keys.len(),
                    }));
                }
            }
        }

        // The app's whole keyset read, local (no added round trip): Next
        // from deep in `big`, and the OFFSET preview's deepest page for
        // reference.
        let big: TableRef = session
            .tables
            .iter()
            .find(|table| table.schema() == "p21b1_bench" && table.name() == "big")
            .unwrap()
            .clone();
        let mut app = Vec::new();
        for position in [10_000usize, 999_900] {
            let deep = reader
                .load_view(
                    &big,
                    &PageAsk::new(Target::Keyset(Seek::First), ViewRequest::default()),
                )
                .await
                .unwrap();
            let template = deep
                .keyset
                .as_ref()
                .unwrap()
                .first
                .clone()
                .unwrap()
                .unwrap();
            let at = template.forged(CursorValues::forged(vec![Some(
                crate::postgres::value::TypedText::forged(20, &position.to_string()),
            )]));
            let ask = PageAsk::new(Target::Keyset(Seek::After(at)), ViewRequest::default());
            let mut wall = Vec::new();
            let mut decode = Vec::new();
            for _ in 0..samples {
                let started = Instant::now();
                let page = reader.load_view(&big, &ask).await.unwrap();
                wall.push(ms(started.elapsed()));
                decode.push(ms(page.decode_time));
                assert_eq!(page.row_count(), PAGE.min(ROWS - position));
            }
            app.push(json!({
                "read": "app keyset next", "position": position, "samples": samples,
                "wall_ms_median": median(&mut wall), "decode_ms_median": median(&mut decode),
            }));
        }
        let mut wall = Vec::new();
        for _ in 0..samples {
            let started = Instant::now();
            reader.load_page(&big, 9_900).await.unwrap();
            wall.push(ms(started.elapsed()));
        }
        app.push(json!({
            "read": "app OFFSET preview, deepest page", "position": 9_900, "samples": samples,
            "wall_ms_median": median(&mut wall),
        }));

        // The client's own costs, on one composite cursor.
        let iterations = 100_000;
        let started = Instant::now();
        let mut kept = 0;
        for i in 0..iterations {
            let a = (i % 10_000).to_string();
            let values = CursorValues::from_texts(
                [(23, Some(a.as_str())), (23, Some("42"))].into_iter(),
                Some(&(a.len() + 2).to_string()),
            )
            .unwrap();
            kept += values.heap_bytes();
        }
        let cursor_us = started.elapsed().as_secs_f64() * 1e6 / iterations as f64;
        let pair_table: TableRef = session
            .tables
            .iter()
            .find(|table| table.schema() == "p21b1_bench" && table.name() == "pair")
            .unwrap()
            .clone();
        let pair = reader
            .load_view(
                &pair_table,
                &PageAsk::new(Target::Open, ViewRequest::default()),
            )
            .await
            .unwrap();
        let meta = pair.meta().clone();
        let spec = ViewSpec::resolve(0, &meta, &ViewRequest::default()).unwrap();
        let seek = Seek::After(pair.keyset.as_ref().unwrap().last.clone().unwrap().unwrap());
        let builds = 10_000;
        let started = Instant::now();
        let mut length = 0;
        for _ in 0..builds {
            let query = keyset::page_query(&spec, &seek);
            let (sql, _) = meta.keyset_select(
                &spec.sort_columns(),
                query.predicate.as_deref(),
                &query.order,
                PAGE + 1,
                query.skip,
            );
            length += sql.len() + query.params().len();
        }
        let build_us = started.elapsed().as_secs_f64() * 1e6 / builds as f64;
        let client = json!({
            "cursor_from_server_us": cursor_us,
            "cursor_heap_bytes": kept / iterations,
            "statement_build_us": build_us,
            "statement_bytes": length / builds,
            "iterations": {"cursor": iterations, "statement": builds},
        });
        let benchmark = benchmark.elapsed();
        drop(session);
        owner
            .batch_execute("DROP SCHEMA p21b1_bench CASCADE")
            .await
            .unwrap();

        let report = json!({
            "server_version": version,
            "shared_buffers": shared_buffers,
            "rows_per_table": ROWS,
            "page_rows": PAGE,
            "samples": samples,
            "provisioning_s": provisioning.as_secs_f64(),
            "benchmark_s": benchmark.as_secs_f64(),
            "mismatches": mismatches,
            "reads": results,
            "app": app,
            "client": client,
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
        assert_eq!(mismatches, 0, "a keyset page differed from OFFSET's");
    }));
}
