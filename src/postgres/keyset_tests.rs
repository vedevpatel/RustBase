//! Keyset pagination against a real server (P2.1b.1).
//!
//! Each test makes its own schema in `rustbase_schema`, as its owner, and
//! pages it as `rustbase_reader` through the app's own read path. The
//! oracle is PostgreSQL's complete `ORDER BY` of the same table, written
//! here by hand, independently of the engine: travelling the whole table
//! one page at a time, forward from First and backward from Last, must give
//! exactly that list, every row once. Each mistake the engine guards against
//! has a negative control that shows the oracle would catch it.

use super::tests::{fixture_password, owner, schema_endpoint};
use super::*;
use crate::postgres::browser::paging::{Paging, Step};
use crate::postgres::keyset::{
    Cursor, Faults, Ineligible, Landed, Ordering as SortOrder, SortKey, Target,
};
use crate::postgres::value::{CursorProblem, CursorValues, TypedText};

pub(super) async fn connect() -> Session {
    Session::connect(&schema_endpoint(), &fixture_password())
        .await
        .unwrap()
        .0
}

pub(super) fn table_in(session: &Session, schema: &str, name: &str) -> TableRef {
    session
        .tables
        .iter()
        .find(|table| table.schema == schema && table.name == name)
        .unwrap_or_else(|| panic!("{schema}.{name} is not listed"))
        .clone()
}

/// A request for `target` in `view`, `rows` rows a page.
pub(super) fn ask(target: Target, view: &ViewRequest, rows: usize) -> PageAsk {
    PageAsk {
        rows: Some(rows),
        ..PageAsk::new(target, view.clone())
    }
}

/// Each row's primary key, as the page read it.
pub(super) fn keys_of(page: &TablePage) -> Vec<Vec<String>> {
    (0..page.row_count())
        .map(|row| match page.row_key(row) {
            Ok(key) => key
                .parts()
                .iter()
                .map(|part| part.as_str().to_owned())
                .collect(),
            // A key over 8 KiB is never sent whole: see `oversized_…`.
            Err(_) => vec![TOO_LARGE.to_owned()],
        })
        .collect()
}

/// What [`keys_of`] gives for a row whose key is too large to send.
const TOO_LARGE: &str = "<key over 8 KiB>";

pub(super) fn keyset(page: &TablePage) -> &KeysetPage {
    page.keyset.as_ref().expect("a keyset page")
}

pub(super) fn cursor(side: &Option<Result<Cursor, CursorProblem>>) -> Cursor {
    side.clone().expect("a row").expect("a cursor")
}

/// The oracle: every row's `key` (text expressions, in key order) in
/// `order`, under the pinned settings the app reads with.
pub(super) async fn oracle(
    owner: &Client,
    table: &str,
    key: &str,
    order: &str,
) -> Vec<Vec<String>> {
    owner
        .batch_execute(&format!("{BEGIN}; {PINNED_SETTINGS}"))
        .await
        .unwrap();
    let rows = owner
        .query(
            &format!("SELECT ARRAY[{key}]::text[] FROM {table} ORDER BY {order}"),
            &[],
        )
        .await;
    owner.batch_execute("COMMIT").await.unwrap();
    rows.unwrap().iter().map(|row| row.get(0)).collect()
}

/// The `attnum` of `column` in `table`.
pub(super) async fn attnum(owner: &Client, table: &str, column: &str) -> i16 {
    owner
        .query_one(
            "SELECT attnum FROM pg_attribute WHERE attrelid = $1::text::regclass AND attname = $2",
            &[&table, &column],
        )
        .await
        .unwrap()
        .get(0)
}

/// The whole table, one page of `rows` at a time: forward from First
/// through Next, or backward from Last through Previous, as the pane steps
/// (from the cursor nearest the edge; see `Paging::ask`). Strict: every
/// page after the first must be the one asked for (no restart from an end
/// on an unchanged table), and the pages are joined as they come, so a row
/// shown twice or skipped fails the comparison with the oracle. Gives up
/// after `limit` pages, so a broken engine cannot loop forever.
pub(super) async fn travel(
    reader: &ReadConnection,
    table: &TableRef,
    view: &ViewRequest,
    rows: usize,
    backward: bool,
    limit: usize,
) -> Result<Vec<Vec<String>>, String> {
    let mut pages: Vec<Vec<Vec<String>>> = Vec::new();
    let start = if backward { Seek::Last } else { Seek::First };
    let mut page = reader
        .load_view(table, &ask(Target::Keyset(start), view, rows))
        .await
        .map_err(|error| error.message)?;
    for _ in 0..limit {
        let found = keyset(&page);
        let expected = match (pages.is_empty(), backward) {
            (true, false) => Landed::First,
            (true, true) => Landed::Last,
            (false, false) => Landed::After,
            (false, true) => Landed::Before,
        };
        if found.landed != expected {
            return Err(format!(
                "page {} landed {:?}, not {expected:?}",
                pages.len(),
                found.landed
            ));
        }
        let count = page.row_count();
        pages.push(keys_of(&page));
        let more = if backward { found.before } else { found.after };
        if !more {
            if backward {
                pages.reverse();
            }
            return Ok(pages.concat());
        }
        let seek = if backward {
            match &found.front {
                Some((0, cursor)) => Seek::Before(cursor.clone()),
                Some((index, cursor)) => Seek::BeforeSkipping(cursor.clone(), *index),
                None => return Err("no cursor to go back from".into()),
            }
        } else {
            match &found.back {
                Some((index, cursor)) if *index + 1 == count => Seek::After(cursor.clone()),
                Some((index, cursor)) => Seek::AfterSkipping(cursor.clone(), count - 1 - index),
                None => return Err("no cursor to go on from".into()),
            }
        };
        page = reader
            .load_view(table, &ask(Target::Keyset(seek), view, rows))
            .await
            .map_err(|error| error.message)?;
    }
    Err(format!("still going after {limit} pages"))
}

/// Travels `table` both ways at each page size and requires the oracle's
/// rows, each once.
async fn check_view(
    reader: &ReadConnection,
    table: &TableRef,
    view: &ViewRequest,
    expected: &[Vec<String>],
    what: &str,
) {
    for rows in [1, 4, 7, expected.len().max(1), expected.len() + 3] {
        let limit = expected.len() / rows + 3;
        let forward = travel(reader, table, view, rows, false, limit).await;
        assert_eq!(
            forward.as_deref(),
            Ok(expected),
            "{what}, forward, {rows} a page"
        );
        let backward = travel(reader, table, view, rows, true, limit).await;
        assert_eq!(
            backward.as_deref(),
            Ok(expected),
            "{what}, backward, {rows} a page"
        );
        zigzag(reader, table, view, rows, expected, what).await;
    }
}

