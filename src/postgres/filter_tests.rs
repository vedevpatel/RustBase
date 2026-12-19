//! Filtering and sorting against a real server (P2.1c.1).
//!
//! Each test makes its own schema in `rustbase_schema`, as its owner, and
//! reads it as `rustbase_reader` through the app's own read path. The
//! oracle is PostgreSQL's complete `WHERE … ORDER BY …` of the same table,
//! written here by hand as SQL text, independently of the engine: travelling
//! the filtered view one page at a time, forward from First and backward
//! from Last, must give exactly that list, every row once. Each mistake the
//! engine guards against has a negative control that shows the oracle would
//! catch it.

use super::keyset_tests::{
    attnum, connect, explain, keys_of, keyset, on_a_large_stack, rows_read, table_in, travel,
};
use super::tests::owner;
use super::*;
use crate::postgres::filter::{ColumnRef, Condition, Expr, Filter, Operator};
use crate::postgres::keyset::{Faults, Ordering as SortOrder, SortKey, Strategy, Target};

const SCHEMA: &str = "
    CREATE SCHEMA p21c1_filter;
    GRANT USAGE ON SCHEMA p21c1_filter TO rustbase_reader;
    CREATE TYPE p21c1_filter.mood AS ENUM ('sad', 'ok', 'happy');
    CREATE DOMAIN p21c1_filter.positive AS numeric CHECK (VALUE > 0);
    -- A composite key, and a column of each kind a filter treats apart, with
    -- NULLs, duplicates, empty text, the text 'NULL', wildcards and Unicode.
    CREATE TABLE p21c1_filter.typed (
        region text NOT NULL, seq int NOT NULL,
        uid uuid, n int, amount numeric, flag boolean, day date, at timestamp,
        atz timestamptz, span interval, label text, code char(4),
        mood p21c1_filter.mood, price p21c1_filter.positive, tags int[], doc jsonb,
        \"Mixed \"\"Case\"\" col\" text,
        PRIMARY KEY (region, seq));
    INSERT INTO p21c1_filter.typed
    SELECT (ARRAY['north', 'south', 'ünïcode', ''])[i % 4 + 1], i,
           CASE WHEN i % 9 = 0 THEN NULL ELSE md5(i::text)::uuid END,
           CASE WHEN i % 7 = 0 THEN NULL ELSE i % 10 END,
           (CASE i % 6 WHEN 0 THEN NULL WHEN 1 THEN '123456789012345678901234567890.123456789'
                       WHEN 2 THEN '123456789012345678901234567890.123456788'
                       WHEN 3 THEN '-1.10' WHEN 4 THEN '-1.1' ELSE 'NaN' END)::numeric,
           CASE i % 3 WHEN 0 THEN NULL WHEN 1 THEN true ELSE false END,
           date '2024-02-28' + i % 5,
           timestamp '2024-02-29 12:00' + i * interval '37 minutes',
           CASE WHEN i % 8 = 0 THEN NULL
                ELSE timestamptz '2024-02-29 12:00:00+05:30' + i * interval '1 hour' END,
           CASE WHEN i % 11 = 0 THEN NULL ELSE (i % 4) * interval '1 day 2 hours' END,
           CASE i % 8 WHEN 0 THEN NULL WHEN 1 THEN '' WHEN 2 THEN 'NULL' WHEN 3 THEN '50% off'
                      WHEN 4 THEN 'a_b' WHEN 5 THEN 'back\\slash'
                      WHEN 6 THEN 'Ünïcode 🦀 ' || i ELSE 'plain ' || (i % 3) END,
           (CASE i % 5 WHEN 0 THEN NULL WHEN 1 THEN 'ab' WHEN 2 THEN 'ab  ' WHEN 3 THEN ''
                       ELSE 'abcd' END)::char(4),
           (ARRAY['sad', 'ok', 'happy', NULL])[i % 4 + 1]::p21c1_filter.mood,
           CASE WHEN i % 5 = 0 THEN NULL ELSE i % 7 + 1 END,
           CASE i % 5 WHEN 0 THEN NULL WHEN 1 THEN '{}' ELSE ARRAY[i % 3, i % 4] END,
           CASE WHEN i % 4 = 0 THEN NULL
                ELSE jsonb_build_object('k', i % 3, 'tags', jsonb_build_array(i % 2)) END,
           CASE WHEN i % 2 = 0 THEN 'even' ELSE 'odd' END
    FROM generate_series(1, 120) AS i;
    ANALYZE p21c1_filter.typed;
    GRANT SELECT ON ALL TABLES IN SCHEMA p21c1_filter TO rustbase_reader;
";

/// The oracle key of `typed`: its primary key's text, in key order.
const KEY: &str = "region::text, seq::text";

/// Every row's key in `table`, `where` and `order`, as the owner sees them,
/// under the pinned settings the app reads with.
pub(super) async fn oracle(
    owner: &Client,
    table: &str,
    key: &str,
    filter: &str,
    order: &str,
) -> Vec<Vec<String>> {
    owner
        .batch_execute(&format!("{BEGIN}; {PINNED_SETTINGS}"))
        .await
        .unwrap();
    let rows = owner
        .query(
            &format!("SELECT ARRAY[{key}]::text[] FROM {table} WHERE {filter} ORDER BY {order}"),
            &[],
        )
        .await;
    owner.batch_execute("COMMIT").await.unwrap();
    rows.unwrap_or_else(|error| panic!("oracle {filter} / {order}: {error}"))
        .iter()
        .map(|row| row.get(0))
        .collect()
}

/// Column `name` of `meta`, as a filter names it.
fn col(meta: &TableMeta, name: &str) -> ColumnRef {
    let index = meta
        .columns
        .iter()
        .position(|column| column.name == name)
        .unwrap_or_else(|| panic!("no column {name}"));
    ColumnRef::of(meta, index)
}

fn is(meta: &TableMeta, name: &str, operator: Operator, value: &str) -> Expr {
    Expr::Condition(Condition::value(col(meta, name), operator, value))
}

fn unary(meta: &TableMeta, name: &str, operator: Operator) -> Expr {
    Expr::Condition(Condition::unary(col(meta, name), operator))
}

fn list(meta: &TableMeta, name: &str, operator: Operator, values: &[&str]) -> Expr {
    Expr::Condition(Condition::list(
        col(meta, name),
        operator,
        values.iter().copied(),
    ))
}

