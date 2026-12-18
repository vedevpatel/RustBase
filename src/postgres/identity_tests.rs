//! Typed row identity and full values against a real server (P2.1d).
//!
//! Each test makes its own schema in `rustbase_schema`, as its owner, and
//! reads it as `rustbase_reader` through the app's own session. Exactness is
//! checked with an oracle independent of the app's text comparison:
//! `record_image_eq(ROW(a), ROW(b))`, which compares the stored bytes
//! of a value with the value its text parses to, so `1.10` and `1.1`, or
//! `'ab   '` and `'ab'` for `char(5)`, are different even where `=` says
//! they are equal. Every check has a negative control that shows the
//! mistake it guards against would be caught.

use super::tests::{
    await_backend, backend_pid, fixture_endpoint, fixture_password, owner, running, schema_endpoint,
};
use super::*;
use crate::postgres::latency::relay::{Config as RelayConfig, Relay};
use crate::postgres::value::{FullValue, MAX_KEY_BYTES, TypedText, ValueOutcome};

fn table_in<'a>(session: &'a Session, schema: &str, name: &str) -> &'a TableRef {
    session
        .tables
        .iter()
        .find(|table| table.schema == schema && table.name == name)
        .unwrap_or_else(|| panic!("{schema}.{name} is not listed"))
}

async fn connect() -> Session {
    Session::connect(&schema_endpoint(), &fixture_password())
        .await
        .unwrap()
        .0
}

/// Loads column `col` of page row `row` through the app.
async fn load(
    session: &Session,
    page: &TablePage,
    row: usize,
    col: usize,
    limit: ValueLimit,
) -> Result<ValueOutcome, ReadError> {
    let request = page.value_request(row, col, limit).unwrap();
    session.reader.load_value(&request, None).await
}

fn text(outcome: Result<ValueOutcome, ReadError>) -> String {
    match outcome {
        Ok(ValueOutcome::Loaded {
            value: FullValue::Text(text),
            ..
        }) => text.as_str().into(),
        other => panic!("expected a loaded value, got {other:?}"),
    }
}

/// The oracle: rows of `table` matching `filter`, in which `$1` is `value`
/// sent as typed text; [`identical`] compares it with a column. Run in a
/// read-only transaction under the pinned settings, as the app's are.
async fn count(
    client: &Client,
    table: &str,
    filter: &str,
    value: &TypedText,
) -> Result<i64, String> {
    client
        .batch_execute(&format!("{BEGIN}; {PINNED_SETTINGS}"))
        .await
        .unwrap();
    let result = client
        .query_typed(
            &format!("SELECT count(*) FROM {table} WHERE {filter}"),
            &[(value, value.param_type())],
        )
        .await;
    client.batch_execute("COMMIT").await.unwrap();
    result.map(|rows| rows[0].get(0)).map_err(|err| {
        err.code()
            .map_or_else(|| err.to_string(), |code| code.code().into())
    })
}

/// `record_image_eq` of `column` and `$1`. Called as a function: between
/// two row constructors, `*=` would compare column by column with `*=`.
fn same_image(column: &str) -> String {
    format!("pg_catalog.record_image_eq(ROW({column}), ROW($1))")
}

/// How many rows of `table` hold, in `column`, exactly the value `value`
/// parses to.
async fn identical(client: &Client, table: &str, column: &str, value: &TypedText) -> i64 {
    count(client, table, &same_image(column), value)
        .await
        .unwrap()
}