/// Direction changes: two pages on from First, one back, two on, then back
/// to the start. Every page must be exactly the oracle's rows at its place,
/// so a page that repeats or skips rows on turning fails.
pub(super) async fn zigzag(
    reader: &ReadConnection,
    table: &TableRef,
    view: &ViewRequest,
    rows: usize,
    expected: &[Vec<String>],
    what: &str,
) {
    let mut page = reader
        .load_view(table, &ask(Target::Keyset(Seek::First), view, rows))
        .await
        .unwrap();
    let mut at = 0;
    let moves = [true, true, false, true, true, false, false, false, false];
    for forward in moves {
        let shown = keys_of(&page);
        assert_eq!(
            shown,
            expected[at..at + shown.len()],
            "{what}, {rows} a page, at {at}"
        );
        let found = keyset(&page);
        let seek = match forward {
            true if found.after => Seek::After(cursor(&found.last)),
            false if found.before => Seek::Before(cursor(&found.first)),
            _ => continue,
        };
        page = reader
            .load_view(table, &ask(Target::Keyset(seek), view, rows))
            .await
            .unwrap();
        at = if forward {
            at + shown.len()
        } else {
            at.checked_sub(page.row_count())
                .unwrap_or_else(|| panic!("{what}: went back past the start"))
        };
    }
    let shown = keys_of(&page);
    assert_eq!(
        shown,
        expected[at..at + shown.len()],
        "{what}, {rows} a page, at {at}"
    );
}

const ORACLE_FIXTURE: &str = "
    CREATE SCHEMA p21b1_oracle;
    GRANT USAGE ON SCHEMA p21b1_oracle TO rustbase_reader;
    -- Duplicates, NULLs everywhere a sort column allows them, and the
    -- extremes of numeric, float and timestamp values.
    CREATE TABLE p21b1_oracle.dup (
        id int PRIMARY KEY, grp int, label text, amount numeric, at timestamptz, f float8);
    INSERT INTO p21b1_oracle.dup
    SELECT i,
           CASE WHEN i % 7 = 0 THEN NULL ELSE i % 4 END,
           CASE WHEN i % 5 = 0 THEN NULL WHEN i % 3 = 0 THEN '' ELSE 'L' || (i % 6) END,
           (CASE i % 6 WHEN 0 THEN 'NaN' WHEN 1 THEN '1e-30'
                       WHEN 2 THEN '123456789012345678901234567890.123456789'
                       WHEN 3 THEN '-1.10' WHEN 4 THEN 'Infinity' ELSE '-Infinity' END)::numeric,
           (CASE i % 8 WHEN 0 THEN NULL WHEN 1 THEN 'infinity' WHEN 2 THEN '-infinity'
                       WHEN 3 THEN '4713-01-01 00:00:00+00 BC'
                       WHEN 4 THEN '294276-12-31 23:59:59.999999+00'
                       WHEN 5 THEN '2024-02-29 12:34:56.789012+05:30'
                       ELSE '2024-02-29 12:34:56.789011+00' END)::timestamptz,
           (CASE i % 6 WHEN 0 THEN 'NaN' WHEN 1 THEN '-0' WHEN 2 THEN '0' WHEN 3 THEN 'Infinity'
                       WHEN 4 THEN '-Infinity' ELSE '1.7976931348623157e308' END)::float8
    FROM generate_series(1, 47) AS i;
    -- A composite key, declared out of column order, with repeated parts and
    -- extreme values in its key.
    CREATE TABLE p21b1_oracle.comp (
        a text, b bigint, c date, note text, PRIMARY KEY (b, a, c));
    INSERT INTO p21b1_oracle.comp
    SELECT CASE i % 3 WHEN 0 THEN '' WHEN 1 THEN 'ü' ELSE 'a' END,
           CASE i % 4 WHEN 0 THEN -9223372036854775808 WHEN 1 THEN 9223372036854775807
                      ELSE i % 2 END,
           (CASE i % 5 WHEN 0 THEN 'infinity' WHEN 1 THEN '-infinity'
                       WHEN 2 THEN '4713-01-01 BC' ELSE '2000-01-01' END)::date + 0,
           CASE WHEN i % 4 = 0 THEN NULL ELSE 'n' || (i % 3) END
    FROM generate_series(1, 60) AS i
    ON CONFLICT DO NOTHING;
    CREATE TABLE p21b1_oracle.empty (id int PRIMARY KEY);
    CREATE TABLE p21b1_oracle.single (id int PRIMARY KEY, v text);
    INSERT INTO p21b1_oracle.single VALUES (1, NULL);
    -- 28 rows: whole pages of 4 and 7, a partial page of 5 and 3.
    CREATE TABLE p21b1_oracle.exact (id int PRIMARY KEY);
    INSERT INTO p21b1_oracle.exact SELECT generate_series(1, 28);
    GRANT SELECT ON ALL TABLES IN SCHEMA p21b1_oracle TO rustbase_reader;
";