/// The view ordered by `ordering`, filtered by `filter`, read with
/// `strategy` (`None`: the engine's own choice).
fn view(ordering: &SortOrder, filter: Option<&Expr>, strategy: Option<Strategy>) -> ViewRequest {
    let mut view = ViewRequest::new(
        ordering.clone(),
        filter.map(|expr| Filter::new(expr.clone()).expect("a valid filter")),
    );
    view.faults.strategy = strategy;
    view
}

/// Travels `view` of `table` forward and backward at each page size, and
/// requires exactly the oracle's rows, each once.
pub(super) async fn check(
    reader: &ReadConnection,
    table: &TableRef,
    view: &ViewRequest,
    expected: &[Vec<String>],
    sizes: &[usize],
    what: &str,
) {
    for &rows in sizes {
        let limit = expected.len() / rows + 3;
        for backward in [false, true] {
            let travelled = travel(reader, table, view, rows, backward, limit).await;
            assert_eq!(
                travelled.as_deref(),
                Ok(expected),
                "{what}, {} by {rows}",
                if backward { "backward" } else { "forward" }
            );
        }
    }
}

/// The filters of the type matrix: each with the oracle's WHERE, written by
/// hand.
fn filter_cases(meta: &TableMeta, uid: &str) -> Vec<(&'static str, Expr, String)> {
    use Operator::*;
    let cases: Vec<(&'static str, Expr, &str)> = vec![
        (
            "uuid =",
            is(meta, "uid", Equal, uid),
            "uid = md5('5')::uuid",
        ),
        ("uuid is null", unary(meta, "uid", IsNull), "uid IS NULL"),
        ("int in", list(meta, "n", In, &["1", "3"]), "n IN (1, 3)"),
        (
            "int not in excludes NULL",
            list(meta, "n", NotIn, &["1", "3"]),
            "n NOT IN (1, 3)",
        ),
        ("int <>", is(meta, "n", NotEqual, "4"), "n <> 4"),
        (
            "numeric, every digit",
            is(
                meta,
                "amount",
                Equal,
                "123456789012345678901234567890.123456789",
            ),
            "amount = '123456789012345678901234567890.123456789'::numeric",
        ),
        (
            "numeric equality ignores scale",
            is(meta, "amount", Equal, "-1.1"),
            "amount = -1.1",
        ),
        (
            "numeric NaN sorts last",
            is(meta, "amount", Greater, "0"),
            "amount > 0",
        ),
        ("boolean", is(meta, "flag", Equal, "true"), "flag"),
        (
            "boolean <>",
            is(meta, "flag", NotEqual, "t"),
            "flag <> true",
        ),
        (
            "date >=",
            is(meta, "day", GreaterOrEqual, "2024-03-01"),
            "day >= date '2024-03-01'",
        ),
        (
            "timestamp <",
            is(meta, "at", Less, "2024-03-01 00:00"),
            "at < timestamp '2024-03-01 00:00'",
        ),
        (
            "timestamptz in another zone",
            is(meta, "atz", GreaterOrEqual, "2024-03-02 05:30:00+05:30"),
            "atz >= timestamptz '2024-03-02 00:00:00+00'",
        ),
        (
            "interval =",
            is(meta, "span", Equal, "1 day 2 hours"),
            "span = interval '26 hours'",
        ),
        (
            "interval >",
            is(meta, "span", Greater, "1 day"),
            "span > interval '1 day'",
        ),
        ("empty text", is(meta, "label", Equal, ""), "label = ''"),
        (
            "the text NULL",
            is(meta, "label", Equal, "NULL"),
            "label = 'NULL'",
        ),
        (
            "text is null",
            unary(meta, "label", IsNull),
            "label IS NULL",
        ),
        (
            "contains a literal %",
            is(meta, "label", Contains { ignore_case: false }, "%"),
            "strpos(label, '%') > 0",
        ),
        (
            "starts with a literal _",
            is(meta, "label", StartsWith { ignore_case: false }, "a_"),
            "left(label, 2) = 'a_'",
        ),
        (
            "ends with a backslash",
            is(meta, "label", EndsWith { ignore_case: false }, "\\slash"),
            "right(label, 6) = '\\slash'",
        ),
        (
            "contains, ignoring case",
            is(meta, "label", Contains { ignore_case: true }, "PLAIN"),
            "label ILIKE '%plain%'",
        ),
        (
            "unicode contains",
            is(meta, "label", Contains { ignore_case: false }, "🦀"),
            "strpos(label, '🦀') > 0",
        ),
        (
            "like pattern as typed",
            is(meta, "label", Like, "plain _"),
            "label LIKE 'plain _'",
        ),
        (
            "ilike",
            is(meta, "label", ILike, "%COD%"),
            "label ILIKE '%cod%'",
        ),
        (
            "char(n) =",
            is(meta, "code", Equal, "ab"),
            "code = 'ab'::char(4)",
        ),
        (
            "char(n) like",
            is(meta, "code", Like, "ab%"),
            "code LIKE 'ab%'",
        ),
        ("enum =", is(meta, "mood", Equal, "ok"), "mood = 'ok'"),
        (
            "enum order",
            is(meta, "mood", Greater, "sad"),
            "mood > 'sad'",
        ),
        (
            "enum in",
            list(meta, "mood", In, &["sad", "happy"]),
            "mood IN ('sad', 'happy')",
        ),
        (
            "domain value outside its check",
            is(meta, "price", Greater, "-5"),
            "price > -5",
        ),
        (
            "array @>",
            is(meta, "tags", ContainsAll, "{1}"),
            "tags @> '{1}'",
        ),
        (
            "jsonb @>",
            is(meta, "doc", ContainsAll, "{\"k\": 1}"),
            "doc @> '{\"k\": 1}'",
        ),
        (
            "jsonb =",
            is(meta, "doc", Equal, "{\"tags\": [0], \"k\": 2}"),
            "doc = '{\"k\": 2, \"tags\": [0]}'",
        ),
        (
            "quoted identifier",
            is(meta, "Mixed \"Case\" col", Equal, "even"),
            "\"Mixed \"\"Case\"\" col\" = 'even'",
        ),
        (
            "nested AND of ORs",
            Expr::all([
                Expr::any([is(meta, "n", Equal, "1"), is(meta, "n", Equal, "2")]),
                Expr::any([unary(meta, "flag", IsNotNull), is(meta, "label", Equal, "")]),
            ]),
            "(n = 1 OR n = 2) AND (flag IS NOT NULL OR label = '')",
        ),
        (
            "the same conditions grouped otherwise",
            Expr::any([
                is(meta, "n", Equal, "1"),
                Expr::all([is(meta, "n", Equal, "2"), unary(meta, "flag", IsNotNull)]),
                is(meta, "label", Equal, ""),
            ]),
            "n = 1 OR (n = 2 AND flag IS NOT NULL) OR label = ''",
        ),
        ("no rows", is(meta, "n", Equal, "99"), "n = 99"),
        (
            "one row",
            Expr::all([
                is(meta, "region", Equal, "north"),
                is(meta, "seq", Equal, "4"),
            ]),
            "region = 'north' AND seq = 4",
        ),
    ];
    cases
        .into_iter()
        .map(|(name, expr, sql)| (name, expr, sql.to_owned()))
        .collect()
}