/// Every key type, and edge values of each, round trips exactly: each row's
/// key, sent back as typed text, is byte for byte the stored value, and
/// finds the row's own payload. Covers uuid, integers, arbitrary-precision
/// numeric, floats, timestamps, dates, intervals, jsonb, arrays, an enum, a
/// domain, bytea, `char(n)` padding, varchar, Unicode and empty text.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn every_key_type_round_trips_exactly() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "uuid",
            "uuid",
            &[
                "'00000000-0000-0000-0000-000000000000'",
                "'ffffffff-ffff-ffff-ffff-ffffffffffff'",
                "'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'",
            ],
        ),
        ("int2", "int2", &["-32768", "0", "32767"]),
        ("int4", "int4", &["-2147483648", "2147483647"]),
        (
            "int8",
            "int8",
            &["-9223372036854775808", "9223372036854775807"],
        ),
        (
            "numeric",
            "numeric",
            &[
                "'12345678901234567890.123456789012345678901234567890'",
                "'1.10'",
                "'-0.000000000000000000000000000001'",
                "'0'",
                "'NaN'",
                "'Infinity'",
                "'-Infinity'",
            ],
        ),
        (
            "numeric_scaled",
            "numeric(20, 5)",
            &["'123.45'", "'-99999999999999.99999'"],
        ),
        (
            "float8",
            "float8",
            &[
                "0.1",
                "1.7976931348623157e308",
                "5e-324",
                "'-Infinity'",
                "'NaN'",
            ],
        ),
        (
            "timestamp",
            "timestamp",
            &[
                "'2024-03-04 05:06:07.123456'",
                "'0001-01-01 00:00:00'",
                "'4714-11-24 00:00:00 BC'",
                "'infinity'",
                "'-infinity'",
            ],
        ),
        (
            "timestamptz",
            "timestamptz",
            &[
                "'2024-03-04 05:06:07.123456+05:30'",
                "'1999-12-31 23:59:59.999999-08'",
                "'infinity'",
            ],
        ),
        (
            "date",
            "date",
            &["'2024-02-29'", "'0001-01-01 BC'", "'infinity'"],
        ),
        (
            "interval",
            "interval",
            &[
                "'1 year 2 mons 3 days 04:05:06.789'",
                "'-1 days +02:03:04'",
                "'00:00:00'",
                "'1000000 years'",
            ],
        ),
        (
            "jsonb",
            "jsonb",
            &[
                "'{\"a\": [1, 2.50, \"x\"], \"b\": null}'",
                "'\"text\"'",
                "'[]'",
            ],
        ),
        (
            "text_array",
            "text[]",
            &["ARRAY['a', 'b c', NULL, '\"q\"', '']", "'{}'"],
        ),
        (
            "int_matrix",
            "int4[]",
            &["'{{1,2},{3,4}}'", "'[0:1]={7,8}'"],
        ),
        ("mood", "p21d_types.mood", &["'sad'", "'happy'"]),
        (
            "positive",
            "p21d_types.positive",
            &["'0.000001'", "'99999999999999999999.99'"],
        ),
        (
            "bytea",
            "bytea",
            &["'\\x'", "'\\x00ff5c27'", "decode(repeat('ab', 300), 'hex')"],
        ),
        ("bpchar", "char(5)", &["'ab'", "''", "'abcde'"]),
        ("varchar", "varchar(10)", &["'x '", "'x'"]),
        (
            "text",
            "text",
            &["''", "' '", "'ü🦀'", "E'line\\nbreak'", "'NULL'"],
        ),
        ("inet", "inet", &["'192.168.0.1'", "'10.0.0.0/8'", "'::1'"]),
        ("bool", "bool", &["true", "false"]),
    ];
    let mut sql = String::from(
        "CREATE SCHEMA p21d_types;
         GRANT USAGE ON SCHEMA p21d_types TO rustbase_reader;
         CREATE TYPE p21d_types.mood AS ENUM ('sad', 'ok', 'happy');
         CREATE DOMAIN p21d_types.positive AS numeric CHECK (VALUE > 0);",
    );
    for (name, sql_type, values) in cases {
        sql += &format!(
            "CREATE TABLE p21d_types.k_{name} (id {sql_type} PRIMARY KEY, payload text NOT NULL);
             GRANT SELECT ON p21d_types.k_{name} TO rustbase_reader;"
        );
        for (index, value) in values.iter().enumerate() {
            sql += &format!("INSERT INTO p21d_types.k_{name} VALUES ({value}, '{name} {index}');");
        }
    }
    runtime().unwrap().block_on(async {
        let owner = owner().await;
        owner.batch_execute(&sql).await.unwrap();
        let session = connect().await;
        let mut checked = 0;
        for (name, _, values) in cases {
            let table = table_in(&session, "p21d_types", &format!("k_{name}")).clone();
            let qualified = format!("p21d_types.k_{name}");
            let type_oid: u32 = owner
                .query_one(
                    "SELECT atttypid FROM pg_attribute WHERE attrelid = $1::text::regclass AND attname = 'id'",
                    &[&qualified],
                )
                .await
                .unwrap()
                .get(0);
            let page = session.reader.load_page(&table, 0).await.unwrap();
            assert_eq!(page.row_count(), values.len(), "{name}");
            assert_eq!(page.read_only(), None, "{name}");
            for row in 0..page.row_count() {
                let key = page.row_key(row).unwrap();
                let [part] = key.parts() else { panic!("{name}: one part") };
                assert_eq!(part.type_oid(), type_oid, "{name}: the column's own type");
                assert_eq!(
                    identical(&owner, &qualified, "id", part).await,
                    1,
                    "{name}: {part:?} does not parse back to the stored value"
                );
                // The key finds its own row: the payload the page shows.
                let payload = match page.cell(row, 1) {
                    Cell::Text(payload) => payload,
                    other => panic!("{name}: {other:?}"),
                };
                assert_eq!(
                    text(load(&session, &page, row, 1, ValueLimit::Inline).await),
                    payload,
                    "{name}"
                );
                checked += 1;
            }
        }
        // `char(n)` keeps its padding, in the key and its text.
        let bpchar = table_in(&session, "p21d_types", "k_bpchar").clone();
        let page = session.reader.load_page(&bpchar, 0).await.unwrap();
        let keys: Vec<String> = (0..page.row_count())
            .map(|row| page.row_key(row).unwrap().parts()[0].as_str().into())
            .collect();
        assert_eq!(keys, ["     ", "ab   ", "abcde"]);
        eprintln!("{checked} keys of {} types round tripped exactly", cases.len());

        // Negative controls: the oracle tells apart what `=` does not.
        let numeric = "p21d_types.k_numeric";
        let lost_scale = TypedText::forged(1700, "1.1");
        assert_eq!(count(&owner, numeric, "id = $1", &lost_scale).await, Ok(1));
        assert_eq!(identical(&owner, numeric, "id", &lost_scale).await, 0, "scale lost");
        let float = format!("{}", "12345678901234567890.123456789012345678901234567890".parse::<f64>().unwrap());
        let through_f64 = TypedText::forged(1700, &float);
        assert_eq!(count(&owner, numeric, "id = $1", &through_f64).await, Ok(0), "{float}");
        let unpadded = TypedText::forged(1042, "ab");
        let padded_table = "p21d_types.k_bpchar";
        assert_eq!(count(&owner, padded_table, "id = $1", &unpadded).await, Ok(1));
        assert_eq!(identical(&owner, padded_table, "id", &unpadded).await, 0, "padding lost");
        // And the app's key for `1.10` finds `1.10`, not a row that is only
        // equal to it: a key whose text the server now prints otherwise is
        // reported, never loaded.
        let numeric_table = table_in(&session, "p21d_types", "k_numeric").clone();
        let page = session.reader.load_page(&numeric_table, 0).await.unwrap();
        let row = (0..page.row_count())
            .find(|&row| page.row_key(row).unwrap().parts()[0].as_str() == "1.10")
            .unwrap();
        let mut request = page.value_request(row, 1, ValueLimit::Inline).unwrap();
        request.key = RowKey::forged(vec![lost_scale]);
        assert_eq!(
            session.reader.load_value(&request, None).await.unwrap(),
            ValueOutcome::Rekeyed
        );
    });
}