/// Every ordering, NULL placement and table shape, forward and backward at
/// several page sizes, equals PostgreSQL's ORDER BY: every row exactly once.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn keyset_travel_matches_the_order_by_oracle() {
    runtime().unwrap().block_on(Box::pin(async {
        let owner = owner().await;
        owner.batch_execute(ORACLE_FIXTURE).await.unwrap();
        let session = connect().await;
        let reader = &session.reader;

        let dup = table_in(&session, "p21b1_oracle", "dup");
        let at = |name| attnum(&owner, "p21b1_oracle.dup", name);
        let (id, grp, label, amount, when, f) = (
            at("id").await,
            at("grp").await,
            at("label").await,
            at("amount").await,
            at("at").await,
            at("f").await,
        );
        let cases: Vec<(&str, Vec<SortKey>)> = vec![
            ("id", vec![]),
            ("grp ASC NULLS LAST, id", vec![SortKey::ascending(grp)]),
            (
                "grp ASC NULLS FIRST, id",
                vec![SortKey::ascending(grp).nulls_first(true)],
            ),
            ("grp DESC NULLS FIRST, id", vec![SortKey::descending(grp)]),
            (
                "grp DESC NULLS LAST, id",
                vec![SortKey::descending(grp).nulls_first(false)],
            ),
            (
                "label ASC NULLS LAST, grp DESC NULLS FIRST, id",
                vec![SortKey::ascending(label), SortKey::descending(grp)],
            ),
            (
                "at DESC NULLS LAST, amount ASC NULLS LAST, id",
                vec![
                    SortKey::descending(when).nulls_first(false),
                    SortKey::ascending(amount),
                ],
            ),
            (
                "f ASC NULLS FIRST, id DESC",
                vec![
                    SortKey::ascending(f).nulls_first(true),
                    SortKey::descending(id),
                ],
            ),
            (
                "amount DESC NULLS LAST, f DESC NULLS FIRST, id",
                vec![
                    SortKey::descending(amount).nulls_first(false),
                    SortKey::descending(f),
                ],
            ),
        ];
        for (order, keys) in cases {
            let expected = oracle(&owner, "p21b1_oracle.dup", "id::text", order).await;
            assert_eq!(expected.len(), 47);
            let view = ViewRequest {
                ordering: SortOrder::by(keys),
                ..ViewRequest::default()
            };
            check_view(reader, &dup, &view, &expected, order).await;
        }

        let comp = table_in(&session, "p21b1_oracle", "comp");
        let at = |name| attnum(&owner, "p21b1_oracle.comp", name);
        let (a, note) = (at("a").await, at("note").await);
        let key = "b::text, a::text, c::text";
        for (order, keys) in [
            ("b, a, c", vec![]),
            ("a DESC, b, c", vec![SortKey::descending(a)]),
            (
                "note ASC NULLS FIRST, b, a, c",
                vec![SortKey::ascending(note).nulls_first(true)],
            ),
        ] {
            let expected = oracle(&owner, "p21b1_oracle.comp", key, order).await;
            assert!(expected.len() > 20, "{}", expected.len());
            let view = ViewRequest {
                ordering: SortOrder::by(keys),
                ..ViewRequest::default()
            };
            check_view(reader, &comp, &view, &expected, order).await;
        }

        for name in ["empty", "single", "exact"] {
            let table = table_in(&session, "p21b1_oracle", name);
            let expected = oracle(&owner, &format!("p21b1_oracle.{name}"), "id::text", "id").await;
            check_view(reader, &table, &ViewRequest::default(), &expected, name).await;
        }
        // Exact boundaries: a whole last page says there is nothing after
        // it, without an empty page.
        let exact = table_in(&session, "p21b1_oracle", "exact");
        let view = ViewRequest::default();
        let mut page = reader
            .load_view(&exact, &ask(Target::Keyset(Seek::First), &view, 7))
            .await
            .unwrap();
        for _ in 0..3 {
            let next = Seek::After(cursor(&keyset(&page).last));
            page = reader
                .load_view(&exact, &ask(Target::Keyset(next), &view, 7))
                .await
                .unwrap();
        }
        assert_eq!(page.row_count(), 7);
        assert!(
            !keyset(&page).after,
            "a whole last page has nothing after it"
        );
        let empty = table_in(&session, "p21b1_oracle", "empty");
        for seek in [Seek::First, Seek::Last] {
            let page = reader
                .load_view(&empty, &ask(Target::Keyset(seek), &view, 5))
                .await
                .unwrap();
            let found = keyset(&page);
            assert_eq!(page.row_count(), 0);
            assert!(!found.before && !found.after && found.first.is_none());
        }
    }));
}

/// The mistakes the engine avoids are caught by the oracle: no tie-breaker
/// with duplicate sort values, a row comparison over NULLs, a backward read
/// in forward order, and a cursor value cut short.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn keyset_negative_controls_fail_the_oracle() {
    runtime().unwrap().block_on(Box::pin(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "CREATE SCHEMA p21b1_negative;
                 GRANT USAGE ON SCHEMA p21b1_negative TO rustbase_reader;
                 CREATE TABLE p21b1_negative.t (id int PRIMARY KEY, grp int, note text);
                 INSERT INTO p21b1_negative.t
                 SELECT i, CASE WHEN i % 5 = 0 THEN NULL ELSE i % 3 END, 'n' || i
                 FROM generate_series(1, 40) AS i;
                 GRANT SELECT ON p21b1_negative.t TO rustbase_reader;",
            )
            .await
            .unwrap();
        let session = connect().await;
        let reader = &session.reader;
        let table = table_in(&session, "p21b1_negative", "t");
        let grp = attnum(&owner, "p21b1_negative.t", "grp").await;
        let by_grp = |faults: Faults| ViewRequest {
            ordering: SortOrder::by([SortKey::ascending(grp)]),
            faults,
            ..ViewRequest::default()
        };
        let expected = oracle(
            &owner,
            "p21b1_negative.t",
            "id::text",
            "grp ASC NULLS LAST, id",
        )
        .await;
        // The engine itself passes.
        let sound = by_grp(Faults::default());
        for backward in [false, true] {
            assert_eq!(
                travel(reader, &table, &sound, 4, backward, 20)
                    .await
                    .as_deref(),
                Ok(&expected[..])
            );
        }
        let wrong = |result: Result<Vec<Vec<String>>, String>| match result {
            Ok(rows) => rows != expected,
            Err(_) => true,
        };
        // No tie-breaker: rows with the same grp straddle page boundaries
        // and are skipped.
        let untied = by_grp(Faults {
            no_tie_breaker: true,
            ..Faults::default()
        });
        assert!(
            wrong(travel(reader, &table, &untied, 4, false, 20).await),
            "without tie-breakers the oracle still matched"
        );
        // A row comparison is NULL when grp is: travel stops at the NULLs.
        let rowwise = by_grp(Faults {
            row_comparison_with_nulls: true,
            ..Faults::default()
        });
        assert!(
            wrong(travel(reader, &table, &rowwise, 4, false, 20).await),
            "a row comparison over NULLs still matched"
        );
        // Backward in forward order: the earliest rows before the cursor,
        // not the nearest.
        let uninverted = by_grp(Faults {
            uninverted_backward: true,
            ..Faults::default()
        });
        assert!(
            wrong(travel(reader, &table, &uninverted, 4, true, 20).await),
            "an uninverted backward read still matched"
        );

        // A cursor value cut short finds another page. Cut on the server's
        // side, such a value is never made into a cursor: the size check
        // refuses it (see `CursorValues::from_server`).
        let view = ViewRequest::default();
        let first = reader
            .load_view(&table, &ask(Target::Keyset(Seek::First), &view, 12))
            .await
            .unwrap();
        let last = cursor(&keyset(&first).last);
        assert_eq!(last.values().values()[0].as_ref().unwrap().as_str(), "12");
        let cut = last.forged(CursorValues::forged(vec![Some(TypedText::forged(23, "1"))]));
        let honest = reader
            .load_view(&table, &ask(Target::Keyset(Seek::After(last)), &view, 3))
            .await
            .unwrap();
        let truncated = reader
            .load_view(&table, &ask(Target::Keyset(Seek::After(cut)), &view, 3))
            .await
            .unwrap();
        assert_eq!(keys_of(&honest), [["13"], ["14"], ["15"]]);
        assert_eq!(
            keys_of(&truncated),
            [["2"], ["3"], ["4"]],
            "a truncated cursor reads the wrong page"
        );
        assert_eq!(
            CursorValues::from_texts([(23, Some("1"))].into_iter(), Some("2")),
            Err(CursorProblem::Unavailable),
            "a value shorter than the server measured is refused"
        );
    }));
}