/// Each filter of the type matrix, travelled in key order and in a mixed,
/// NULL-placing order, at page sizes that make partial and single-row
/// pages, equals the oracle.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn filters_match_the_where_oracle() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            owner.batch_execute(SCHEMA).await.unwrap();
            let uid: String = owner
                .query_one("SELECT md5('5')::uuid::text", &[])
                .await
                .unwrap()
                .get(0);
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c1_filter", "typed");
            let meta = reader.load_page(&table, 0).await.unwrap().meta.clone();
            let mood = attnum(&owner, "p21c1_filter.typed", "mood").await;
            let n = attnum(&owner, "p21c1_filter.typed", "n").await;
            let sorted = SortOrder::by([
                SortKey::descending(mood).nulls_first(false),
                SortKey::ascending(n).nulls_first(true),
            ]);
            let orders = [
                (SortOrder::default(), "region, seq"),
                (
                    sorted,
                    "mood DESC NULLS LAST, n ASC NULLS FIRST, region, seq",
                ),
            ];
            let mut empty = 0;
            for (name, expr, sql) in filter_cases(&meta, &uid) {
                for (ordering, order) in &orders {
                    let expected = oracle(&owner, "p21c1_filter.typed", KEY, &sql, order).await;
                    if expected.is_empty() {
                        empty += 1;
                    }
                    let view = view(ordering, Some(&expr), None);
                    check(reader, &table, &view, &expected, &[3, 200], name).await;
                }
            }
            assert_eq!(empty, 2, "only the no-rows case is empty, in both orders");
        }));
    });
}

/// Orderings over duplicate-heavy, nullable columns, with explicit NULL
/// placements and mixed directions, filtered and not, travelled with the
/// single predicate and with the union: both equal the oracle.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn sorts_match_the_order_by_oracle_with_either_strategy() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE SCHEMA p21c1_sort;
                     GRANT USAGE ON SCHEMA p21c1_sort TO rustbase_reader;
                     CREATE TABLE p21c1_sort.dup (
                         a int, b int, g int, label text, flag boolean NOT NULL,
                         PRIMARY KEY (a, b));
                     INSERT INTO p21c1_sort.dup
                     SELECT i / 7, i % 7,
                            CASE WHEN i % 5 = 0 THEN NULL ELSE i % 3 END,
                            CASE WHEN i % 4 = 0 THEN NULL ELSE 'L' || (i % 2) END,
                            i % 2 = 0
                     FROM generate_series(1, 90) AS i;
                     GRANT SELECT ON p21c1_sort.dup TO rustbase_reader;",
                )
                .await
                .unwrap();
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c1_sort", "dup");
            let meta = reader.load_page(&table, 0).await.unwrap().meta.clone();
            let at = |name: &str| {
                meta.columns[meta.columns.iter().position(|c| c.name == name).unwrap()].attnum
            };
            let (g, label, flag, b) = (at("g"), at("label"), at("flag"), at("b"));
            let orders: Vec<(SortOrder, &str)> = vec![
                (
                    SortOrder::by([SortKey::ascending(g)]),
                    "g ASC NULLS LAST, a, b",
                ),
                (
                    SortOrder::by([SortKey::descending(g)]),
                    "g DESC NULLS FIRST, a, b",
                ),
                (
                    SortOrder::by([SortKey::ascending(g).nulls_first(true)]),
                    "g ASC NULLS FIRST, a, b",
                ),
                (
                    SortOrder::by([SortKey::descending(g).nulls_first(false)]),
                    "g DESC NULLS LAST, a, b",
                ),
                (
                    SortOrder::by([
                        SortKey::descending(flag),
                        SortKey::ascending(label).nulls_first(true),
                        SortKey::descending(b),
                    ]),
                    "flag DESC, label ASC NULLS FIRST, b DESC, a",
                ),
                (
                    SortOrder::by([SortKey::descending(label), SortKey::ascending(g)]),
                    "label DESC NULLS FIRST, g ASC NULLS LAST, a, b",
                ),
                // The key itself, descending: a tie-breaker already in the
                // ordering is not repeated.
                (
                    SortOrder::by([SortKey::descending(at("a")), SortKey::descending(b)]),
                    "a DESC, b DESC",
                ),
            ];
            let filters: Vec<(Option<Expr>, &str)> = vec![
                (None, "true"),
                (
                    Some(Expr::any([
                        is(&meta, "g", Operator::Equal, "1"),
                        unary(&meta, "label", Operator::IsNull),
                    ])),
                    "g = 1 OR label IS NULL",
                ),
            ];
            for (ordering, order) in &orders {
                for (filter, sql) in &filters {
                    let expected =
                        oracle(&owner, "p21c1_sort.dup", "a::text, b::text", sql, order).await;
                    for strategy in [None, Some(Strategy::Single), Some(Strategy::Union)] {
                        let view = view(ordering, filter.as_ref(), strategy);
                        let what = format!("{order} where {sql}, {strategy:?}");
                        check(reader, &table, &view, &expected, &[1, 7, 400], &what).await;
                    }
                }
            }
        }));
    });
}

