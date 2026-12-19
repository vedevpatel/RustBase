//! Reads against the representative workloads in `scripts/fixtures/workloads.sql`.
//!
//! The stress fixtures answer "what is the worst case". These answer "what
//! does an ordinary Supabase project cost". The test checks that each shape
//! browses correctly and prints how long the read of each page takes, from
//! request to decoded rows, so the numbers can sit beside the presentation
//! timings from `scripts/bench-postgres.py`.
//!
//! Run with `RUSTBASE_FIXTURE_WORKLOADS=realistic scripts/check-postgres.sh`.
//! `RUSTBASE_BENCH_RUNS` (default 5) sets how many times each page is read.

use std::time::{Duration, Instant};

use super::connection::{Endpoint, Password, Session};
use super::value::{FullValue, ReadOnlyReason, ValueLimit, ValueOutcome};
use crate::grid::{Cell, CellKind, GridSource};

/// 300 tenant tables, 4 `app` tables, 6 `analytics` tables (a partitioned
/// parent and its 3 partitions among them), plus the 6 stress-fixture tables
/// this role can read in the "Demo Space" schema and the 3 in "Fidelity"
/// (Whitespace, Paged, and Keyless, the keyless table the sort smoke checks).
const EXPECTED_CATALOG: usize = 300 + 4 + 6 + 6 + 3;

fn endpoint() -> Endpoint {
    Endpoint {
        host: "localhost".into(),
        port: std::env::var("RUSTBASE_TEST_PG_PORT")
            .expect("run through scripts/check-postgres.sh")
            .parse()
            .unwrap(),
        database: "postgres".into(),
        user: "rustbase_reader".into(),
        ca_file: Some(std::env::var_os("RUSTBASE_TEST_PG_CA").unwrap().into()),
    }
}

fn median(mut samples: Vec<Duration>) -> Duration {
    samples.sort();
    samples[samples.len() / 2]
}