/// Warm keyset reads take one flight each: Next, Previous, Refresh, First
/// and Last. A cold visit takes two (columns, then rows).
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn keyset_reads_take_one_flight_when_warm() {
    runtime().unwrap().block_on(Box::pin(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "CREATE SCHEMA p21b1_flights;
                 GRANT USAGE ON SCHEMA p21b1_flights TO rustbase_reader;
                 CREATE TABLE p21b1_flights.t (id int PRIMARY KEY, note text);
                 INSERT INTO p21b1_flights.t SELECT i, 'n' || i FROM generate_series(1, 450) AS i;
                 GRANT SELECT ON p21b1_flights.t TO rustbase_reader;",
            )
            .await
            .unwrap();
        let session = connect().await;
        let reader = &session.reader;
        let table = table_in(&session, "p21b1_flights", "t");
        let view = ViewRequest::default();
        let open = reader
            .load_view(&table, &PageAsk::new(Target::Open, view.clone()))
            .await
            .unwrap();
        assert_eq!(open.flights, 2, "a cold visit");
        assert_eq!(keyset(&open).landed, Landed::First);
        let next = Seek::After(cursor(&keyset(&open).last));
        let next = reader
            .load_view(&table, &PageAsk::new(Target::Keyset(next), view.clone()))
            .await
            .unwrap();
        assert_eq!(
            (next.flights, next.cell(0, 0)),
            (1, Cell::Text("101".into()))
        );
        let previous = Seek::Before(cursor(&keyset(&next).first));
        let refresh = Seek::AtOrAfter(cursor(&keyset(&next).first));
        for (seek, first) in [
            (previous, "1"),
            (refresh, "101"),
            (Seek::First, "1"),
            (Seek::Last, "351"),
        ] {
            let page = reader
                .load_view(&table, &PageAsk::new(Target::Keyset(seek), view.clone()))
                .await
                .unwrap();
            assert_eq!(
                (page.flights, page.cell(0, 0)),
                (1, Cell::Text(first.into()))
            );
            assert_eq!(page.row_count(), 100);
        }
        // Previous that reaches the start with less than a page: just those
        // rows, in the same one flight, never the rows after them again.
        let mut page = reader
            .load_view(
                &table,
                &PageAsk::new(Target::Keyset(Seek::Last), view.clone()),
            )
            .await
            .unwrap();
        for first in ["251", "151", "51", "1"] {
            let previous = Seek::Before(cursor(&keyset(&page).first));
            page = reader
                .load_view(
                    &table,
                    &PageAsk::new(Target::Keyset(previous), view.clone()),
                )
                .await
                .unwrap();
            assert_eq!(
                (page.flights, page.cell(0, 0)),
                (1, Cell::Text(first.into()))
            );
        }
        assert_eq!(page.row_count(), 50);
        assert_eq!(page.cell(49, 0), Cell::Text("50".into()));
        assert!(!keyset(&page).before && keyset(&page).landed == Landed::Before);
    }));
}

/// Keyset pages go past the OFFSET preview's 10,000 rows, both ways, and
/// the place of each page is kept as the reader moves.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn keyset_pages_go_beyond_the_preview_limit() {
    runtime().unwrap().block_on(Box::pin(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "CREATE SCHEMA p21b1_deep;
                 GRANT USAGE ON SCHEMA p21b1_deep TO rustbase_reader;
                 CREATE TABLE p21b1_deep.t (id int PRIMARY KEY, note text);
                 INSERT INTO p21b1_deep.t SELECT i, 'n' || i FROM generate_series(1, 25000) AS i;
                 GRANT SELECT ON p21b1_deep.t TO rustbase_reader;",
            )
            .await
            .unwrap();
        let session = connect().await;
        let reader = &session.reader;
        let table = table_in(&session, "p21b1_deep", "t");
        // The OFFSET preview stops at 10,000 rows.
        let capped = reader.load_page(&table, 9_950).await.unwrap();
        assert!(capped.preview_limit_reached && !capped.has_more);

        // Through the pane's own navigation state, 120 pages in.
        let mut page = reader
            .load_view(&table, &PageAsk::new(Target::Open, ViewRequest::default()))
            .await
            .unwrap();
        let mut paging = Paging::after_read(None, &page);
        assert_eq!(
            (paging.position(), paging.label().as_str()),
            (Some(0), "Rows 1–100")
        );
        assert!(!paging.can(Step::Previous) && paging.can(Step::Next));
        for _ in 0..120 {
            let ask = paging.ask(Step::Next).expect("there is a next page");
            page = reader.load_view(&table, &ask).await.unwrap();
            paging = Paging::after_read(Some(&paging), &page);
        }
        assert_eq!(paging.position(), Some(12_000));
        assert_eq!(paging.label(), "Rows 12,001–12,100");
        assert_eq!(page.cell(0, 0), Cell::Text("12001".into()));
        assert!(!paging.preview_limit_reached());

        // Last: the place is unknown, so no row number is invented.
        page = reader
            .load_view(&table, &paging.ask(Step::Last).unwrap())
            .await
            .unwrap();
        paging = Paging::after_read(Some(&paging), &page);
        assert_eq!(paging.position(), None);
        assert_eq!(paging.label(), "Last 100 rows");
        assert_eq!(page.cell(99, 0), Cell::Text("25000".into()));
        page.place(paging.position());
        assert!(!page.numbered(), "rows after Last have no numbers");
        assert!(!paging.can(Step::Next) && paging.can(Step::Previous));
        page = reader
            .load_view(&table, &paging.ask(Step::Previous).unwrap())
            .await
            .unwrap();
        paging = Paging::after_read(Some(&paging), &page);
        assert_eq!(
            (paging.position(), paging.label().as_str()),
            (None, "100 rows")
        );
        assert_eq!(page.cell(0, 0), Cell::Text("24801".into()));
        // Refresh keeps the page where it is.
        let again = reader
            .load_view(&table, &paging.ask(Step::Refresh).unwrap())
            .await
            .unwrap();
        assert_eq!(again.cell(0, 0), Cell::Text("24801".into()));
        assert_eq!(Paging::after_read(Some(&paging), &again).position(), None);
    }));
}