/// Each safeguard, switched off, makes the oracle comparison fail: the
/// filter left out of cursor reads, groups written without parentheses,
/// cursor parameters numbered over the filter's, NULLs placed by default,
/// and no tie-breaker over duplicates.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn filter_negative_controls_fail_the_oracle() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE SCHEMA p21c1_negative;
                     GRANT USAGE ON SCHEMA p21c1_negative TO rustbase_reader;
                     CREATE TABLE p21c1_negative.t (id int PRIMARY KEY, g int, n int);
                     INSERT INTO p21c1_negative.t
                     SELECT i, CASE WHEN i % 5 = 0 THEN NULL ELSE i % 3 END, i % 4
                     FROM generate_series(1, 60) AS i;
                     GRANT SELECT ON p21c1_negative.t TO rustbase_reader;",
                )
                .await
                .unwrap();
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c1_negative", "t");
            let meta = reader.load_page(&table, 0).await.unwrap().meta.clone();
            let g = meta.columns[1].attnum;
            let grouped = Expr::all([
                is(&meta, "n", Operator::Equal, "1"),
                Expr::any([
                    is(&meta, "g", Operator::Equal, "2"),
                    unary(&meta, "g", Operator::IsNull),
                ]),
            ]);
            let sql = "n = 1 AND (g = 2 OR g IS NULL)";
            let ordering = SortOrder::by([SortKey::descending(g).nulls_first(false)]);
            let order = "g DESC NULLS LAST, id";
            let expected = oracle(&owner, "p21c1_negative.t", "id::text", sql, order).await;
            let good = view(&ordering, Some(&grouped), None);
            // Every page size: the same view travels correctly.
            check(reader, &table, &good, &expected, &[2, 3], "control").await;
            let faults: [(&str, Faults); 5] = [
                (
                    "unfiltered seek",
                    Faults {
                        unfiltered_seek: true,
                        ..Faults::default()
                    },
                ),
                (
                    "ungrouped filter",
                    Faults {
                        ungrouped_filter: true,
                        ..Faults::default()
                    },
                ),
                (
                    "cursor parameters from $1",
                    Faults {
                        cursor_params_from_one: true,
                        ..Faults::default()
                    },
                ),
                (
                    "default NULL placement",
                    Faults {
                        default_nulls: true,
                        ..Faults::default()
                    },
                ),
                (
                    "no tie-breaker",
                    Faults {
                        no_tie_breaker: true,
                        ..Faults::default()
                    },
                ),
            ];
            for (what, faults) in faults {
                let mut broken = good.clone();
                broken.faults = faults;
                let mut caught = false;
                for rows in [2, 3] {
                    for backward in [false, true] {
                        let travelled =
                            travel(reader, &table, &broken, rows, backward, expected.len() + 3)
                                .await;
                        caught |= travelled.as_deref() != Ok(&expected[..]);
                    }
                }
                assert!(caught, "{what}: the oracle did not notice");
            }
        }));
    });
}

/// Round trips, counted in flights: a cold filtered open takes two (the
/// metadata, then the rows), applying a filter or a sort to a table whose
/// metadata the session has takes one, and so does every filtered step.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn filtered_reads_take_one_flight_when_warm() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE SCHEMA p21c1_flights;
                     GRANT USAGE ON SCHEMA p21c1_flights TO rustbase_reader;
                     CREATE TABLE p21c1_flights.t (id int PRIMARY KEY, g int NOT NULL, label text);
                     INSERT INTO p21c1_flights.t SELECT i, i % 4, 'l' || i FROM generate_series(1, 900) AS i;
                     GRANT SELECT ON p21c1_flights.t TO rustbase_reader;",
                )
                .await
                .unwrap();
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c1_flights", "t");
            // Cold: the session has never read the table. The filter is made
            // from the catalog's column identity, as a builder would.
            let g = attnum(&owner, "p21c1_flights.t", "g").await;
            let filter = Filter::condition(Condition::value(
                ColumnRef { attnum: g, type_oid: 23 },
                Operator::Equal,
                "2",
            ))
            .unwrap();
            let filtered = ViewRequest::new(SortOrder::default(), Some(filter));
            let cold = reader
                .load_view(&table, &PageAsk::new(Target::Open, filtered.clone()))
                .await
                .unwrap();
            assert_eq!(cold.flights, 2, "cold filtered open");
            assert_eq!(cold.row_count(), cold.limit);
            // Warm: a sort on another view, and the filter again.
            let sorted = ViewRequest::new(SortOrder::by([SortKey::descending(g)]), None);
            for (what, view) in [("warm sort", &sorted), ("warm filter", &filtered)] {
                let page = reader
                    .load_view(&table, &PageAsk::new(Target::Open, view.clone()))
                    .await
                    .unwrap();
                assert_eq!(page.flights, 1, "{what}");
            }
            // Next, Previous, Refresh, First and Last of the filtered view.
            let mut paging = crate::postgres::browser::paging::Paging::after_read(None, &cold);
            let mut page = cold;
            for step in [Step::Next, Step::Next, Step::Previous, Step::Refresh, Step::Last, Step::First] {
                let ask = paging.ask(step).unwrap_or_else(|| panic!("{step:?}"));
                assert_eq!(ask.view, filtered, "{step:?} keeps the view");
                let next = reader.load_view(&table, &ask).await.unwrap();
                assert_eq!(next.flights, 1, "{step:?}");
                assert!(next.reset.is_none(), "{step:?}");
                paging = crate::postgres::browser::paging::Paging::after_read(Some(&paging), &next);
                page = next;
            }
            let _ = page;
        }));
    });
}

use crate::postgres::browser::paging::Step;