/// Full values of every type, NULL and empty text included, load exactly.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn full_values_load_exactly() {
    let columns: &[(&str, &str, &str)] = &[
        (
            "big",
            "numeric",
            "'12345678901234567890.123456789012345678901234567890'",
        ),
        ("scaled", "numeric(12, 4)", "'1.1000'"),
        ("ts", "timestamp", "'2024-03-04 05:06:07.123456'"),
        ("tz", "timestamptz", "'2024-03-04 05:06:07.123456+05:30'"),
        ("day", "date", "'2024-02-29'"),
        ("span", "interval", "'-1 days +02:03:04.5'"),
        ("doc", "json", "'{\"b\":1,  \"a\":[2.50, \"ü\"]}'"),
        ("docb", "jsonb", "'{\"b\":1,  \"a\":[2.50, \"ü\"]}'"),
        ("tags", "text[]", "ARRAY['a', NULL, '']"),
        ("mood", "p21d_values.mood", "'ok'"),
        ("amount", "p21d_values.amount", "'0.30'"),
        ("raw", "bytea", "'\\x00ff5c27'"),
        ("fixed", "char(8)", "'x'"),
        ("label", "varchar(10)", "'y '"),
        ("body", "text", "'🦀 Ünïcødé ' || repeat('w', 600)"),
        ("empty", "text", "''"),
        ("ratio", "float8", "0.1"),
        ("id2", "uuid", "'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'"),
        ("flag", "bool", "true"),
    ];
    let mut sql = String::from(
        "CREATE SCHEMA p21d_values;
         GRANT USAGE ON SCHEMA p21d_values TO rustbase_reader;
         CREATE TYPE p21d_values.mood AS ENUM ('sad', 'ok');
         CREATE DOMAIN p21d_values.amount AS numeric(6, 2) CHECK (VALUE >= 0);
         CREATE TABLE p21d_values.v (id int PRIMARY KEY",
    );
    for (name, sql_type, _) in columns {
        sql += &format!(", {name} {sql_type}");
    }
    sql += ");\nINSERT INTO p21d_values.v VALUES (1";
    for (_, _, value) in columns {
        sql += &format!(", {value}");
    }
    sql += "); INSERT INTO p21d_values.v (id) VALUES (2);
            GRANT SELECT ON p21d_values.v TO rustbase_reader;";
    runtime().unwrap().block_on(async {
        let owner = owner().await;
        owner.batch_execute(&sql).await.unwrap();
        let session = connect().await;
        let table = table_in(&session, "p21d_values", "v").clone();
        let page = session.reader.load_page(&table, 0).await.unwrap();
        let mut values = Vec::new();
        for (index, (name, _, _)) in columns.iter().enumerate() {
            let col = index + 1;
            let Ok(ValueOutcome::Loaded {
                value: FullValue::Text(value),
                changed: false,
                ..
            }) = load(&session, &page, 0, col, ValueLimit::Inline).await
            else {
                panic!("{name} did not load");
            };
            let filter = format!("id = 1 AND {}", same_image(name));
            assert_eq!(
                count(&owner, "p21d_values.v", &filter, &value).await,
                Ok(1),
                "{name}: {value:?} is not the stored value"
            );
            // NULL is NULL, never empty text.
            assert_eq!(
                load(&session, &page, 1, col, ValueLimit::Inline)
                    .await
                    .unwrap(),
                ValueOutcome::Loaded {
                    value: FullValue::Null,
                    version: page.row_version(1).unwrap(),
                    changed: false
                },
                "{name}"
            );
            values.push((*name, value));
        }
        let value = |name: &str| values.iter().find(|(n, _)| *n == name).unwrap().1.clone();
        assert_eq!(
            value("doc").as_str(),
            "{\"b\":1,  \"a\":[2.50, \"ü\"]}",
            "json verbatim"
        );
        assert_eq!(
            value("docb").as_str(),
            "{\"a\": [2.50, \"ü\"], \"b\": 1}",
            "jsonb normalized"
        );
        assert_eq!(
            value("fixed").as_str(),
            "x       ",
            "char(8) keeps its padding"
        );
        assert_eq!(value("label").as_str(), "y ");
        assert_eq!(value("empty").as_str(), "", "empty text is not NULL");
        assert_eq!(
            value("tz").as_str(),
            "2024-03-03 23:36:07.123456+00",
            "pinned UTC"
        );
        assert_eq!(value("span").as_str(), "-1 days +02:03:04.5");
        assert_eq!(value("raw").as_str(), "\\x00ff5c27", "pinned hex");
        assert_eq!(value("tags").as_str(), "{a,NULL,\"\"}");
        assert!(
            value("body").as_str().chars().count() > MAX_CELL_CHARS,
            "longer than its preview"
        );
        assert!(matches!(page.cell(0, 15), Cell::Preview(_)));

        // Negative controls. Empty text is not NULL, NULL is not empty
        // text, the trimmed `char(8)` is not its value, and the preview is
        // not the long text.
        let table = "p21d_values.v";
        let empty = TypedText::forged(25, "");
        let filter = |id: u8, column: &str| format!("id = {id} AND {}", same_image(column));
        assert_eq!(
            count(&owner, table, &filter(2, "empty"), &empty).await,
            Ok(0)
        );
        assert_eq!(
            count(&owner, table, &filter(1, "empty"), &empty).await,
            Ok(1)
        );
        let trimmed = TypedText::forged(1042, "x");
        assert_eq!(
            count(&owner, table, &filter(1, "fixed"), &trimmed).await,
            Ok(0)
        );
        let Cell::Preview(preview) = page.cell(0, 15) else {
            unreachable!()
        };
        let preview = TypedText::forged(25, &preview);
        assert_eq!(
            count(&owner, table, &filter(1, "body"), &preview).await,
            Ok(0)
        );
    });
}

/// The pinned settings hold whatever the session's own are (as through a
/// pooler, or a role or database default): keys and values read under
/// hostile settings are the same text, and still exact.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn values_are_read_under_pinned_settings() {
    runtime().unwrap().block_on(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "CREATE SCHEMA p21d_settings;
                 GRANT USAGE ON SCHEMA p21d_settings TO rustbase_reader;
                 CREATE TABLE p21d_settings.t (
                     at timestamp, zone timestamptz, span interval, raw bytea, ratio float8,
                     day date, PRIMARY KEY (at, zone, span, raw, ratio, day));
                 INSERT INTO p21d_settings.t VALUES
                     ('2024-03-04 05:06:07.5', '2024-03-04 05:06:07+05:30', '1 year -2 days 03:04:05',
                      '\\x5c00ff', 0.1234567890123, '2024-03-04'),
                     ('1999-12-31 23:59:59', '1999-12-31 23:59:59-08', '-1 mons +4 days',
                      '\\x', 2.5e-300, '2024-12-01');
                 GRANT SELECT ON p21d_settings.t TO rustbase_reader;",
            )
            .await
            .unwrap();
        let session = connect().await;
        let table = table_in(&session, "p21d_settings", "t").clone();
        let keys = |page: &TablePage| -> Vec<RowKey> {
            (0..page.row_count()).map(|row| page.row_key(row).unwrap()).collect()
        };
        let pinned = keys(&session.reader.load_page(&table, 0).await.unwrap());
        const HOSTILE: &str = "SET DateStyle = 'SQL, DMY'; SET TimeZone = 'America/St_Johns';
             SET IntervalStyle = 'sql_standard'; SET bytea_output = 'escape';
             SET extra_float_digits = -15";
        session.reader.client.lock().await.batch_execute(HOSTILE).await.unwrap();
        let page = session.reader.load_page(&table, 0).await.unwrap();
        assert_eq!(keys(&page), pinned, "the session's settings changed the keys");
        let columns = ["at", "zone", "span", "raw", "ratio", "day"];
        for (row, key) in pinned.iter().enumerate() {
            for (part, column) in key.parts().iter().zip(columns) {
                assert_eq!(identical(&owner, "p21d_settings.t", column, part).await, 1, "{part:?}");
            }
            // Loading by the key works on the hostile session too.
            let at = text(load(&session, &page, row, 0, ValueLimit::Inline).await);
            assert_eq!(at, key.parts()[0].as_str());
        }

        // Negative control: the same rows read without the pinned settings
        // come back as other text, some of which is another value: a
        // day-month date read as month-day, and floats cut to 2 digits.
        let client = session.reader.client.lock().await;
        let unpinned = client
            .simple_query(&format!(
                "{BEGIN}; SELECT at::text, zone::text, span::text, raw::text, ratio::text, \
                 day::text FROM p21d_settings.t ORDER BY at, zone, span, raw, ratio, day; COMMIT"
            ))
            .await
            .unwrap();
        drop(client);
        let rows: Vec<_> = statements_of(unpinned).remove(1);
        let mut differs = 0;
        let mut wrong = 0;
        for (row, key) in rows.iter().zip(&pinned) {
            for (index, part) in key.parts().iter().enumerate() {
                let text = row.get(index).unwrap();
                if text != part.as_str() {
                    differs += 1;
                    let forged = TypedText::forged(part.type_oid(), text);
                    if count(&owner, "p21d_settings.t", &same_image(columns[index]), &forged)
                        .await
                        != Ok(1)
                    {
                        wrong += 1;
                    }
                }
            }
        }
        eprintln!("unpinned: {differs} of 12 texts differ, {wrong} of them parse to another value or fail");
        assert!(differs >= 8 && wrong >= 3, "{differs} differ, {wrong} wrong");
    });
}