/// Tables whose rows cannot be identified or ordered by keyset keep the
/// bounded OFFSET preview, and say so by having no keyset page.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn ineligible_tables_keep_the_offset_preview() {
    runtime().unwrap().block_on(Box::pin(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "CREATE SCHEMA p21b1_fallback;
                 GRANT USAGE ON SCHEMA p21b1_fallback TO rustbase_reader;
                 CREATE TABLE p21b1_fallback.keyless (v int);
                 INSERT INTO p21b1_fallback.keyless SELECT generate_series(1, 150);
                 CREATE TABLE p21b1_fallback.base (id int PRIMARY KEY, v text);
                 CREATE TABLE p21b1_fallback.heir () INHERITS (p21b1_fallback.base);
                 INSERT INTO p21b1_fallback.base SELECT i, 'b' FROM generate_series(1, 150) AS i;
                 CREATE TABLE p21b1_fallback.granted (id int PRIMARY KEY, v text);
                 INSERT INTO p21b1_fallback.granted SELECT i, 'g' FROM generate_series(1, 150) AS i;
                 CREATE EXTENSION IF NOT EXISTS citext SCHEMA p21b1_fallback;
                 CREATE TABLE p21b1_fallback.folded (k p21b1_fallback.citext PRIMARY KEY);
                 INSERT INTO p21b1_fallback.folded SELECT 'k' || i FROM generate_series(1, 150) AS i;
                 GRANT SELECT ON p21b1_fallback.keyless, p21b1_fallback.base,
                                 p21b1_fallback.heir, p21b1_fallback.folded TO rustbase_reader;
                 GRANT SELECT (id, v) ON p21b1_fallback.granted TO rustbase_reader;",
            )
            .await
            .unwrap();
        let session = connect().await;
        let reader = &session.reader;
        for (name, why) in [
            ("keyless", Ineligible::Identity(ReadOnlyReason::NoPrimaryKey)),
            (
                "base",
                Ineligible::Identity(ReadOnlyReason::InheritanceParent),
            ),
            (
                "granted",
                Ineligible::Identity(ReadOnlyReason::VersionNotReadable),
            ),
            ("folded", Ineligible::Unorderable { column: 0 }),
        ] {
            let table = table_in(&session, "p21b1_fallback", name);
            let opened = reader
                .load_view(&table, &PageAsk::new(Target::Open, ViewRequest::default()))
                .await
                .unwrap();
            assert!(opened.keyset.is_none(), "{name} paged by keyset");
            assert!(!opened.keyset_capable(), "{name}");
            assert_eq!(opened.reset, None, "opening is not a reset");
            assert_eq!(
                ViewSpec::resolve(0, &opened.meta, &ViewRequest::default()).err(),
                Some(why),
                "{name}"
            );
            // Asking for a keyset page anyway reads the OFFSET preview's
            // first page, and says why.
            let asked = reader
                .load_view(&table, &PageAsk::new(Target::Keyset(Seek::Last), ViewRequest::default()))
                .await
                .unwrap();
            assert!(asked.keyset.is_none() && asked.offset == 0, "{name}");
            assert_eq!(asked.reset, Some(Reset::Fallback(why)), "{name}");
            let paging = Paging::after_read(None, &opened);
            assert!(!paging.has_ends(), "{name} offers First and Last");
        }
        // The preview limit still holds for them.
        let table = table_in(&session, "p21b1_fallback", "base");
        let page = reader.load_page(&table, 100).await.unwrap();
        assert!(page.keyset.is_none() && page.offset == 100);
    }));
}

/// One step through the pane's own navigation state.
async fn go(
    reader: &ReadConnection,
    table: &TableRef,
    paging: &Paging,
    step: Step,
) -> (TablePage, Paging) {
    let ask = paging
        .ask(step)
        .unwrap_or_else(|| panic!("{step:?} is not offered at {:?}", paging.position()));
    let page = reader.load_view(table, &ask).await.unwrap();
    let next = Paging::after_read(Some(paging), &page);
    (page, next)
}

/// Sort values over 8 KiB are never cut to make a cursor: such a row has
/// none. Steps across it go from the nearest row that has one, so they
/// work at any depth, beyond the preview limit and after Last, in the
/// view's own order, and the page they reach has cursors again. Refresh
/// anchors at the last row when the first has no cursor; with neither, it
/// is not offered (the page stays, and its note says why). Nothing is ever
/// read by position in a keyset view, so nothing is clamped.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn oversized_cursors_never_move_the_reader() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            // 10,500 rows: pages of 100 line up from First and from Last.
            // Rows over 8 KiB at page edges: the first row at 200 and 10,100,
            // the last at 399 and 10,299, both at 10,300 and 10,399.
            owner
                .batch_execute(
                    "CREATE SCHEMA p21b1_large;
                     GRANT USAGE ON SCHEMA p21b1_large TO rustbase_reader;
                     CREATE TABLE p21b1_large.t (k text PRIMARY KEY, label text);
                     INSERT INTO p21b1_large.t
                     SELECT lpad(i::text, 6, '0')
                            || CASE WHEN i - 1 IN (200, 399, 10100, 10299, 10300, 10399)
                                    THEN repeat('x', 9000) ELSE '' END,
                            'n' || i
                     FROM generate_series(1, 10500) AS i;
                     CREATE TABLE p21b1_large.labelled (k text PRIMARY KEY, label text);
                     INSERT INTO p21b1_large.labelled VALUES
                         ('a', 'x'), ('b', repeat('l', 9000)), (repeat('m', 9000), 'y'),
                         ('n', 'z'), ('o', 'w'), ('p', 'v');
                     GRANT SELECT ON ALL TABLES IN SCHEMA p21b1_large TO rustbase_reader;",
                )
                .await
                .unwrap();
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21b1_large", "t");
            let expected = oracle(
                &owner,
                "p21b1_large.t",
                &format!("CASE WHEN octet_length(k) > 8192 THEN '{TOO_LARGE}' ELSE k END"),
                "k",
            )
            .await;
            assert_eq!(expected.len(), 10_500);
            let rows_at =
                |position: usize, rows: usize| expected[position..position + rows].to_vec();

            // Forward from First, through every edge, as the pane steps.
            let mut page = reader
                .load_view(&table, &PageAsk::new(Target::Open, ViewRequest::default()))
                .await
                .unwrap();
            let mut paging = Paging::after_read(None, &page);
            let mut seen = keys_of(&page);
            let mut checked = Vec::new();
            while paging.can(Step::Next) {
                (page, paging) = go(reader, &table, &paging, Step::Next).await;
                let position = paging.position().expect("counted from First");
                assert!(page.keyset.is_some(), "a keyset page at {position}");
                assert_eq!(keyset(&page).landed, Landed::After, "at {position}");
                assert_eq!(keys_of(&page), rows_at(position, page.row_count()));
                seen.extend(keys_of(&page));
                if [200, 300, 10_100, 10_200, 10_300].contains(&position) {
                    // Refresh keeps the page exactly, with its place: inside
                    // the preview limit and beyond it alike.
                    let first_oversized = keys_of(&page)[0] == [TOO_LARGE];
                    let last_oversized = keys_of(&page)[99] == [TOO_LARGE];
                    if first_oversized && last_oversized {
                        assert!(!paging.can(Step::Refresh), "at {position}");
                        assert!(paging.note().is_some(), "the page says why, at {position}");
                        assert!(paging.can(Step::First) && paging.can(Step::Last));
                    } else {
                        let ask = paging.ask(Step::Refresh).unwrap();
                        match (&ask.target, first_oversized) {
                            (Target::Keyset(Seek::AtOrBefore(_)), true)
                            | (Target::Keyset(Seek::AtOrAfter(_)), false) => {}
                            (other, _) => panic!("Refresh at {position} asked {other:?}"),
                        }
                        let (again, kept) = go(reader, &table, &paging, Step::Refresh).await;
                        assert_eq!(keys_of(&again), keys_of(&page), "Refresh at {position}");
                        assert_eq!(kept.position(), Some(position));
                        assert!(paging.note().is_none());
                    }
                    checked.push(position);
                }
            }
            assert_eq!(checked, [200, 300, 10_100, 10_200, 10_300]);
            assert_eq!(seen, expected, "forward: every row once");
            assert_eq!(paging.position(), Some(10_400));

            // Backward from Last: the place is unknown until the start, and
            // every edge is crossed from the nearest cursor.
            (page, paging) = go(reader, &table, &paging, Step::Last).await;
            let mut pages = vec![keys_of(&page)];
            let mut refreshed = false;
            while paging.can(Step::Previous) {
                (page, paging) = go(reader, &table, &paging, Step::Previous).await;
                assert_eq!(keyset(&page).landed, Landed::Before);
                if keys_of(&page)[0] == [TOO_LARGE] && keys_of(&page)[99] != [TOO_LARGE] {
                    // Refresh after Last, with no known place, keeps the page.
                    let (again, kept) = go(reader, &table, &paging, Step::Refresh).await;
                    assert_eq!(keys_of(&again), keys_of(&page));
                    assert_eq!(kept.position(), paging.position());
                    refreshed = true;
                }
                pages.push(keys_of(&page));
            }
            assert!(refreshed);
            assert_eq!(paging.position(), Some(0), "the start is known");
            pages.reverse();
            assert_eq!(pages.concat(), expected, "backward: every row once");

            // Nothing is read by position in a keyset view or past the
            // preview: refused, never clamped to another page.
            let deep = reader.load_view(&table, &PageAsk::offset(12_000)).await;
            assert!(deep.is_err(), "a position past the preview was read");
            let label = attnum(&owner, "p21b1_large.t", "label").await;
            let by_label = ViewRequest {
                ordering: SortOrder::by([SortKey::ascending(label)]),
                ..ViewRequest::default()
            };
            let sorted = reader
                .load_view(&table, &PageAsk::new(Target::Offset(100), by_label))
                .await;
            assert!(
                sorted.is_err(),
                "OFFSET would have ignored the view's order"
            );

            // A sort column outside the key, over 8 KiB together with the
            // key: both ways, from the nearest cursors.
            let labelled = table_in(&session, "p21b1_large", "labelled");
            let label = attnum(&owner, "p21b1_large.labelled", "label").await;
            let by_label = ViewRequest {
                ordering: SortOrder::by([SortKey::ascending(label)]),
                ..ViewRequest::default()
            };
            let page = reader
                .load_view(&labelled, &ask(Target::Keyset(Seek::First), &by_label, 2))
                .await
                .unwrap();
            assert_eq!(
                keyset(&page).first.as_ref().unwrap().as_ref().err(),
                Some(&CursorProblem::TooLarge { bytes: 9001 })
            );
            assert!(matches!(keyset(&page).front, Some((1, _))));
            let expected = oracle(
                &owner,
                "p21b1_large.labelled",
                &format!("CASE WHEN octet_length(k) > 8192 THEN '{TOO_LARGE}' ELSE k END"),
                "label, k",
            )
            .await;
            for rows in [2, 3, 4] {
                for backward in [false, true] {
                    assert_eq!(
                        travel(reader, &labelled, &by_label, rows, backward, 10)
                            .await
                            .as_deref(),
                        Ok(&expected[..]),
                        "{rows} a page, backward {backward}"
                    );
                }
            }
        }));
    });
}