/// What happens to a filtered or sorted view when the table changes under
/// it between reads: an unrelated change starts the view again from its
/// first page, still filtered; a filtered column dropped, retyped or no
/// longer readable refuses the view, saying which column and never a value;
/// SELECT revoked is the server's refusal, as for any read.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn filtered_views_follow_schema_and_permission_changes() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE SCHEMA p21c1_changes;
                     GRANT USAGE ON SCHEMA p21c1_changes TO rustbase_reader;
                     CREATE TABLE p21c1_changes.t (id int PRIMARY KEY, n int, secret text);
                     INSERT INTO p21c1_changes.t SELECT i, i % 3, 's' || i FROM generate_series(1, 30) AS i;
                     GRANT SELECT ON p21c1_changes.t TO rustbase_reader;",
                )
                .await
                .unwrap();
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c1_changes", "t");
            let meta = reader.load_page(&table, 0).await.unwrap().meta.clone();
            let n = meta.columns[1].attnum;
            let filtered = view(
                &SortOrder::by([SortKey::descending(n)]),
                Some(&is(&meta, "n", Operator::Equal, "1")),
                None,
            );
            let first = |rows| ask(Target::Keyset(Seek::First), &filtered, rows);
            let page = reader.load_view(&table, &first(4)).await.unwrap();
            assert_eq!(keys_of(&page), [["1"], ["4"], ["7"], ["10"]]);
            let next = || {
                let found = keyset(&page);
                ask(Target::Keyset(Seek::After(found.back.clone().unwrap().1)), &filtered, 4)
            };
            // An unrelated column: the cursor's metadata is gone, so the view
            // starts again, filtered.
            owner
                .batch_execute("ALTER TABLE p21c1_changes.t ADD COLUMN extra int")
                .await
                .unwrap();
            let again = reader.load_view(&table, &next()).await.unwrap();
            assert_eq!(again.reset, Some(Reset::ViewChanged));
            assert_eq!(keys_of(&again), [["1"], ["4"], ["7"], ["10"]]);
            assert_eq!(again.view, filtered);
            // The filtered column retyped: refused, before anything is read.
            owner
                .batch_execute("ALTER TABLE p21c1_changes.t ALTER COLUMN n TYPE bigint")
                .await
                .unwrap();
            let refused = reader.load_view(&table, &first(4)).await.err().unwrap();
            assert_eq!(refused.kind, ReadKind::InvalidView, "{}", refused.message);
            assert!(refused.message.contains("\"n\" changed type"), "{}", refused.message);
            // A column-level grant that leaves out the filtered column.
            owner
                .batch_execute(
                    "ALTER TABLE p21c1_changes.t ALTER COLUMN n TYPE int;
                     REVOKE SELECT ON p21c1_changes.t FROM rustbase_reader;
                     GRANT SELECT (id, secret) ON p21c1_changes.t TO rustbase_reader;",
                )
                .await
                .unwrap();
            let refused = reader.load_view(&table, &first(4)).await.err().unwrap();
            assert_eq!(refused.kind, ReadKind::InvalidView, "{}", refused.message);
            assert!(refused.message.contains("no longer"), "{}", refused.message);
            // The column back, then dropped.
            owner
                .batch_execute(
                    "GRANT SELECT ON p21c1_changes.t TO rustbase_reader;
                     ALTER TABLE p21c1_changes.t DROP COLUMN n;",
                )
                .await
                .unwrap();
            let refused = reader.load_view(&table, &first(4)).await.err().unwrap();
            assert_eq!(refused.kind, ReadKind::InvalidView);
            // SELECT revoked: the server refuses, as for any read.
            owner
                .batch_execute("REVOKE SELECT ON p21c1_changes.t FROM rustbase_reader")
                .await
                .unwrap();
            let unfiltered = ViewRequest::default();
            let refused = reader
                .load_view(&table, &ask(Target::Keyset(Seek::First), &unfiltered, 4))
                .await
                .err()
                .unwrap();
            assert_eq!(refused.kind, ReadKind::Rejected, "{}", refused.message);
        }));
    });
}

/// A request for `target` in `view`, `rows` rows a page.
fn ask(target: Target, view: &ViewRequest, rows: usize) -> PageAsk {
    PageAsk {
        rows: Some(rows),
        ..PageAsk::new(target, view.clone())
    }
}

/// Values are parsed by the server's input function for the column's type.
/// One it cannot read is refused as an invalid view with its SQLSTATE, and
/// the value is in no message; the session stays usable. SQL NULL, empty
/// text and the text `NULL` stay apart, and a domain's check does not apply
/// to a value searched for.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn filter_values_are_parsed_by_the_server_and_never_echoed() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE SCHEMA p21c1_values;
                     GRANT USAGE ON SCHEMA p21c1_values TO rustbase_reader;
                     CREATE TYPE p21c1_values.mood AS ENUM ('sad', 'ok');
                     CREATE DOMAIN p21c1_values.positive AS int CHECK (VALUE > 0);
                     CREATE TABLE p21c1_values.t (
                         id int PRIMARY KEY, n int, mood p21c1_values.mood,
                         p p21c1_values.positive, label text, amount numeric, at timestamptz);
                     INSERT INTO p21c1_values.t VALUES
                         (1, 1, 'sad', 1, NULL, 0.1, '2024-01-01 00:00:00+00'),
                         (2, 2, 'ok', 2, '', 0.10, NULL),
                         (3, NULL, NULL, NULL, 'NULL', 0.3, NULL);
                     GRANT SELECT ON p21c1_values.t TO rustbase_reader;",
                )
                .await
                .unwrap();
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c1_values", "t");
            let meta = reader.load_page(&table, 0).await.unwrap().meta.clone();
            let table = &table;
            let read = |expr: Expr| {
                let view = view(&SortOrder::default(), Some(&expr), None);
                async move {
                    reader
                        .load_view(table, &ask(Target::Keyset(Seek::First), &view, 10))
                        .await
                }
            };
            let secret = "secret-value-7f3a";
            for (column, value) in [
                ("n", format!("{secret} 1")),
                ("mood", secret.to_owned()),
                ("amount", secret.to_owned()),
                ("at", secret.to_owned()),
                ("n", "NULL".to_owned()),
                ("n", "99999999999".to_owned()),
            ] {
                let error = read(is(&meta, column, Operator::Equal, &value))
                    .await
                    .err()
                    .unwrap();
                assert_eq!(
                    error.kind,
                    ReadKind::InvalidView,
                    "{column}: {}",
                    error.message
                );
                assert!(error.message.contains("SQLSTATE 22"), "{}", error.message);
                assert!(
                    !error.message.contains(secret) && !error.message.contains("9999"),
                    "{}",
                    error.message
                );
            }
            // The session is fine.
            let ok = read(is(&meta, "n", Operator::Equal, "2")).await.unwrap();
            assert_eq!(keys_of(&ok), [["2"]]);
            // NULL, empty and "NULL" are three different filters.
            for (expr, expected) in [
                (
                    unary(&meta, "label", Operator::IsNull),
                    vec![vec!["1".to_owned()]],
                ),
                (
                    is(&meta, "label", Operator::Equal, ""),
                    vec![vec!["2".to_owned()]],
                ),
                (
                    is(&meta, "label", Operator::Equal, "NULL"),
                    vec![vec!["3".to_owned()]],
                ),
            ] {
                assert_eq!(keys_of(&read(expr).await.unwrap()), expected);
            }
            // Arbitrary precision: 0.1 = 0.10, and nothing rounds 0.3 to it.
            let tenth = read(is(
                &meta,
                "amount",
                Operator::Equal,
                "0.100000000000000000000001",
            ))
            .await
            .unwrap();
            assert_eq!(keys_of(&tenth).len(), 0, "a float would have matched");
            let tenth = read(is(&meta, "amount", Operator::Equal, "0.1"))
                .await
                .unwrap();
            assert_eq!(keys_of(&tenth), [["1"], ["2"]]);
            // A domain's check is not the value's: p > -5 is a fine search.
            let domain = read(is(&meta, "p", Operator::Greater, "-5")).await.unwrap();
            assert_eq!(keys_of(&domain), [["1"], ["2"]]);
            // An operator the type does not support is refused before
            // anything is sent.
            let error = read(is(&meta, "n", Operator::Like, "1%"))
                .await
                .err()
                .unwrap();
            assert_eq!(error.kind, ReadKind::InvalidView);
            assert!(
                error.message.contains("cannot be filtered"),
                "{}",
                error.message
            );
        }));
    });
}