/// A composite key of mixed types, declared in another order than its
/// columns: the key is complete and in the declared order, and finds its
/// own row. Swapped, it finds another row's value.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn composite_keys_keep_their_declared_order() {
    runtime().unwrap().block_on(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "CREATE SCHEMA p21d_keys;
                 GRANT USAGE ON SCHEMA p21d_keys TO rustbase_reader;
                 CREATE TABLE p21d_keys.mixed (
                     x int, label text, y int, at timestamptz, id uuid, amount numeric, payload text,
                     PRIMARY KEY (at, y, id, x, amount, label));
                 INSERT INTO p21d_keys.mixed VALUES
                     (1, 'ü 🦀', 2, '2024-01-01 00:00:00+00', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', 1.50, 'A'),
                     (2, 'ü 🦀', 1, '2024-01-01 00:00:00+00', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', 1.50, 'B'),
                     (1, '', 2, '2024-01-01 00:00:00+00', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', 1.5, 'C');
                 GRANT SELECT ON p21d_keys.mixed TO rustbase_reader;",
            )
            .await
            .unwrap();
        let session = connect().await;
        let table = table_in(&session, "p21d_keys", "mixed").clone();
        let page = session.reader.load_page(&table, 0).await.unwrap();
        let payload = |row: usize| match page.cell(row, 6) {
            Cell::Text(text) => text,
            other => panic!("{other:?}"),
        };
        let row_a = (0..3).find(|&row| payload(row) == "A").unwrap();
        let key = page.row_key(row_a).unwrap();
        let texts: Vec<_> = key.parts().iter().map(|part| (part.as_str(), part.type_oid())).collect();
        assert_eq!(
            texts,
            [
                ("2024-01-01 00:00:00+00", 1184),
                ("2", 23),
                ("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11", 2950),
                ("1", 23),
                ("1.50", 1700),
                ("ü 🦀", 25),
            ],
            "declared order, column types"
        );
        for row in 0..3 {
            assert_eq!(text(load(&session, &page, row, 6, ValueLimit::Inline).await), payload(row));
        }
        // The declared order, independently of the app.
        let declared: Vec<String> = owner
            .query_one(
                "SELECT array_agg(a.attname::text ORDER BY k.n) FROM pg_index i
                 CROSS JOIN LATERAL unnest(i.indkey) WITH ORDINALITY AS k(attnum, n)
                 JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = k.attnum
                 WHERE i.indrelid = 'p21d_keys.mixed'::regclass AND i.indisprimary",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(declared, ["at", "y", "id", "x", "amount", "label"]);

        // Negative control: x and y swapped, as a key in column order
        // would have them, loads B's value for A.
        let mut parts: Vec<TypedText> = key.parts().to_vec();
        parts.swap(1, 3);
        let mut request = page.value_request(row_a, 6, ValueLimit::Inline).unwrap();
        request.key = RowKey::forged(parts);
        let swapped = session.reader.load_value(&request, None).await;
        assert_eq!(text(swapped), "B", "a swapped key reads another row");
    });
}

/// Keys up to 8 KiB identify their rows; longer ones leave the row
/// read-only with its size, and are never sent whole. A key cut to its
/// preview would find another row.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn key_size_limits_and_truncation() {
    runtime().unwrap().block_on(async {
        let owner = owner().await;
        owner
            .batch_execute(&format!(
                "CREATE SCHEMA p21d_long;
                 GRANT USAGE ON SCHEMA p21d_long TO rustbase_reader;
                 CREATE TABLE p21d_long.keys (id text PRIMARY KEY, payload text);
                 INSERT INTO p21d_long.keys VALUES
                     (repeat('e', {MAX_KEY_BYTES}), 'edge'),
                     (repeat('k', 512), 'prefix'),
                     (repeat('k', 600), 'long'),
                     (repeat('o', {}), 'over'),
                     (repeat('🦀', 2049), 'unicode over');
                 GRANT SELECT ON p21d_long.keys TO rustbase_reader;",
                MAX_KEY_BYTES + 1
            ))
            .await
            .unwrap();
        let endpoint = fixture_endpoint();
        let relay = Relay::start(
            std::net::SocketAddr::from(([127, 0, 0, 1], endpoint.port)),
            RelayConfig::rtt(Duration::ZERO),
        )
        .await
        .unwrap();
        let through_relay = Endpoint {
            port: relay.port(),
            ..schema_endpoint()
        };
        let (session, _ended) = Session::connect(&through_relay, &fixture_password())
            .await
            .unwrap();
        let table = table_in(&session, "p21d_long", "keys").clone();
        session.reader.load_page(&table, 0).await.unwrap();
        let before = relay.snapshot();
        let page = session.reader.load_page(&table, 0).await.unwrap();
        let down = relay.snapshot().since(&before).bytes_down;
        assert_eq!(page.row_count(), 5);
        // Rows by payload: the collation decides their order.
        let row = |payload: &str| {
            (0..page.row_count())
                .find(|&row| page.cell(row, 1) == Cell::Text(payload.into()))
                .unwrap()
        };
        let (edge, long, over, unicode) =
            (row("edge"), row("long"), row("over"), row("unicode over"));
        assert_eq!(
            page.row_key(edge).unwrap().bytes(),
            MAX_KEY_BYTES,
            "8 KiB fits"
        );
        assert_eq!(page.row_key(long).unwrap().bytes(), 600);
        assert_eq!(
            page.row_key(over),
            Err(ReadOnlyReason::KeyTooLarge {
                bytes: MAX_KEY_BYTES + 1
            })
        );
        assert_eq!(
            page.row_key(unicode),
            Err(ReadOnlyReason::KeyTooLarge { bytes: 2049 * 4 })
        );
        assert!(page.value_request(over, 1, ValueLimit::Inline).is_err());
        for row in [over, unicode] {
            assert!(matches!(page.cell(row, 0), Cell::Preview(_)), "still shown");
        }
        // The two oversized keys came as previews: everything else on the
        // page is under 8,192 + 600 + 512 + 2 × 2,052 bytes of key text.
        assert!(
            down < 16_000,
            "{down} bytes down: an oversized key was sent whole"
        );
        assert_eq!(
            text(load(&session, &page, long, 1, ValueLimit::Inline).await),
            "long"
        );
        assert_eq!(
            text(load(&session, &page, edge, 1, ValueLimit::Inline).await),
            "edge"
        );

        // Negative control: the long key's preview, used as a key, finds
        // the 512-character key's row and loads its value.
        let Cell::Preview(preview) = page.cell(long, 0) else {
            panic!("a preview")
        };
        assert_eq!(preview.len(), 512);
        let mut request = page.value_request(long, 1, ValueLimit::Inline).unwrap();
        request.key = RowKey::forged(vec![TypedText::forged(25, &preview)]);
        let truncated = session.reader.load_value(&request, None).await;
        assert_eq!(
            text(truncated),
            "prefix",
            "a truncated key reads another row"
        );
    });
}