/// Another connection changes the table between page reads. Cursors compare
/// values, so inserts and deletes never invalidate them; rows that change
/// their sort value can cross the page boundary (documented). Changes to
/// the key, the columns, the relation or the permissions reset the view or
/// fail the read; nothing is ever read from a stale cursor under new
/// metadata.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn keyset_follows_concurrent_changes() {
    // One long scenario: its future's frames outgrow a test thread's
    // default stack in a debug build.
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE SCHEMA p21b1_live;
                 GRANT USAGE ON SCHEMA p21b1_live TO rustbase_reader;
                 CREATE TABLE p21b1_live.t (id int PRIMARY KEY, v int);
                 INSERT INTO p21b1_live.t SELECT i * 10, i FROM generate_series(1, 30) AS i;
                 GRANT SELECT ON p21b1_live.t TO rustbase_reader;",
                )
                .await
                .unwrap();
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21b1_live", "t");
            let view = ViewRequest::default();
            let read = |seek: Seek| {
                let ask = ask(Target::Keyset(seek), &view, 5);
                let table = table.clone();
                async move { reader.load_view(&table, &ask).await }
            };
            let ids = |page: &TablePage| -> Vec<i64> {
                keys_of(page)
                    .iter()
                    .map(|key| key[0].parse().unwrap())
                    .collect()
            };

            let page = read(Seek::First).await.unwrap();
            assert_eq!(ids(&page), [10, 20, 30, 40, 50]);
            // Inserted before the cursor: not on the way forward. After it: next.
            owner
                .batch_execute("INSERT INTO p21b1_live.t VALUES (5, 0), (55, 0)")
                .await
                .unwrap();
            let page = read(Seek::After(cursor(&keyset(&page).last)))
                .await
                .unwrap();
            assert_eq!(ids(&page), [55, 60, 70, 80, 90]);
            // ... and on the way back.
            let back = read(Seek::Before(cursor(&keyset(&page).first)))
                .await
                .unwrap();
            assert_eq!(ids(&back), [10, 20, 30, 40, 50]);
            assert!(keyset(&back).before, "row 5 is still before");

            // The cursor row deleted: it still marks the place.
            owner
                .batch_execute("DELETE FROM p21b1_live.t WHERE id = 90")
                .await
                .unwrap();
            let page = read(Seek::After(cursor(&keyset(&page).last)))
                .await
                .unwrap();
            assert_eq!(ids(&page), [100, 110, 120, 130, 140]);
            assert_eq!(page.reset, None);

            // The whole current page deleted: Refresh shows what follows, and
            // Previous what precedes.
            owner
                .batch_execute("DELETE FROM p21b1_live.t WHERE id BETWEEN 100 AND 140")
                .await
                .unwrap();
            let refreshed = read(Seek::AtOrAfter(cursor(&keyset(&page).first)))
                .await
                .unwrap();
            assert_eq!(ids(&refreshed), [150, 160, 170, 180, 190]);
            let previous = read(Seek::Before(cursor(&keyset(&page).first)))
                .await
                .unwrap();
            assert_eq!(ids(&previous), [50, 55, 60, 70, 80]);

            // Every row after the page deleted: Next shows the last page instead
            // of an empty one.
            owner
                .batch_execute("DELETE FROM p21b1_live.t WHERE id > 190")
                .await
                .unwrap();
            let next = read(Seek::After(cursor(&keyset(&refreshed).last)))
                .await
                .unwrap();
            assert_eq!(keyset(&next).landed, Landed::Last);
            assert_eq!(ids(&next), [150, 160, 170, 180, 190]);
            assert!(!keyset(&next).after);

            // Sort values changed between reads, ordered by v: a row moved from
            // ahead to behind the cursor is skipped, and one moved from behind
            // to ahead is seen twice. Disclosed, not hidden.
            let v = attnum(&owner, "p21b1_live.t", "v").await;
            let by_v = ViewRequest {
                ordering: SortOrder::by([SortKey::ascending(v)]),
                ..ViewRequest::default()
            };
            owner
                .batch_execute("UPDATE p21b1_live.t SET v = id")
                .await
                .unwrap();
            let first = reader
                .load_view(&table, &ask(Target::Keyset(Seek::First), &by_v, 3))
                .await
                .unwrap();
            assert_eq!(ids(&first), [5, 10, 20]);
            owner
                .batch_execute(
                    "UPDATE p21b1_live.t SET v = 1 WHERE id = 30;
                 UPDATE p21b1_live.t SET v = 1000 WHERE id = 10;",
                )
                .await
                .unwrap();
            let mut seen = ids(&first);
            let mut page = first;
            while keyset(&page).after {
                let next = Seek::After(cursor(&keyset(&page).last));
                page = reader
                    .load_view(&table, &ask(Target::Keyset(next), &by_v, 3))
                    .await
                    .unwrap();
                seen.extend(ids(&page));
            }
            assert!(
                !seen.contains(&30),
                "the row moved behind the cursor is skipped"
            );
            assert_eq!(
                seen.iter().filter(|&&id| id == 10).count(),
                2,
                "the row moved ahead is seen twice"
            );

            // A cursor from another connection, as after a reconnect or a role
            // change, or another ordering: the view starts again.
            let other = connect().await;
            let mine = read(Seek::First).await.unwrap();
            let foreign = other
                .reader
                .load_view(
                    &table,
                    &ask(
                        Target::Keyset(Seek::After(cursor(&keyset(&mine).last))),
                        &view,
                        5,
                    ),
                )
                .await
                .unwrap();
            assert_eq!(foreign.reset, Some(Reset::ViewChanged));
            assert_eq!(keyset(&foreign).landed, Landed::First);
            let reordered = reader
                .load_view(
                    &table,
                    &ask(
                        Target::Keyset(Seek::After(cursor(&keyset(&mine).last))),
                        &by_v,
                        5,
                    ),
                )
                .await
                .unwrap();
            assert_eq!(reordered.reset, Some(Reset::ViewChanged));

            // A column added: the metadata changed, so the cursor is not used.
            let mine = read(Seek::First).await.unwrap();
            owner
                .batch_execute("ALTER TABLE p21b1_live.t ADD COLUMN extra text")
                .await
                .unwrap();
            let after_alter = read(Seek::After(cursor(&keyset(&mine).last)))
                .await
                .unwrap();
            assert_eq!(after_alter.reset, Some(Reset::ViewChanged));
            assert_eq!(ids(&after_alter)[0], 5);
            assert_eq!(after_alter.column_count(), 3);

            // The primary key changed to (v, id): reset, now in the new key order.
            let mine = read(Seek::First).await.unwrap();
            owner
                .batch_execute(
                    "ALTER TABLE p21b1_live.t DROP CONSTRAINT t_pkey;
                 ALTER TABLE p21b1_live.t ADD PRIMARY KEY (v, id);",
                )
                .await
                .unwrap();
            let rekeyed = read(Seek::After(cursor(&keyset(&mine).last)))
                .await
                .unwrap();
            assert_eq!(rekeyed.reset, Some(Reset::ViewChanged));
            assert_eq!(keys_of(&rekeyed)[0], ["1", "30"], "the new key's order");
            // ... and dropped: the OFFSET preview, with the reason.
            let mine = read(Seek::First).await.unwrap();
            owner
                .batch_execute("ALTER TABLE p21b1_live.t DROP CONSTRAINT t_pkey")
                .await
                .unwrap();
            let keyless = read(Seek::After(cursor(&keyset(&mine).last)))
                .await
                .unwrap();
            assert!(keyless.keyset.is_none());
            assert_eq!(
                keyless.reset,
                Some(Reset::Fallback(Ineligible::Identity(
                    ReadOnlyReason::NoPrimaryKey
                )))
            );
            owner
                .batch_execute("ALTER TABLE p21b1_live.t ADD PRIMARY KEY (id)")
                .await
                .unwrap();

            // Permissions: only some columns granted (no xmin) falls back; no
            // SELECT at all fails the read without ending the session.
            let mine = read(Seek::First).await.unwrap();
            owner
                .batch_execute(
                    "REVOKE SELECT ON p21b1_live.t FROM rustbase_reader;
                 GRANT SELECT (id, v) ON p21b1_live.t TO rustbase_reader;",
                )
                .await
                .unwrap();
            let narrowed = read(Seek::After(cursor(&keyset(&mine).last)))
                .await
                .unwrap();
            assert_eq!(
                narrowed.reset,
                Some(Reset::Fallback(Ineligible::Identity(
                    ReadOnlyReason::VersionNotReadable
                )))
            );
            owner
                .batch_execute("REVOKE SELECT ON p21b1_live.t FROM rustbase_reader")
                .await
                .unwrap();
            let refused = read(Seek::After(cursor(&keyset(&mine).last)))
                .await
                .err()
                .expect("the read fails");
            assert_eq!(refused.kind, ReadKind::Rejected, "{}", refused.message);
            assert!(!refused.reconnect);
            owner
                .batch_execute("GRANT SELECT ON p21b1_live.t TO rustbase_reader")
                .await
                .unwrap();

            // Renamed, or replaced under its name: never read as the original.
            let mine = read(Seek::First).await.unwrap();
            owner
                .batch_execute(
                    "ALTER TABLE p21b1_live.t RENAME TO gone;
                 CREATE TABLE p21b1_live.t (id int PRIMARY KEY, v int, extra text);
                 INSERT INTO p21b1_live.t VALUES (1, 1, 'replacement');
                 GRANT SELECT ON p21b1_live.t TO rustbase_reader;",
                )
                .await
                .unwrap();
            let replaced = read(Seek::After(cursor(&keyset(&mine).last)))
                .await
                .err()
                .expect("the read fails");
            assert_eq!(replaced.kind, ReadKind::Rejected);
            assert!(
                replaced.message.contains("renamed, moved or replaced"),
                "{}",
                replaced.message
            );
            let first = read(Seek::First).await.err().expect("the read fails");
            assert!(first.message.contains("renamed, moved or replaced"));
        }))
    });
}