/// Tables keyset cannot page keep the filter and the ordering asked for in
/// their OFFSET preview: a keyless table sorted and filtered (one page, not
/// stable without a key), an inheritance parent and a column-granted role (paged
/// by position in the view's order, the key as tie-breaker), and a table
/// whose row security hides rows (keyset, filtered within what the role
/// may see). A read by position in a view keyset pages is refused.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn fallback_and_row_security_keep_the_filter_and_order() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE SCHEMA p21c1_fallback;
                     GRANT USAGE ON SCHEMA p21c1_fallback TO rustbase_reader;
                     CREATE TABLE p21c1_fallback.keyless (v int, w text);
                     INSERT INTO p21c1_fallback.keyless SELECT i % 50, 'w' || (i % 3) FROM generate_series(1, 300) AS i;
                     CREATE TABLE p21c1_fallback.parent (k text PRIMARY KEY, g int);
                     CREATE TABLE p21c1_fallback.heir () INHERITS (p21c1_fallback.parent);
                     INSERT INTO p21c1_fallback.parent SELECT 'k' || lpad(i::text, 4, '0'), i % 3 FROM generate_series(1, 400) AS i;
                     CREATE TABLE p21c1_fallback.granted (id int PRIMARY KEY, g int, secret text);
                     INSERT INTO p21c1_fallback.granted SELECT i, i % 3, 's' FROM generate_series(1, 400) AS i;
                     CREATE TABLE p21c1_fallback.policed (id int PRIMARY KEY, g int);
                     INSERT INTO p21c1_fallback.policed SELECT i, i % 3 FROM generate_series(1, 200) AS i;
                     ALTER TABLE p21c1_fallback.policed ENABLE ROW LEVEL SECURITY;
                     CREATE POLICY even ON p21c1_fallback.policed FOR SELECT TO rustbase_reader USING (id % 2 = 0);
                     GRANT SELECT ON p21c1_fallback.keyless, p21c1_fallback.parent, p21c1_fallback.heir,
                                     p21c1_fallback.policed
                         TO rustbase_reader;
                     GRANT SELECT (id, g) ON p21c1_fallback.granted TO rustbase_reader;",
                )
                .await
                .unwrap();
            let session = connect().await;
            let reader = &session.reader;
            // Keyless: sorted and filtered, one page, not stable.
            let keyless = table_in(&session, "p21c1_fallback", "keyless");
            let meta = reader.load_page(&keyless, 0).await.unwrap().meta.clone();
            let v = meta.columns[0].attnum;
            let sorted = view(
                &SortOrder::by([SortKey::descending(v)]),
                Some(&is(&meta, "w", Operator::Equal, "w1")),
                None,
            );
            let page = reader
                .load_view(&keyless, &PageAsk::new(Target::Open, sorted.clone()))
                .await
                .unwrap();
            assert!(page.keyset.is_none() && !page.ordered && !page.has_more);
            let shown: Vec<String> = (0..page.row_count()).map(|row| page.cell(row, 0).raw().into_owned()).collect();
            let expected: Vec<String> = owner
                .query(
                    "SELECT k.v::text FROM p21c1_fallback.keyless AS k WHERE k.w = 'w1' \
                     ORDER BY k.v DESC LIMIT $1",
                    &[&(page.row_count() as i64)],
                )
                .await
                .unwrap()
                .iter()
                .map(|row| row.get(0))
                .collect();
            assert_eq!(shown, expected, "keyless, sorted and filtered");
            // An inheritance parent and column grants: paged by position in
            // the view's order, the key as tie-breaker, every row once.
            for (name, column) in [("parent", "g"), ("granted", "g")] {
                let table = table_in(&session, "p21c1_fallback", name);
                let meta = reader.load_page(&table, 0).await.unwrap().meta.clone();
                let g = meta.columns.iter().find(|c| c.name == column).unwrap().attnum;
                let view = view(
                    &SortOrder::by([SortKey::descending(g)]),
                    Some(&list(&meta, column, Operator::In, &["0", "2"])),
                    None,
                );
                let key = meta.columns[0].name.clone();
                let expected: Vec<String> = owner
                    .query(
                        &format!(
                            "SELECT t.{key}::text FROM p21c1_fallback.{name} AS t WHERE t.g IN (0, 2) \
                             ORDER BY t.g DESC, t.{key}"
                        ),
                        &[],
                    )
                    .await
                    .unwrap()
                    .iter()
                    .map(|row| row.get(0))
                    .collect();
                let mut seen: Vec<String> = Vec::new();
                let mut target = Target::Open;
                loop {
                    let page = reader.load_view(&table, &PageAsk::new(target, view.clone())).await.unwrap();
                    assert!(page.keyset.is_none() && page.ordered, "{name}");
                    assert_eq!(page.offset, seen.len(), "{name}");
                    seen.extend((0..page.row_count()).map(|row| page.cell(row, 0).raw().into_owned()));
                    if !page.has_more {
                        break;
                    }
                    target = Target::Offset(page.offset + page.limit);
                }
                assert_eq!(seen, expected, "{name}");
            }
            // Row security: what the role may see, filtered.
            let policed = table_in(&session, "p21c1_fallback", "policed");
            let meta = reader.load_page(&policed, 0).await.unwrap().meta.clone();
            let g = meta.columns[1].attnum;
            let filtered = view(
                &SortOrder::by([SortKey::descending(g)]),
                Some(&is(&meta, "g", Operator::NotEqual, "1")),
                None,
            );
            let expected = oracle(
                &owner,
                "p21c1_fallback.policed",
                "id::text",
                "g <> 1 AND id % 2 = 0",
                "g DESC, id",
            )
            .await;
            check(reader, &policed, &filtered, &expected, &[7, 100], "row security").await;
            // By position in a view keyset pages: refused, never moved.
            let refused = reader
                .load_view(&policed, &PageAsk::new(Target::Offset(100), filtered.clone()))
                .await
                .err()
                .unwrap();
            assert_eq!(refused.kind, ReadKind::Rejected);
        }));
    });
}