/// Values are bounded: 1 MiB inline, 16 MiB extended. A larger value is
/// reported with its size and never crosses the wire.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn value_size_limits_hold_on_the_server() {
    runtime().unwrap().block_on(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "CREATE SCHEMA p21d_sizes;
                 GRANT USAGE ON SCHEMA p21d_sizes TO rustbase_reader;
                 CREATE TABLE p21d_sizes.blobs (id int PRIMARY KEY, doc text, data bytea);
                 INSERT INTO p21d_sizes.blobs VALUES
                     (1, repeat('a', 2097152), decode(repeat('ab', 600000), 'hex')),
                     (2, repeat('b', 17825792), NULL),
                     (3, repeat('c', 1048576), decode('', 'hex'));
                 GRANT SELECT ON p21d_sizes.blobs TO rustbase_reader;",
            )
            .await
            .unwrap();
        let endpoint = fixture_endpoint();
        let relay = Relay::start(
            std::net::SocketAddr::from(([127, 0, 0, 1], endpoint.port)),
            RelayConfig::rtt(Duration::ZERO),
        )
        .await
        .unwrap();
        let through_relay = Endpoint {
            port: relay.port(),
            ..schema_endpoint()
        };
        let (session, _ended) = Session::connect(&through_relay, &fixture_password())
            .await
            .unwrap();
        let table = table_in(&session, "p21d_sizes", "blobs").clone();
        let page = session.reader.load_page(&table, 0).await.unwrap();
        let measured = async |row, col, limit| {
            let before = relay.snapshot();
            let outcome = load(&session, &page, row, col, limit).await.unwrap();
            (outcome, relay.snapshot().since(&before).bytes_down)
        };
        let too_large = |bytes, limit| ValueOutcome::TooLarge { bytes, limit };
        let (outcome, down) = measured(0, 1, ValueLimit::Inline).await;
        assert_eq!(outcome, too_large(2_097_152, ValueLimit::Inline));
        assert!(down < 16_384, "{down} bytes down for a refused 2 MiB value");
        let (outcome, down) = measured(0, 2, ValueLimit::Inline).await;
        assert_eq!(
            outcome,
            too_large(1_200_002, ValueLimit::Inline),
            "bytea as hex text"
        );
        assert!(down < 16_384, "{down}");
        let (outcome, down) = measured(1, 1, ValueLimit::Extended).await;
        assert_eq!(outcome, too_large(17_825_792, ValueLimit::Extended));
        assert!(down < 16_384, "{down}");
        // Within the limits: complete, the boundary included.
        let (outcome, down) = measured(2, 1, ValueLimit::Inline).await;
        let ValueOutcome::Loaded {
            value: FullValue::Text(boundary),
            ..
        } = outcome
        else {
            panic!("{outcome:?}")
        };
        assert_eq!(boundary.as_str().len(), 1_048_576);
        assert!(down > 1_048_576);
        // Negative control: the measurement sees a large value that is sent.
        let (outcome, down) = measured(0, 1, ValueLimit::Extended).await;
        let ValueOutcome::Loaded {
            value: FullValue::Text(full),
            ..
        } = outcome
        else {
            panic!("{outcome:?}")
        };
        assert!(full.as_str().len() == 2_097_152 && full.as_str().bytes().all(|b| b == b'a'));
        assert!(down > 2_097_152, "{down}");
        assert_eq!(
            text(load(&session, &page, 2, 2, ValueLimit::Inline).await),
            "\\x"
        );
        assert!(matches!(
            load(&session, &page, 1, 2, ValueLimit::Inline).await,
            Ok(ValueOutcome::Loaded {
                value: FullValue::Null,
                ..
            })
        ));
    });
}

/// What happens to a row, its table or its session between the page read
/// and the value load: changed rows load their current value and say so;
/// deleted and hidden rows are missing; permission changes are refused;
/// changed or replaced tables and replaced sessions are refused, never
/// answered with another row's or table's value.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn loads_follow_what_happened_since_the_page_was_read() {
    runtime().unwrap().block_on(async {
        let owner = owner().await;
        let create = |note: &str| {
            format!(
                "CREATE TABLE p21d_life.items (id int PRIMARY KEY, note text, extra text);
                 INSERT INTO p21d_life.items SELECT i, '{note} ' || i, 'x' FROM generate_series(1, 6) i;
                 GRANT SELECT ON p21d_life.items TO rustbase_reader;"
            )
        };
        owner
            .batch_execute(&format!(
                "CREATE SCHEMA p21d_life;
                 GRANT USAGE ON SCHEMA p21d_life TO rustbase_reader;
                 CREATE TABLE p21d_life.stable (id int PRIMARY KEY, note text);
                 INSERT INTO p21d_life.stable VALUES (1, 'stable');
                 GRANT SELECT ON p21d_life.stable TO rustbase_reader; {}",
                create("note")
            ))
            .await
            .unwrap();
        let session = connect().await;
        let reader = &session.reader;
        let items = table_in(&session, "p21d_life", "items").clone();
        let page = reader.load_page(&items, 0).await.unwrap();
        let note = async |page: &TablePage, row| load(&session, page, row, 1, ValueLimit::Inline).await;
        let rejected = |result: Result<ValueOutcome, ReadError>, words: &str| {
            let error = result.unwrap_err();
            assert_eq!((error.kind, error.reconnect), (ReadKind::Rejected, false), "{}", error.message);
            assert!(error.message.contains(words), "{}", error.message);
        };

        // Unchanged, then changed by someone else: the current value, flagged.
        assert!(matches!(note(&page, 0).await, Ok(ValueOutcome::Loaded { changed: false, .. })));
        owner
            .batch_execute("UPDATE p21d_life.items SET note = 'changed' WHERE id = 2")
            .await
            .unwrap();
        let Ok(ValueOutcome::Loaded { value, version, changed: true }) = note(&page, 1).await else {
            panic!("the change was not noticed")
        };
        assert_eq!(value, FullValue::Text(TypedText::forged(25, "changed")));
        assert_ne!(Some(version), page.row_version(1));
        // Deleted.
        owner.batch_execute("DELETE FROM p21d_life.items WHERE id = 3").await.unwrap();
        assert_eq!(note(&page, 2).await.unwrap(), ValueOutcome::Missing);
        // Hidden by row security.
        owner
            .batch_execute(
                "ALTER TABLE p21d_life.items ENABLE ROW LEVEL SECURITY;
                 CREATE POLICY not_four ON p21d_life.items FOR SELECT TO rustbase_reader USING (id <> 4);",
            )
            .await
            .unwrap();
        assert_eq!(note(&page, 3).await.unwrap(), ValueOutcome::Missing);
        assert!(matches!(note(&page, 4).await, Ok(ValueOutcome::Loaded { changed: false, .. })));
        // Narrowed to two columns: `xmin` is not readable, so the load is
        // refused, and the next page is read-only, browsable all the same.
        owner
            .batch_execute(
                "REVOKE SELECT ON p21d_life.items FROM rustbase_reader;
                 GRANT SELECT (id, note) ON p21d_life.items TO rustbase_reader;",
            )
            .await
            .unwrap();
        rejected(note(&page, 0).await, "42501");
        let narrowed = reader.load_page(&items, 0).await.unwrap();
        assert_eq!(narrowed.read_only(), Some(ReadOnlyReason::VersionNotReadable));
        assert_eq!(narrowed.row_key(0), Err(ReadOnlyReason::VersionNotReadable));
        assert_eq!(narrowed.cell(0, 1), Cell::Text("note 1".into()));
        // Revoked entirely.
        owner
            .batch_execute("REVOKE SELECT ON p21d_life.items FROM rustbase_reader")
            .await
            .unwrap();
        rejected(note(&page, 0).await, "42501");
        owner
            .batch_execute("GRANT SELECT ON p21d_life.items TO rustbase_reader")
            .await
            .unwrap();

        // A column retyped since the page was read.
        let page = reader.load_page(&items, 0).await.unwrap();
        owner
            .batch_execute("ALTER TABLE p21d_life.items ALTER COLUMN extra TYPE varchar(20)")
            .await
            .unwrap();
        rejected(load(&session, &page, 0, 2, ValueLimit::Inline).await, "changed after the page was read");
        // Dropped and added again, same name and type: only its attnum
        // tells. Negative control: the stale query runs without an error
        // and answers with the new column's NULL.
        let page = reader.load_page(&items, 0).await.unwrap();
        owner
            .batch_execute(
                "ALTER TABLE p21d_life.items DROP COLUMN extra;
                 ALTER TABLE p21d_life.items ADD COLUMN extra varchar(20);",
            )
            .await
            .unwrap();
        let stale = page.value_request(0, 2, ValueLimit::Inline).unwrap();
        rejected(reader.load_value(&stale, None).await, "changed after the page was read");
        {
            let client = reader.client.lock().await;
            let statements =
                value_flight(&client, &format!("{BEGIN}; {PINNED_SETTINGS}"), &stale).await.unwrap();
            assert_eq!(statements[0].len(), 1, "the stale query found the row");
            assert_eq!(statements[0][0].get(0), None, "the new, empty column");
            assert!(stale.meta.named_by(&statements[1]));
            assert!(!stale.meta.matches(&statements[2]), "only the attnum differs");
        }

        // Renamed and replaced under the same name, same columns and keys.
        let page = reader.load_page(&items, 0).await.unwrap();
        let replaced = page.value_request(0, 1, ValueLimit::Inline).unwrap();
        owner
            .batch_execute(&format!(
                "ALTER TABLE p21d_life.items RENAME TO retired; {}",
                create("impostor").replace("'x'", "NULL::varchar(20)").replace(
                    "extra text",
                    "extra varchar(20)"
                )
            ))
            .await
            .unwrap();
        rejected(reader.load_value(&replaced, None).await, "renamed, moved or replaced");
        {
            // Negative control: the replacement answers the same query.
            let client = reader.client.lock().await;
            let statements =
                value_flight(&client, &format!("{BEGIN}; {PINNED_SETTINGS}"), &replaced).await.unwrap();
            assert_eq!(statements[0][0].get(0), Some("impostor 1"));
            assert!(!replaced.meta.named_by(&statements[1]));
        }

        // A replaced session: a request from this one is refused by the
        // next before anything is sent; this one still answers it.
        let stable = table_in(&session, "p21d_life", "stable").clone();
        let page = reader.load_page(&stable, 0).await.unwrap();
        let request = page.value_request(0, 1, ValueLimit::Inline).unwrap();
        let next = connect().await;
        rejected(next.reader.load_value(&request, None).await, "replaced");
        assert_eq!(text(reader.load_value(&request, None).await), "stable");
        // The refused load left the next session as it was.
        let stable = table_in(&next, "p21d_life", "stable").clone();
        assert_eq!(next.reader.load_page(&stable, 0).await.unwrap().cell(0, 1), Cell::Text("stable".into()));
        // A key whose text the type refuses: an error the session survives.
        let mut request = page.value_request(0, 1, ValueLimit::Inline).unwrap();
        request.key = RowKey::forged(vec![TypedText::forged(23, "not a number")]);
        rejected(reader.load_value(&request, None).await, "22P02");
        assert_eq!(text(load(&session, &page, 0, 1, ValueLimit::Inline).await), "stable");
    });
}