/// Runs `test` on a thread with a 32 MiB stack, and fails as it fails.
pub(super) fn on_a_large_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

/// The plans PostgreSQL makes for the app's own keyset statements: an index
/// condition on the cursor, never a scan of the rows before it. The OFFSET
/// statement at the same depth reads every row it skips.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn keyset_plans_start_at_the_cursor() {
    runtime().unwrap().block_on(Box::pin(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "CREATE SCHEMA p21b1_plans;
                 GRANT USAGE ON SCHEMA p21b1_plans TO rustbase_reader;
                 CREATE TABLE p21b1_plans.one (id bigint PRIMARY KEY, note text);
                 INSERT INTO p21b1_plans.one SELECT i, 'n' || i FROM generate_series(1, 50000) AS i;
                 CREATE TABLE p21b1_plans.two (a int, b int, note text, PRIMARY KEY (a, b));
                 INSERT INTO p21b1_plans.two
                 SELECT i / 50, i % 50, 'n' FROM generate_series(0, 49999) AS i;
                 CREATE TABLE p21b1_plans.grouped (id int PRIMARY KEY, grp int NOT NULL, note text);
                 INSERT INTO p21b1_plans.grouped
                 SELECT i, i % 10, 'n' FROM generate_series(1, 50000) AS i;
                 CREATE INDEX ON p21b1_plans.grouped (grp, id);
                 CREATE INDEX ON p21b1_plans.grouped (grp DESC, id);
                 ANALYZE p21b1_plans.one, p21b1_plans.two, p21b1_plans.grouped;
                 GRANT SELECT ON ALL TABLES IN SCHEMA p21b1_plans TO rustbase_reader;",
            )
            .await
            .unwrap();
        let session = connect().await;
        let reader = &session.reader;
        let grp = attnum(&owner, "p21b1_plans.grouped", "grp").await;
        let duplicates = ViewRequest {
            ordering: SortOrder::by([SortKey::ascending(grp)]),
            ..ViewRequest::default()
        };
        let mixed = ViewRequest {
            ordering: SortOrder::by([SortKey::descending(grp)]),
            ..ViewRequest::default()
        };
        let mut expanded = mixed.clone();
        expanded.faults.strategy = Some(keyset::Strategy::Single);
        // Rows a read may touch: a page and its look-ahead, both ways. The
        // mixed-direction ordering cannot be one index range. Read as one
        // expanded predicate (P2.1b.1), its leading bound starts the scan at
        // the cursor's group, so it may also read the rest of that group
        // (5,000 rows here), however deep the cursor. Read as two branches
        // (P2.1c.1's union: the rest of the group, then the groups after it,
        // each in index order under the page's limit), it reads at most a
        // page and its look-ahead per branch.
        for (name, label, view, bound) in [
            ("one", "id", ViewRequest::default(), 2 * 101 + 50),
            ("two", "a, b", ViewRequest::default(), 2 * 101 + 50),
            ("grouped", "grp ASC, id", duplicates, 2 * 101 + 50),
            ("grouped", "grp DESC, id", mixed, 2 * 101 + 50),
            (
                "grouped",
                "grp DESC, id (expanded)",
                expanded,
                5_000 + 2 * 101 + 50,
            ),
        ] {
            let table = table_in(&session, "p21b1_plans", name);
            // Deep into the table: 40,000 rows in, by key.
            let deep = reader.load_page(&table, 0).await.unwrap();
            let meta = deep.meta.clone();
            let spec = Arc::new(ViewSpec::resolve(reader.id, &meta, &view).unwrap());
            let offset = owner
                .query_one(
                    &format!(
                        "SELECT {} FROM p21b1_plans.{name} ORDER BY {} OFFSET 40000 LIMIT 1",
                        match name {
                            "two" => "ARRAY[a::text, b::text]",
                            "grouped" => "ARRAY[grp::text, id::text]",
                            _ => "ARRAY[id::text]",
                        },
                        label.trim_end_matches(" (expanded)")
                    ),
                    &[],
                )
                .await
                .unwrap()
                .get::<_, Vec<String>>(0);
            let types: Vec<u32> = spec
                .sort_columns()
                .iter()
                .map(|&column| meta.columns[column].type_oid)
                .collect();
            let values = CursorValues::forged(
                offset
                    .iter()
                    .zip(&types)
                    .map(|(text, &oid)| Some(TypedText::forged(oid, text)))
                    .collect(),
            );
            let probe = reader
                .load_view(
                    &table,
                    &PageAsk::new(Target::Keyset(Seek::First), view.clone()),
                )
                .await
                .unwrap();
            let at = cursor(&keyset(&probe).first).forged(values);
            for seek in [Seek::After(at.clone()), Seek::Before(at.clone())] {
                let query = keyset::page_query(&spec, &seek);
                let (declare, _) =
                    meta.keyset_select(&spec.sort_columns(), &query.branches, &query.order, 101, 0);
                let select = declare
                    .split_once(" CURSOR FOR ")
                    .expect("a DECLARE")
                    .1
                    .to_owned();
                let plan = explain(&owner, &select, &query.params()).await;
                let text = plan.to_string();
                assert!(text.contains("Index Cond"), "{label} {seek:?}: {text}");
                assert!(!text.contains("Seq Scan"), "{label}: {text}");
                let scanned = rows_read(&plan);
                assert!(
                    scanned <= bound,
                    "{label} {seek:?} read {scanned} rows: {text}"
                );
            }
            // OFFSET at the same depth reads every row it skips.
            let plan = explain(&owner, &meta.select(101, 40_000), &[]).await;
            assert!(
                rows_read(&plan) > 40_000,
                "{label}: OFFSET skipped cheaply?"
            );
        }
    }));
}