/// The plans of filtered and mixed-direction reads deep in a table with
/// duplicate-heavy, nullable sort columns: the union reads a bounded number
/// of rows at any depth where an index serves its order; the single
/// expanded predicate reads up to the cursor's whole group (mixed), or every
/// row before the cursor (a nullable leading column, which gets no bound).
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn union_seeks_are_bounded_at_depth() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE SCHEMA p21c1_plans;
                     GRANT USAGE ON SCHEMA p21c1_plans TO rustbase_reader;
                     CREATE TABLE p21c1_plans.t (id int PRIMARY KEY, grp int NOT NULL, maybe int, k int NOT NULL);
                     INSERT INTO p21c1_plans.t
                     SELECT i, i % 10, CASE WHEN i % 13 = 0 THEN NULL ELSE i % 10 END, i % 4
                     FROM generate_series(1, 50000) AS i;
                     CREATE INDEX ON p21c1_plans.t (grp DESC, id);
                     CREATE INDEX ON p21c1_plans.t (maybe, id);
                     CREATE INDEX ON p21c1_plans.t (k, grp DESC, id);
                     ANALYZE p21c1_plans.t;
                     GRANT SELECT ON p21c1_plans.t TO rustbase_reader;",
                )
                .await
                .unwrap();
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c1_plans", "t");
            let meta = reader.load_page(&table, 0).await.unwrap().meta.clone();
            let at = |name: &str| meta.columns.iter().find(|c| c.name == name).unwrap().attnum;
            let k2 = is(&meta, "k", Operator::Equal, "2");
            // (label, ordering, filter, oracle order, oracle WHERE, depth,
            // least the expanded predicate reads): with no leading bound (a
            // nullable first column) it reads every row before the cursor;
            // mixed, the rest of the cursor's group, whatever the depth.
            type Case<'a> = (&'a str, SortOrder, Option<Expr>, &'a str, &'a str, usize, u64);
            let cases: Vec<Case> = vec![
                ("grp DESC, id", SortOrder::by([SortKey::descending(at("grp"))]), None, "grp DESC, id", "true", 20_000, 1_000),
                ("maybe ASC, id", SortOrder::by([SortKey::ascending(at("maybe"))]), None, "maybe ASC NULLS LAST, id", "true", 20_000, 10_000),
                (
                    "k = 2: grp DESC, id",
                    SortOrder::by([SortKey::descending(at("grp"))]),
                    Some(k2),
                    "grp DESC, id",
                    "k = 2",
                    6_000,
                    1_000,
                ),
            ];
            for (label, ordering, filter, order, sql, depth, expanded_reads) in cases {
                let deep: Vec<String> = owner
                    .query_one(
                        &format!(
                            "SELECT ARRAY[{}::text, id::text] FROM p21c1_plans.t WHERE {sql} \
                             ORDER BY {order} OFFSET {depth} LIMIT 1",
                            order.split(' ').next().unwrap()
                        ),
                        &[],
                    )
                    .await
                    .unwrap()
                    .get(0);
                // What a union seek may read, whatever the depth: a page and
                // its look-ahead per branch (three at most here), or, where
                // the planner reads the cursor's group through the primary
                // key and filters it, about a page over the group's share
                // of the table (with room for the estimate).
                let group: i64 = owner
                    .query_one(
                        &format!(
                            "SELECT count(*) FROM p21c1_plans.t WHERE {sql} AND {} IS NOT DISTINCT FROM $1::text::int",
                            order.split(' ').next().unwrap()
                        ),
                        &[&deep[0]],
                    )
                    .await
                    .unwrap()
                    .get(0);
                let ceiling = 3 * 101 + 2 * 101 * 50_000 / group.max(1) as u64;
                let mut reads = Vec::new();
                for strategy in [Strategy::Union, Strategy::Single] {
                    let request = view(&ordering, filter.as_ref(), Some(strategy));
                    let spec = Arc::new(ViewSpec::resolve(reader.id, &meta, &request).unwrap());
                    let probe = reader
                        .load_view(&table, &PageAsk::new(Target::Keyset(Seek::First), request.clone()))
                        .await
                        .unwrap();
                    let types: Vec<u32> = spec.sort_columns().iter().map(|&c| meta.columns[c].type_oid).collect();
                    let values = crate::postgres::value::CursorValues::forged(
                        deep.iter()
                            .zip(&types)
                            .map(|(text, &oid)| Some(crate::postgres::value::TypedText::forged(oid, text)))
                            .collect(),
                    );
                    let at = keyset(&probe).front.clone().unwrap().1.forged(values);
                    let mut most = 0;
                    let mut plans = String::new();
                    for seek in [Seek::After(at.clone()), Seek::Before(at)] {
                        let query = keyset::page_query(&spec, &seek);
                        assert_eq!(query.strategy, strategy, "{label}");
                        let (declare, _) =
                            meta.keyset_select(&spec.sort_columns(), &query.branches, &query.order, 101, 0);
                        let select = declare.split_once(" CURSOR FOR ").unwrap().1.to_owned();
                        let plan = explain(&owner, &select, &query.params()).await;
                        let text = plan.to_string();
                        if strategy == Strategy::Union {
                            assert!(!text.contains("Seq Scan"), "{label}: {text}");
                        }
                        most = most.max(rows_read(&plan));
                        plans.push_str(&format!("{seek:?}: {}\n", plan_text(&owner, &select, &query.params()).await));
                    }
                    reads.push(most);
                    // A branch of equalities may be read through the primary
                    // key, filtering the cursor's group (the planner's choice
                    // when the group is common): about a page over the
                    // group's share of rows, at any depth.
                    if strategy == Strategy::Union && most > ceiling {
                        panic!("{label}: the union read {most} rows:\n{plans}");
                    }
                }
                assert!(
                    reads[1] >= expanded_reads,
                    "{label}: the expanded predicate read {} rows, the union {}",
                    reads[1],
                    reads[0]
                );
            }
        }));
    });
}