/// A value load whose START fails runs nothing: its DECLARE refuses to run
/// outside a transaction block, so the row policy that writes never runs,
/// even with the session's default read-write (as through a pooler).
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn a_value_load_never_reads_outside_its_transaction() {
    runtime().unwrap().block_on(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "CREATE SCHEMA p21d_guard;
                 GRANT USAGE ON SCHEMA p21d_guard TO rustbase_reader;
                 CREATE TABLE p21d_guard.log (n serial PRIMARY KEY);
                 CREATE FUNCTION p21d_guard.watch() RETURNS boolean LANGUAGE plpgsql VOLATILE
                     SECURITY DEFINER SET search_path = p21d_guard, pg_temp
                     AS $$ BEGIN INSERT INTO p21d_guard.log DEFAULT VALUES; RETURN true; END $$;
                 CREATE TABLE p21d_guard.p21d_watched (id integer PRIMARY KEY, note text);
                 INSERT INTO p21d_guard.p21d_watched VALUES (1, 'one');
                 ALTER TABLE p21d_guard.p21d_watched ENABLE ROW LEVEL SECURITY;
                 CREATE POLICY p21d_watched_reads ON p21d_guard.p21d_watched FOR SELECT TO rustbase_reader
                     USING (p21d_guard.watch());
                 GRANT SELECT ON p21d_guard.p21d_watched TO rustbase_reader;",
            )
            .await
            .unwrap();
        let writes = async || -> i64 {
            owner
                .query_one("SELECT count(*) FROM p21d_guard.log", &[])
                .await
                .unwrap()
                .get(0)
        };
        let session = connect().await;
        let table = table_in(&session, "p21d_guard", "p21d_watched").clone();
        let client = session.reader.client.lock().await;
        client
            .batch_execute("SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE")
            .await
            .unwrap();
        // The page itself cannot be read (its policy writes), so the
        // request is made from the metadata, as a page would make it.
        let meta = Arc::new(
            TableMeta::new(&table, &read_columns(&client, table.oid).await.unwrap()).unwrap(),
        );
        let request = ValueRequest {
            connection: session.reader.id,
            meta: meta.clone(),
            key: RowKey::forged(vec![TypedText::forged(23, "1")]),
            version: RowVersion::forged(0),
            column: 1,
            limit: ValueLimit::Inline,
        };
        const CANCELLED: &str =
            "SELECT pg_catalog.pg_cancel_backend(pg_catalog.pg_backend_pid()), pg_catalog.pg_sleep(5)";
        let error = value_flight(&client, CANCELLED, &request).await.unwrap_err();
        assert_eq!(error.code(), Some(&tokio_postgres::error::SqlState::QUERY_CANCELED));
        assert_eq!(writes().await, 0, "the value was read without its transaction");
        // The DECLARE's own answer, alone: not in a transaction block.
        let declare = meta.value_cursor(1, ValueLimit::Inline.bytes());
        let alone = client.execute_typed(&declare, &request.key.params()).await.unwrap_err();
        assert_eq!(alone.code().map(|code| code.code()), Some("25P01"));
        assert_eq!(writes().await, 0);

        // Negative control: the same SELECT sent as a plain parameterized
        // query after the failed START runs, outside any transaction, and
        // its row policy writes.
        let select = declare
            .strip_prefix(&format!("DECLARE {VALUE_CURSOR} NO SCROLL CURSOR FOR "))
            .unwrap();
        let (begun, (rows, commit)) = join(
            client.batch_execute(CANCELLED),
            join(
                client.query_typed(select, &request.key.params()),
                client.batch_execute("COMMIT"),
            ),
        )
        .await;
        assert!(begun.is_err());
        assert_eq!(rows.unwrap().len(), 1, "the control's rows ran");
        commit.unwrap();
        assert_eq!(writes().await, 1, "the control did not write");
        drop(client);

        // As the app loads it: refused inside its read-only transaction.
        let error = session.reader.load_value(&request, None).await.unwrap_err();
        assert!(error.message.contains("25006"), "{}", error.message);
        assert_eq!(writes().await, 1);
    });
}