#[test]
#[ignore = "requires RUSTBASE_FIXTURE_WORKLOADS=realistic scripts/check-postgres.sh"]
fn browses_representative_workloads() {
    assert_eq!(
        std::env::var("RUSTBASE_TEST_PG_WORKLOADS").as_deref(),
        Ok("realistic"),
        "the workload fixture was not loaded"
    );
    let runs: usize = std::env::var("RUSTBASE_BENCH_RUNS")
        .ok()
        .and_then(|runs| runs.parse().ok())
        .unwrap_or(5);
    let password = Password::new(
        std::env::var("RUSTBASE_TEST_PG_PASSWORD")
            .unwrap()
            .into_bytes(),
    );
    let mut report = Vec::new();

    super::connection::runtime().unwrap().block_on(async {
        // Catalog discovery, including a connect, over a project with
        // hundreds of small tables.
        let mut connects = Vec::new();
        // Only filled by trace builds.
        #[allow(unused_mut)]
        let mut handshakes: Vec<Duration> = Vec::new();
        #[allow(unused_mut)]
        let mut catalogs: Vec<Duration> = Vec::new();
        let mut last = None;
        for _ in 0..runs {
            let started = Instant::now();
            let (session, _) = Session::connect(&endpoint(), &password).await.unwrap();
            connects.push(started.elapsed());
            // Trace builds time the two stages, as scripts/bench-postgres.py does.
            #[cfg(feature = "trace")]
            {
                handshakes.push(session.connected_at - started);
                catalogs.push(session.catalog_ready_at - session.connected_at);
            }
            last = Some(session);
        }
        let session = last.unwrap();
        report.push((
            format!("Connect and discover {} tables", session.tables.len()),
            median(connects),
        ));
        if !handshakes.is_empty() {
            report.push(("  of which TLS and login".into(), median(handshakes)));
            report.push((
                format!(
                    "  of which catalog discovery ({} tables)",
                    session.tables.len()
                ),
                median(catalogs),
            ));
        }
        assert_eq!(session.tables.len(), EXPECTED_CATALOG);
        assert!(!session.catalog_truncated);
        let labels: Vec<_> = session.tables.iter().map(|table| table.label()).collect();
        for expected in [
            "app.users",
            "app.orders",
            "app.order_items",
            "app.documents",
            "analytics.events",
            "analytics.page_views",
            "analytics.measurements",
            "analytics.measurements_2025_02",
            "tenant_01.table_01",
            "tenant_20.table_15",
        ] {
            assert!(labels.iter().any(|label| label == expected), "{expected}");
        }
        // Sorted by schema then name, so tenant schemas sort after analytics and app.
        assert!(labels.windows(2).all(|pair| pair[0] <= pair[1]));

        let index = |name: &str| labels.iter().position(|label| label == name).unwrap();
        let time = |label: &str, table: &str, offset: usize| {
            let table = session.tables[index(table)].clone();
            let reader = session.reader.clone();
            let label = label.to_owned();
            async move {
                let mut samples = Vec::new();
                let mut page = None;
                for _ in 0..runs {
                    let started = Instant::now();
                    page = Some(reader.load_page(&table, offset).await.unwrap());
                    samples.push(started.elapsed());
                }
                (label, median(samples), page.unwrap())
            }
        };

        // uuid key, nullable columns, timestamptz, jsonb, text[].
        let (label, took, users) = time(
            "users: first page (uuid key, jsonb, text[])",
            "app.users",
            0,
        )
        .await;
        report.push((label, took));
        assert_eq!((users.row_count(), users.column_count()), (100, 8));
        assert!(users.ordered && users.has_more);
        assert_eq!(
            users.cell(0, 0),
            Cell::Text("00000000-0000-4000-8000-000000000001".into())
        );
        assert_eq!(users.cell(0, 5), Cell::Text("false".into()));
        assert_eq!(users.column_type(0), "uuid");
        assert_eq!(users.column_kind(0), CellKind::Uuid);
        assert_eq!(users.column_type(3), "timestamptz");
        assert_eq!(users.column_kind(3), CellKind::Temporal);
        assert_eq!(users.column_type(5), "bool");
        assert_eq!(users.column_type(7), "text[]");
        assert!(!users.primary_key(1)); // The unique email is not the primary key.
        assert_eq!(users.cell(6, 2), Cell::Null); // i = 7 has no name
        assert_eq!(users.cell(3, 7), Cell::Null);
        assert!(matches!(users.cell(0, 7), Cell::Text(tags) if tags == "{t1,region-1}"));
        let (label, took, users) = time("users: page 51 (offset 5,000)", "app.users", 5_000).await;
        report.push((label, took));
        assert_eq!(
            users.cell(0, 0),
            Cell::Text("00000000-0000-4000-8000-000000001389".into())
        );

        // identity key, enum, numeric, inet, foreign key.
        let (label, took, orders) =
            time("orders: first page (enum, numeric, inet)", "app.orders", 0).await;
        report.push((label, took));
        assert_eq!((orders.row_count(), orders.column_count()), (100, 8));
        assert!(
            orders.column_kind(3) == CellKind::Numeric && orders.column_kind(2) == CellKind::Text
        );
        assert_eq!(orders.cell(0, 0), Cell::Text("1".into()));
        assert_eq!(orders.cell(0, 2), Cell::Text("paid".into()));
        assert_eq!(orders.column_type(2), "app.order_status");
        assert_eq!(orders.column_type(3), "numeric(12,2)");
        assert_eq!(orders.column_kind(2), CellKind::Text);
        assert_eq!(orders.cell(0, 4), Cell::Text("USD".into()));

        // composite key.
        let (label, took, items) = time(
            "order_items: page 2 (composite key)",
            "app.order_items",
            100,
        )
        .await;
        report.push((label, took));
        assert_eq!(items.cell(0, 0), Cell::Text("51".into()));
        assert_eq!(items.cell(0, 1), Cell::Text("1".into()));
        assert!(items.ordered && items.has_more);

        // KB-sized text and nested jsonb: truncated to the preview, not 4 KB.
        let (label, took, documents) = time(
            "documents: first page (KB text, nested jsonb)",
            "app.documents",
            0,
        )
        .await;
        report.push((label, took));
        assert_eq!(documents.row_count(), 100);
        for column in [2, 4] {
            assert_eq!(documents.cell(0, column).raw().chars().count(), 512);
            assert!(documents.cell(0, column).is_preview());
        }
        assert!(matches!(documents.cell(0, 3), Cell::Text(search) if search.contains("'amet':")));

        // A table far larger than the preview limit pages up to row 10,000
        // and then stops, rather than offsetting through 200,000 rows.
        let (label, took, events) =
            time("events: page 1 of 200,000 rows", "analytics.events", 0).await;
        report.push((label, took));
        assert!(events.ordered && events.has_more && !events.preview_limit_reached);
        let (label, took, events) = time(
            "events: last allowed page (offset 9,900)",
            "analytics.events",
            9_900,
        )
        .await;
        report.push((label, took));
        assert_eq!((events.offset, events.row_count()), (9_900, 100));
        assert_eq!(events.cell(99, 0), Cell::Text("10000".into()));
        assert!(!events.has_more && events.preview_limit_reached);
        // An offset past the limit is refused, never moved to another page
        // (P2.1b.1 review: it used to be clamped to row 10,000).
        let events_table = session.tables[index("analytics.events")].clone();
        let beyond = session.reader.load_page(&events_table, 150_000).await;
        assert!(
            beyond
                .as_ref()
                .is_err_and(|error| error.message.contains("not read by position")),
            "{:?}",
            beyond.map(|page| (page.offset, page.row_count()))
        );

        // No primary key: an unordered preview of the first page only.
        let (label, took, views) = time(
            "page_views: no primary key (unordered preview)",
            "analytics.page_views",
            0,
        )
        .await;
        report.push((label, took));
        assert!(!views.ordered && !views.has_more);
        assert_eq!(views.row_count(), 100);
        let (_, _, views) = time("", "analytics.page_views", 500).await;
        assert_eq!(views.offset, 0, "an unordered table has no deep paging");

        // Partitioned parent with a composite key, and a leaf partition.
        let (label, took, parent) = time(
            "measurements: partitioned parent, composite key",
            "analytics.measurements",
            0,
        )
        .await;
        report.push((label, took));
        assert_eq!(parent.column_count(), 3);
        assert!(parent.ordered && parent.row_count() == 100);
        assert_eq!(parent.cell(0, 0), Cell::Text("1".into()));
        let (_, _, leaf) = time("", "analytics.measurements_2025_02", 0).await;
        assert_eq!(leaf.column_count(), 3);
        assert_eq!(leaf.row_count(), 100);

        // Typed identity (P2.1d): every row of every keyed shape has its
        // complete key in declared order, and a value loads by it.
        let reader = session.reader.clone();
        let full = async |page: &super::connection::TablePage, row, col| {
            let request = page.value_request(row, col, ValueLimit::Inline).unwrap();
            match reader.load_value(&request, None).await.unwrap() {
                ValueOutcome::Loaded {
                    value: FullValue::Text(text),
                    changed: false,
                    ..
                } => text.as_str().to_owned(),
                other => panic!("{other:?}"),
            }
        };
        for (page, parts) in [
            (&users, 1),
            (&orders, 1),
            (&items, 2),
            (&parent, 2),
            (&leaf, 2),
        ] {
            assert_eq!(page.read_only(), None);
            for row in 0..page.row_count() {
                let key = page.row_key(row).unwrap();
                assert_eq!(key.parts().len(), parts);
                assert!(page.row_version(row).is_some());
            }
        }
        let user = users.row_key(0).unwrap();
        assert_eq!(
            user.parts()[0].as_str(),
            "00000000-0000-4000-8000-000000001389"
        );
        assert_eq!(
            full(&orders, 0, 4).await,
            "USD",
            "char(3), unpadded at its length"
        );
        assert_eq!(full(&orders, 0, 2).await, "paid");
        assert_eq!(
            full(&users, 0, 6).await,
            "{\"plan\": \"free\", \"provider\": \"email\"}"
        );
        let item = items.row_key(0).unwrap();
        let texts: Vec<_> = item.parts().iter().map(|part| part.as_str()).collect();
        assert_eq!(texts, ["51", "1"]);
        assert_eq!(full(&parent, 0, 0).await, "1");
        // The whole document behind a 512-character preview.
        let body = full(&documents, 0, 2).await;
        assert!(body.chars().count() > 512);
        assert!(body.starts_with(&*documents.cell(0, 2).raw()));
        assert_eq!(views.read_only(), Some(ReadOnlyReason::NoPrimaryKey));
        eprintln!(
            "page key memory, 100 rows: users (uuid) {} B, orders (int8) {} B, \
             order_items (2 parts) {} B, measurements (2 parts) {} B",
            users.key_bytes(),
            orders.key_bytes(),
            items.key_bytes(),
            parent.key_bytes()
        );

        // A table from the middle of a 300-table catalog.
        let (label, took, small) = time(
            "tenant_10.table_08: small table in a large catalog",
            "tenant_10.table_08",
            0,
        )
        .await;
        report.push((label, took));
        assert_eq!(small.row_count(), 5);
        assert_eq!(small.cell(0, 1), Cell::Text("row 1".into()));
    });

    println!("\n| Workload (median of {runs}) | Read ms |");
    println!("| --- | ---: |");
    for (label, took) in &report {
        println!("| {label} | {:.1} |", took.as_secs_f64() * 1000.);
    }
    // The existing client deadline is 8 s; ordinary workloads must be far
    // inside it even on a slow machine.
    for (label, took) in &report {
        assert!(*took < Duration::from_secs(2), "{label} took {took:?}");
    }
}