/// The plan of `sql` as text, for a failing assertion's message.
async fn plan_text(owner: &Client, sql: &str, params: &[(&(dyn ToSql + Sync), Type)]) -> String {
    owner
        .batch_execute(&format!("{BEGIN}; {PINNED_SETTINGS}"))
        .await
        .unwrap();
    let rows = owner
        .query_typed(&format!("EXPLAIN (ANALYZE, COSTS OFF) {sql}"), params)
        .await
        .unwrap();
    owner.batch_execute("COMMIT").await.unwrap();
    rows.iter()
        .map(|row| row.get::<_, String>(0))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `IN` and `NOT IN` on array columns compare whole arrays, exactly as
/// PostgreSQL's explicit `c = '{…}' OR c = '{…}'` does: empty arrays,
/// arrays of unequal lengths, a two-dimensional array, NULL columns and
/// arrays holding NULL elements. The control: the `= ANY (ARRAY[$1, $2])`
/// form scalars use, given array parameters, is refused by the server
/// (`integer[] = integer` does not exist), so it could never have served.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn array_membership_matches_whole_array_equality() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE SCHEMA p21c1_arrays;
                     GRANT USAGE ON SCHEMA p21c1_arrays TO rustbase_reader;
                     CREATE DOMAIN p21c1_arrays.pair AS int[];
                     CREATE TABLE p21c1_arrays.t (id int PRIMARY KEY, ints int[], texts text[], pair p21c1_arrays.pair);
                     INSERT INTO p21c1_arrays.t VALUES
                         (1, '{1,2}', '{a,b}', '{1,2}'),
                         (2, '{1,2,3}', '{a}', '{1,2,3}'),
                         (3, '{}', '{}', '{}'),
                         (4, NULL, NULL, NULL),
                         (5, '{1,NULL}', '{a,NULL}', '{1,NULL}'),
                         (6, '{2,1}', '{\"\",b}', '{2,1}'),
                         (7, '{3}', '{NULL}', '{3}'),
                         (8, '{{1,2},{3,4}}', '{\"a b\",c}', NULL);
                     GRANT SELECT ON p21c1_arrays.t TO rustbase_reader;",
                )
                .await
                .unwrap();
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c1_arrays", "t");
            let meta = reader.load_page(&table, 0).await.unwrap().meta.clone();
            let cases: [(&str, Operator, &[&str], &str); 11] = [
                ("ints", Operator::In, &["{1,2}", "{3}"], "ints = '{1,2}'::int[] OR ints = '{3}'::int[]"),
                ("ints", Operator::In, &["{}"], "ints = '{}'::int[]"),
                ("ints", Operator::In, &["{1,NULL}"], "ints = '{1,NULL}'::int[]"),
                (
                    "ints",
                    Operator::In,
                    &["{1,2}", "{1,2,3}"],
                    "ints = '{1,2}'::int[] OR ints = '{1,2,3}'::int[]",
                ),
                ("ints", Operator::In, &["{{1,2},{3,4}}"], "ints = '{{1,2},{3,4}}'::int[]"),
                (
                    "ints",
                    Operator::NotIn,
                    &["{1,2}", "{}"],
                    "NOT (ints = '{1,2}'::int[] OR ints = '{}'::int[])",
                ),
                ("texts", Operator::In, &["{a,b}", "{a}"], "texts = '{a,b}'::text[] OR texts = '{a}'::text[]"),
                ("texts", Operator::In, &["{\"\",b}"], "texts = '{\"\",b}'::text[]"),
                (
                    "texts",
                    Operator::NotIn,
                    &["{NULL}", "{}"],
                    "NOT (texts = '{NULL}'::text[] OR texts = '{}'::text[])",
                ),
                ("pair", Operator::In, &["{1,2}", "{3}"], "pair = '{1,2}'::int[] OR pair = '{3}'::int[]"),
                ("pair", Operator::NotIn, &["{1,NULL}"], "NOT (pair = '{1,NULL}'::int[])"),
            ];
            for (column, operator, values, sql) in cases {
                let expected = oracle(&owner, "p21c1_arrays.t", "id::text", sql, "id").await;
                let view = view(&SortOrder::default(), Some(&list(&meta, column, operator, values)), None);
                let what = format!("{column} {} {values:?}", operator.label());
                check(reader, &table, &view, &expected, &[2, 20], &what).await;
            }
            // The scalar form, given arrays: refused by the server.
            let int_array = meta.columns[1].base_oid;
            for values in [["{1,2}", "{3}"], ["{1,2}", "{1,2,3}"]] {
                let params: Vec<_> = values
                    .iter()
                    .map(|value| crate::postgres::value::TextParam::new(int_array, *value))
                    .collect();
                let bound: Vec<(&(dyn ToSql + Sync), Type)> = params
                    .iter()
                    .map(|param| (param as &(dyn ToSql + Sync), param.param_type()))
                    .collect();
                let error = owner
                    .query_typed(
                        "SELECT id FROM p21c1_arrays.t AS source \
                         WHERE source.ints OPERATOR(pg_catalog.=) ANY (ARRAY[$1, $2])",
                        &bound,
                    )
                    .await
                    .err()
                    .unwrap_or_else(|| panic!("the scalar form served {values:?}"));
                assert!(error.code().is_some(), "{error}");
            }
            // Containment is unchanged.
            let view = view(&SortOrder::default(), Some(&is(&meta, "ints", Operator::ContainsAll, "{1}")), None);
            let expected = oracle(&owner, "p21c1_arrays.t", "id::text", "ints @> '{1}'", "id").await;
            check(reader, &table, &view, &expected, &[3], "ints @> {1}").await;
        }));
    });
}