/// A value load stops like a page read (F1b): at its deadline and on
/// Stop, on the server, and the session is either recovered or closed.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn a_value_load_stops_like_a_read() {
    runtime().unwrap().block_on(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "CREATE SCHEMA p21d_slow;
                 GRANT USAGE ON SCHEMA p21d_slow TO rustbase_reader;
                 -- Slow only for value loads, so the page reads quickly.
                 CREATE FUNCTION p21d_slow.slow_values() RETURNS boolean LANGUAGE plpgsql VOLATILE
                     AS $$ BEGIN
                         IF current_query() LIKE '%rustbase_value%' THEN PERFORM pg_sleep(5); END IF;
                         RETURN true;
                     END $$;
                 GRANT USAGE ON SCHEMA p21d_slow TO rustbase_observer;
                 CREATE TABLE p21d_slow.rows (id integer PRIMARY KEY, note text);
                 INSERT INTO p21d_slow.rows VALUES (1, 'one');
                 ALTER TABLE p21d_slow.rows ENABLE ROW LEVEL SECURITY;
                 CREATE POLICY slow ON p21d_slow.rows FOR SELECT TO rustbase_reader
                     USING (p21d_slow.slow_values());
                 GRANT SELECT ON p21d_slow.rows TO rustbase_reader;",
            )
            .await
            .unwrap();
        let endpoint = fixture_endpoint();
        let observer = observe::connect(
            endpoint.port,
            endpoint.ca_file.as_deref().unwrap(),
            &fixture_password(),
            "rustbase_schema",
        )
        .await
        .unwrap();
        let session = connect().await;
        let pid = backend_pid(&session).await;
        let table = table_in(&session, "p21d_slow", "rows").clone();
        let page = session.reader.load_page(&table, 0).await.unwrap();
        let request = page.value_request(0, 1, ValueLimit::Inline).unwrap();

        // The deadline.
        let started = std::time::Instant::now();
        let error = session
            .reader
            .supervised(Deadline::after(Duration::from_secs(1)), None, Budget::Foreground, async |client, halt| {
                read_value(client, &session.reader.metadata, &request, halt).await
            })
            .await
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
        assert!(
            matches!(
                error.kind,
                ReadKind::TimedOut { .. } | ReadKind::StoppedAndClosed { timed_out: Some(_) }
            ),
            "{error:?}"
        );
        await_backend(&observer, pid, "stopped the load", |activity| {
            activity.is_none_or(|activity| !activity.running("rustbase_value"))
        })
        .await;
        let session = if error.reconnect {
            connect().await
        } else {
            // Recovered: the same session reads on.
            assert_eq!(session.reader.load_page(&table, 0).await.unwrap().row_count(), 1);
            session
        };

        // Stop.
        let pid = backend_pid(&session).await;
        let page = session.reader.load_page(&table, 0).await.unwrap();
        let request = page.value_request(0, 1, ValueLimit::Inline).unwrap();
        let (stop, stopped) = oneshot::channel();
        let (result, ()) = tokio::join!(session.reader.load_value(&request, Some(stopped)), async {
            await_backend(&observer, pid, "ran the load", running("rustbase_value")).await;
            stop.send(()).unwrap();
        });
        let error = result.unwrap_err();
        assert!(
            matches!(error.kind, ReadKind::Stopped | ReadKind::StoppedAndClosed { timed_out: None }),
            "{error:?}"
        );
        await_backend(&observer, pid, "stopped the load", |activity| {
            activity.is_none_or(|activity| !activity.running("rustbase_value"))
        })
        .await;
        if !error.reconnect {
            assert_eq!(session.reader.load_page(&table, 0).await.unwrap().row_count(), 1);
        }
    });
}

/// Keyless tables keep their bounded, unordered preview, read-only; the
/// key's memory on a page is a few flat buffers.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn keyless_tables_stay_read_only_and_keys_stay_small() {
    runtime().unwrap().block_on(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "CREATE SCHEMA p21d_shapes;
                 GRANT USAGE ON SCHEMA p21d_shapes TO rustbase_reader;
                 CREATE TABLE p21d_shapes.keyless (note text);
                 INSERT INTO p21d_shapes.keyless SELECT 'n' || i FROM generate_series(1, 150) i;
                 CREATE TABLE p21d_shapes.simple (id bigint PRIMARY KEY, note text);
                 INSERT INTO p21d_shapes.simple SELECT i, 'n' || i FROM generate_series(1, 150) i;
                 CREATE TABLE p21d_shapes.composite (a int, b uuid, c text, note text, PRIMARY KEY (a, b, c));
                 INSERT INTO p21d_shapes.composite
                     SELECT i, ('00000000-0000-4000-8000-' || lpad(to_hex(i), 12, '0'))::uuid,
                            'code-' || i, 'n' FROM generate_series(1, 150) i;
                 GRANT SELECT ON ALL TABLES IN SCHEMA p21d_shapes TO rustbase_reader;",
            )
            .await
            .unwrap();
        let session = connect().await;
        let keyless = table_in(&session, "p21d_shapes", "keyless").clone();
        let page = session.reader.load_page(&keyless, 0).await.unwrap();
        assert!(!page.ordered && !page.has_more && page.row_count() == 100);
        assert_eq!(page.read_only(), Some(ReadOnlyReason::NoPrimaryKey));
        assert_eq!(page.row_key(0), Err(ReadOnlyReason::NoPrimaryKey));
        assert!(page.value_request(0, 0, ValueLimit::Inline).is_err());
        assert_eq!(page.key_bytes(), 0);
        for (name, parts) in [("simple", 1), ("composite", 3)] {
            let table = table_in(&session, "p21d_shapes", name).clone();
            let page = session.reader.load_page(&table, 0).await.unwrap();
            let owned: usize = (0..page.row_count())
                .map(|row| page.row_key(row).unwrap().heap_bytes())
                .sum();
            assert_eq!(page.row_key(0).unwrap().parts().len(), parts);
            eprintln!(
                "{name} key ({parts} parts), 100 rows: page keeps {} B; \
                 100 owned RowKeys would hold {owned} B",
                page.key_bytes()
            );
            assert!(page.key_bytes() < 12 * 1024);
        }
    });
}