/// `EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)` of `sql` with `params`, run as
/// the owner under the pinned settings.
pub(super) async fn explain(
    owner: &Client,
    sql: &str,
    params: &[(&(dyn ToSql + Sync), Type)],
) -> serde_json::Value {
    owner
        .batch_execute(&format!("{BEGIN}; {PINNED_SETTINGS}"))
        .await
        .unwrap();
    let rows = owner
        .query_typed(
            &format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {sql}"),
            params,
        )
        .await;
    owner.batch_execute("COMMIT").await.unwrap();
    let Json(text) = rows.unwrap()[0].get(0);
    serde_json::from_str(&text).unwrap()
}

/// A `json` value's text: its binary form is the text itself.
pub(super) struct Json(String);

impl<'a> tokio_postgres::types::FromSql<'a> for Json {
    fn from_sql(_: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self(std::str::from_utf8(raw)?.to_owned()))
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::JSON
    }
}

/// Rows every scan node of `plan` produced or removed by a filter: the work
/// done on the table, whatever was returned.
pub(super) fn rows_read(plan: &serde_json::Value) -> u64 {
    fn walk(node: &serde_json::Value) -> u64 {
        let own = match node["Node Type"].as_str() {
            Some(kind) if kind.contains("Scan") => {
                node["Actual Rows"].as_u64().unwrap_or(0)
                    + node["Rows Removed by Filter"].as_u64().unwrap_or(0)
            }
            _ => 0,
        };
        own + node["Plans"]
            .as_array()
            .map_or(0, |plans| plans.iter().map(walk).sum())
    }
    walk(&plan[0]["Plan"])
}