/// Traditional inheritance: a parent's primary key does not span its
/// children, whose rows reading the parent also returns, so two rows can
/// have the same key. Such a parent is browsable but has no identity, and
/// a key issued before a child appeared is refused afterwards. Without
/// children again, identity comes back.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn traditional_inheritance_parents_have_no_identity() {
    runtime().unwrap().block_on(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "CREATE SCHEMA p21d_inherit;
                 GRANT USAGE ON SCHEMA p21d_inherit TO rustbase_reader;
                 CREATE TABLE p21d_inherit.base (id int PRIMARY KEY, payload text);
                 INSERT INTO p21d_inherit.base VALUES (1, 'base row'), (2, 'only base');
                 CREATE TABLE p21d_inherit.heir (id int NOT NULL, payload text);
                 INSERT INTO p21d_inherit.heir VALUES (1, 'heir row');
                 GRANT SELECT ON p21d_inherit.base, p21d_inherit.heir TO rustbase_reader;",
            )
            .await
            .unwrap();
        let session = connect().await;
        let reader = &session.reader;
        let base = table_in(&session, "p21d_inherit", "base").clone();
        let payload = |page: &TablePage, row: usize| page.cell(row, 1);

        // No children yet: an ordinary keyed table. A key is issued.
        let before = reader.load_page(&base, 0).await.unwrap();
        assert_eq!(before.read_only(), None);
        let issued = before.value_request(0, 1, ValueLimit::Inline).unwrap();
        assert_eq!(before.row_key(0).unwrap().parts()[0].as_str(), "1");

        // `heir` becomes a child holding the same key with another payload.
        owner
            .batch_execute("ALTER TABLE p21d_inherit.heir INHERIT p21d_inherit.base")
            .await
            .unwrap();
        let page = reader.load_page(&base, 0).await.unwrap();
        assert_eq!(page.row_count(), 3, "the child's row is browsed too");
        let ones: Vec<_> = (0..3)
            .filter(|&row| page.cell(row, 0) == Cell::Text("1".into()))
            .collect();
        assert_eq!(ones.len(), 2, "two rows with the key 1");
        let mut shown: Vec<_> = ones.iter().map(|&row| payload(&page, row)).collect();
        shown.sort_by_key(|cell| cell.raw().into_owned());
        assert_eq!(
            shown,
            [Cell::Text("base row".into()), Cell::Text("heir row".into())]
        );
        assert_eq!(page.read_only(), Some(ReadOnlyReason::InheritanceParent));
        for row in 0..3 {
            assert_eq!(page.row_key(row), Err(ReadOnlyReason::InheritanceParent));
            assert!(page.value_request(row, 1, ValueLimit::Inline).is_err());
        }
        // The key issued before is refused now, by the same check.
        let error = reader.load_value(&issued, None).await.unwrap_err();
        assert!(
            error.message.contains("inheritance changed"),
            "{}",
            error.message
        );

        // Negative control: unchecked, the issued key matches both rows,
        // and once one of them is gone it names the other row, silently.
        {
            let client = reader.client.lock().await;
            let begin = format!("{BEGIN}; {PINNED_SETTINGS}");
            let both = value_flight(&client, &begin, &issued).await.unwrap();
            assert_eq!(both[0].len(), 2, "the key matched two rows");
            owner
                .batch_execute("DELETE FROM ONLY p21d_inherit.base WHERE id = 1")
                .await
                .unwrap();
            let one = value_flight(&client, &begin, &issued).await.unwrap();
            assert_eq!(one[0].len(), 1);
            assert_eq!(one[0][0].get(0), Some("heir row"), "another row's value");
            assert!(
                !issued.meta.matches(&one[2]),
                "only the inheritance flag differs"
            );
        }
        let error = reader.load_value(&issued, None).await.unwrap_err();
        assert!(
            error.message.contains("inheritance changed"),
            "{}",
            error.message
        );

        // A child created with the key: the same.
        owner
            .batch_execute(
                "INSERT INTO p21d_inherit.base VALUES (1, 'base row');
                 CREATE TABLE p21d_inherit.later () INHERITS (p21d_inherit.base);
                 INSERT INTO p21d_inherit.later VALUES (2, 'later row');
                 GRANT SELECT ON p21d_inherit.later TO rustbase_reader;",
            )
            .await
            .unwrap();
        let page = reader.load_page(&base, 0).await.unwrap();
        assert_eq!(
            (page.row_count(), page.read_only()),
            (4, Some(ReadOnlyReason::InheritanceParent))
        );
        // A child is a table of its own: here without a primary key, as
        // children do not inherit one.
        let heir = table_in(&session, "p21d_inherit", "heir").clone();
        let page = reader.load_page(&heir, 0).await.unwrap();
        assert_eq!(page.read_only(), Some(ReadOnlyReason::NoPrimaryKey));

        // Every child detached or dropped: identity again.
        owner
            .batch_execute(
                "ALTER TABLE p21d_inherit.heir NO INHERIT p21d_inherit.base;
                 DROP TABLE p21d_inherit.later;",
            )
            .await
            .unwrap();
        let page = reader.load_page(&base, 0).await.unwrap();
        assert_eq!((page.row_count(), page.read_only()), (2, None));
        assert_eq!(
            text(load(&session, &page, 0, 1, ValueLimit::Inline).await),
            "base row"
        );
    });
}

/// Declarative partitioning keeps identity: a partitioned table's primary
/// key includes the partition key and holds across its partitions.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn declarative_partitions_keep_identity() {
    runtime().unwrap().block_on(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "CREATE SCHEMA p21d_parts;
                 GRANT USAGE ON SCHEMA p21d_parts TO rustbase_reader;
                 CREATE TABLE p21d_parts.readings (region text, id int, payload text,
                     PRIMARY KEY (region, id)) PARTITION BY LIST (region);
                 CREATE TABLE p21d_parts.readings_east PARTITION OF p21d_parts.readings FOR VALUES IN ('east');
                 CREATE TABLE p21d_parts.readings_west PARTITION OF p21d_parts.readings FOR VALUES IN ('west');
                 INSERT INTO p21d_parts.readings VALUES ('east', 1, 'east one'), ('west', 1, 'west one');
                 GRANT SELECT ON p21d_parts.readings, p21d_parts.readings_east TO rustbase_reader;",
            )
            .await
            .unwrap();
        let session = connect().await;
        let parent = table_in(&session, "p21d_parts", "readings").clone();
        let page = session.reader.load_page(&parent, 0).await.unwrap();
        assert_eq!((page.row_count(), page.read_only()), (2, None));
        let keys: Vec<Vec<String>> = (0..2)
            .map(|row| {
                let key = page.row_key(row).unwrap();
                key.parts().iter().map(|part| part.as_str().to_owned()).collect()
            })
            .collect();
        assert_eq!(keys, [["east", "1"], ["west", "1"]]);
        assert_eq!(text(load(&session, &page, 0, 2, ValueLimit::Inline).await), "east one");
        assert_eq!(text(load(&session, &page, 1, 2, ValueLimit::Inline).await), "west one");
        let east = table_in(&session, "p21d_parts", "readings_east").clone();
        let leaf = session.reader.load_page(&east, 0).await.unwrap();
        assert_eq!((leaf.row_count(), leaf.read_only()), (1, None));
        assert_eq!(text(load(&session, &leaf, 0, 2, ValueLimit::Inline).await), "east one");

        // Negative control: the parent's key holds across partitions, which
        // a traditional parent's does not (above): a second row with a key
        // already used is refused, from the parent and from a partition.
        for insert in [
            "INSERT INTO p21d_parts.readings VALUES ('east', 1, 'again')",
            "INSERT INTO p21d_parts.readings_east VALUES ('east', 1, 'again')",
        ] {
            let error = owner.batch_execute(insert).await.unwrap_err();
            assert_eq!(error.code().map(|code| code.code()), Some("23505"), "{insert}");
        }
        // One row gone after the page was read: missing, never the other.
        owner
            .batch_execute("DELETE FROM p21d_parts.readings WHERE region = 'east'")
            .await
            .unwrap();
        assert_eq!(
            load(&session, &page, 0, 2, ValueLimit::Inline).await.unwrap(),
            ValueOutcome::Missing
        );
        assert_eq!(text(load(&session, &page, 1, 2, ValueLimit::Inline).await), "west one");
    });
}
