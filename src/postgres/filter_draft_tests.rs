//! The filter builder's drafts against a real server (P2.1c.2).
//!
//! Each draft is built the way the popover builds it (`Draft`'s own
//! mutators, then `check`), applied through the app's read path as
//! `rustbase_reader`, and compared with PostgreSQL's complete
//! `WHERE … ORDER BY …` written by hand. The negative controls show that the
//! oracle would catch the mistakes the builder is designed to avoid: a
//! list split on commas, a flattened precedence, and an empty value read as
//! NULL.

use super::filter_tests::{check, oracle};
use super::keyset_tests::{ask, connect, on_a_large_stack, table_in};
use super::tests::owner;
use super::*;
use crate::postgres::browser::filter_draft::{Draft, Limit, Logic, Outcome};
use crate::postgres::filter::{Filter, Operator};
use crate::postgres::keyset::{Ordering as SortOrder, SortKey, Target};

const SCHEMA: &str = "
    CREATE SCHEMA p21c2_oracle;
    GRANT USAGE ON SCHEMA p21c2_oracle TO rustbase_reader;
    CREATE TABLE p21c2_oracle.t (
        id int PRIMARY KEY, n int, g int, label text, tags text[]);
    INSERT INTO p21c2_oracle.t
    SELECT i,
           CASE WHEN i % 7 = 0 THEN NULL ELSE i % 10 END,
           i % 4,
           CASE i % 8 WHEN 0 THEN NULL WHEN 1 THEN '' WHEN 2 THEN 'NULL'
                      WHEN 3 THEN 'it''s' WHEN 4 THEN 'a,b' WHEN 5 THEN '\"quoted\"'
                      WHEN 6 THEN 'Ünïcode 🦀' ELSE 'plain' END,
           CASE WHEN i % 5 = 0 THEN NULL
                WHEN i % 5 = 1 THEN '{}'
                ELSE ARRAY[(i % 3)::text, 'x,y'] END
    FROM generate_series(1, 120) AS i;
    GRANT SELECT ON ALL TABLES IN SCHEMA p21c2_oracle TO rustbase_reader;
";

fn attnum_of(meta: &TableMeta, name: &str) -> i16 {
    meta.columns
        .iter()
        .find(|column| column.name == name)
        .unwrap_or_else(|| panic!("no column {name}"))
        .attnum
}

/// Makes the row at `path` ask for `column operator text`, as the popover's
/// column picker, operator picker and value field do.
fn set(
    draft: &mut Draft,
    path: &[usize],
    meta: &TableMeta,
    column: &str,
    op: Operator,
    text: &str,
) {
    draft.set_column(path, attnum_of(meta, column), meta);
    draft.set_operator(path, op);
    let row = draft.row_mut(path).expect("a row");
    row.text = text.to_owned();
    row.empty = text.is_empty();
}

/// A new condition at the end of the group at `group`; its path.
fn add(
    draft: &mut Draft,
    group: &[usize],
    meta: &TableMeta,
    column: &str,
    op: Operator,
    text: &str,
) -> Vec<usize> {
    draft.add_condition(group, meta).unwrap();
    let index = draft.group_mut(group).unwrap().nodes.len() - 1;
    let mut path = group.to_vec();
    path.push(index);
    set(draft, &path, meta, column, op, text);
    path
}

/// Creates the shared schema once: the tests run in parallel, so the first
/// takes an advisory lock and the others find the schema in place.
async fn prepare(owner: &tokio_postgres::Client) {
    owner
        .batch_execute("SELECT pg_advisory_lock(21020)")
        .await
        .unwrap();
    let present = owner
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = 'p21c2_oracle')",
            &[],
        )
        .await
        .unwrap()
        .get::<_, bool>(0);
    if !present {
        owner.batch_execute(SCHEMA).await.unwrap();
    }
    owner
        .batch_execute("SELECT pg_advisory_unlock(21020)")
        .await
        .unwrap();
}

/// A list condition: each item is one whole value.
fn add_list(
    draft: &mut Draft,
    group: &[usize],
    meta: &TableMeta,
    column: &str,
    op: Operator,
    items: &[&str],
) -> Vec<usize> {
    // The first item is typed as the single value, which the list keeps.
    let path = add(draft, group, meta, column, Operator::Equal, items[0]);
    draft.set_operator(&path, op);
    for item in &items[1..] {
        assert!(draft.push_item(&path, (*item).to_owned()));
    }
    path
}

/// A new nested group in `parent`, with `logic`; its path. Its first
/// condition (at `path + [0]`) is the one the popover starts it with.
fn nest(draft: &mut Draft, parent: &[usize], meta: &TableMeta, logic: Logic) -> Vec<usize> {
    draft.add_group(parent, meta).unwrap();
    let index = draft.group_mut(parent).unwrap().nodes.len() - 1;
    let mut path = parent.to_vec();
    path.push(index);
    draft.set_logic(&path, logic);
    path
}

fn built(meta: &TableMeta, draft: &Draft) -> Filter {
    match draft.check(meta) {
        Outcome::Filter(filter) => filter,
        other => panic!("the draft is not a filter: {other:?}"),
    }
}

fn view(ordering: &SortOrder, filter: Option<&Filter>) -> ViewRequest {
    ViewRequest::new(ordering.clone(), filter.cloned())
}

async fn read_first(
    reader: &ReadConnection,
    table: &TableRef,
    view: &ViewRequest,
) -> Result<Vec<Vec<String>>, ReadError> {
    let page = reader
        .load_view(table, &ask(Target::Keyset(Seek::First), view, 500))
        .await?;
    Ok(super::keyset_tests::keys_of(&page))
}

const KEY: &str = "id::text";

#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn drafts_match_the_where_oracle() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            prepare(&owner).await;
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c2_oracle", "t");
            let meta = reader.load_page(&table, 0).await.unwrap().meta.clone();
            let (n, label) = (attnum_of(&meta, "n"), attnum_of(&meta, "label"));
            let orders = [
                (SortOrder::default(), "id"),
                (
                    SortOrder::by([
                        SortKey::descending(label).nulls_first(false),
                        SortKey::ascending(n).nulls_first(true),
                    ]),
                    "label DESC NULLS LAST, n ASC NULLS FIRST, id",
                ),
            ];
            use Operator::*;
            let mut cases: Vec<(&str, Draft, &str)> = Vec::new();
            let mut one = |name, build: &dyn Fn(&mut Draft), sql| {
                let mut draft = Draft::default();
                build(&mut draft);
                cases.push((name, draft, sql));
            };

            // Precedence is the groups', never the order they were typed in.
            one(
                "A and (B or C)",
                &|d| {
                    d.set_logic(&[], Logic::All);
                    add(d, &[], &meta, "n", Equal, "3");
                    let group = nest(d, &[], &meta, Logic::Any);
                    set(d, &[1, 0], &meta, "g", Equal, "1");
                    assert_eq!(group, [1]);
                    add(d, &group, &meta, "label", Equal, "plain");
                },
                "n = 3 AND (g = 1 OR label = 'plain')",
            );
            one(
                "(A and B) or C",
                &|d| {
                    d.set_logic(&[], Logic::Any);
                    let group = nest(d, &[], &meta, Logic::All);
                    set(d, &[0, 0], &meta, "n", Equal, "3");
                    add(d, &group, &meta, "g", Equal, "1");
                    add(d, &[], &meta, "label", Equal, "plain");
                },
                "(n = 3 AND g = 1) OR label = 'plain'",
            );
            // SQL NULL, the empty string and the text NULL are three things.
            one(
                "label is null",
                &|d| {
                    add(d, &[], &meta, "label", IsNull, "");
                },
                "label IS NULL",
            );
            one(
                "label is empty",
                &|d| {
                    add(d, &[], &meta, "label", Equal, "");
                },
                "label = ''",
            );
            one(
                "label is the word NULL",
                &|d| {
                    add(d, &[], &meta, "label", Equal, "NULL");
                },
                "label = 'NULL'",
            );
            // Quotes, commas and Unicode are the value, nothing else.
            one(
                "apostrophe",
                &|d| {
                    add(d, &[], &meta, "label", Equal, "it's");
                },
                "label = 'it''s'",
            );
            one(
                "double quotes",
                &|d| {
                    add(d, &[], &meta, "label", Equal, "\"quoted\"");
                },
                "label = '\"quoted\"'",
            );
            one(
                "unicode",
                &|d| {
                    add(d, &[], &meta, "label", Equal, "Ünïcode 🦀");
                },
                "label = 'Ünïcode 🦀'",
            );
            one(
                "contains a comma",
                &|d| {
                    add(
                        d,
                        &[],
                        &meta,
                        "label",
                        Contains { ignore_case: false },
                        "a,b",
                    );
                },
                "label LIKE '%a,b%'",
            );
            // A list is one whole value per item: commas stay inside.
            one(
                "list with embedded commas and quotes",
                &|d| {
                    add_list(
                        d,
                        &[],
                        &meta,
                        "label",
                        In,
                        &["a,b", "it's", "\"quoted\"", ""],
                    );
                },
                "label IN ('a,b', 'it''s', '\"quoted\"', '')",
            );
            one(
                "not in keeps NULL out",
                &|d| {
                    add_list(d, &[], &meta, "n", NotIn, &["1", "3"]);
                },
                "n NOT IN (1, 3)",
            );
            // Arrays are whole values too.
            one(
                "array equals",
                &|d| {
                    add(d, &[], &meta, "tags", Equal, "{0,\"x,y\"}");
                },
                "tags = ARRAY['0', 'x,y']",
            );
            one(
                "array in",
                &|d| {
                    add_list(
                        d,
                        &[],
                        &meta,
                        "tags",
                        In,
                        &["{0,\"x,y\"}", "{1,\"x,y\"}", "{}"],
                    );
                },
                "tags = ARRAY['0', 'x,y'] OR tags = ARRAY['1', 'x,y'] OR tags = '{}'",
            );
            one(
                "array contains all",
                &|d| {
                    add(d, &[], &meta, "tags", ContainsAll, "{\"x,y\"}");
                },
                "tags @> ARRAY['x,y']",
            );

            let mut sets = std::collections::HashMap::new();
            for (name, draft, sql) in &cases {
                let filter = built(&meta, draft);
                for (ordering, order) in &orders {
                    let expected = oracle(&owner, "p21c2_oracle.t", KEY, sql, order).await;
                    assert!(!expected.is_empty(), "{name} matches no row in this table");
                    let view = view(ordering, Some(&filter));
                    check(reader, &table, &view, &expected, &[7, 200], name).await;
                    sets.insert((*name, *order), expected);
                }
            }

            // Negative controls: each mistake changes the rows, so the
            // oracle comparison above would have failed on it.
            let differs = |a: &str, b: &str| sets[&(a, "id")] != sets[&(b, "id")];
            assert!(
                differs("A and (B or C)", "(A and B) or C"),
                "grouping matters: swapping it changes the rows"
            );
            assert!(differs("label is null", "label is empty"));
            assert!(differs("label is empty", "label is the word NULL"));
            assert!(differs("label is null", "label is the word NULL"));
            // A list split on commas would look for 'a' and 'b'.
            let split = oracle(
                &owner,
                "p21c2_oracle.t",
                KEY,
                "label IN ('a', 'b', 'it''s', '\"quoted\"', '')",
                "id",
            )
            .await;
            assert_ne!(split, sets[&("list with embedded commas and quotes", "id")]);
            // An empty value read as NULL would find the NULL rows instead.
            assert_ne!(
                oracle(&owner, "p21c2_oracle.t", KEY, "label IS NULL", "id").await,
                sets[&("label is empty", "id")]
            );
        }));
    });
}

#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn applying_and_clearing_a_filter_keep_the_sort_and_the_sort_keeps_the_filter() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE SCHEMA p21c2_both;
                     GRANT USAGE ON SCHEMA p21c2_both TO rustbase_reader;
                     CREATE TABLE p21c2_both.t (id int PRIMARY KEY, n int, g int, label text);
                     INSERT INTO p21c2_both.t
                     SELECT i, CASE WHEN i % 6 = 0 THEN NULL ELSE i % 5 END, i % 3,
                            CASE WHEN i % 4 = 0 THEN NULL ELSE 'L' || (i % 3) END
                     FROM generate_series(1, 90) AS i;
                     GRANT SELECT ON p21c2_both.t TO rustbase_reader;",
                )
                .await
                .unwrap();
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c2_both", "t");
            let meta = reader.load_page(&table, 0).await.unwrap().meta.clone();
            let ordering = SortOrder::by([
                SortKey::descending(attnum_of(&meta, "g")).nulls_first(false),
                SortKey::ascending(attnum_of(&meta, "n")).nulls_first(true),
                SortKey::descending(attnum_of(&meta, "label")).nulls_first(false),
            ]);
            let order = "g DESC NULLS LAST, n ASC NULLS FIRST, label DESC NULLS LAST, id";
            let mut draft = Draft::default();
            add(&mut draft, &[], &meta, "n", Operator::IsNotNull, "");
            add(&mut draft, &[], &meta, "label", Operator::IsNull, "");
            draft.set_logic(&[], Logic::Any);
            let filter = built(&meta, &draft);
            let filtered = view(&ordering, Some(&filter));
            let sorted_only = view(&ordering, None);
            let filter_only = view(&SortOrder::default(), Some(&filter));
            for (name, view, sql, order) in [
                (
                    "applied",
                    &filtered,
                    "n IS NOT NULL OR label IS NULL",
                    order,
                ),
                ("filter cleared", &sorted_only, "true", order),
                (
                    "sort cleared",
                    &filter_only,
                    "n IS NOT NULL OR label IS NULL",
                    "id",
                ),
            ] {
                let expected = oracle(&owner, "p21c2_both.t", KEY, sql, order).await;
                check(reader, &table, view, &expected, &[4, 100], name).await;
            }
            assert_ne!(filtered, sorted_only);
            assert_ne!(filtered, filter_only);
        }));
    });
}

#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn a_draft_the_server_rejects_leaves_the_session_and_never_echoes_the_value() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            prepare(&owner).await;
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c2_oracle", "t");
            let meta = reader.load_page(&table, 0).await.unwrap().meta.clone();

            // The builder cannot know an integer's text is not a number: the
            // server says so, and the message never holds the value.
            let secret = "secret-value-9c1e";
            let mut draft = Draft::default();
            add(&mut draft, &[], &meta, "n", Operator::Equal, secret);
            let rejected = view(&SortOrder::default(), Some(&built(&meta, &draft)));
            let error = read_first(reader, &table, &rejected).await.unwrap_err();
            assert_eq!(error.kind, ReadKind::InvalidView, "{}", error.message);
            assert!(!error.message.contains(secret), "{}", error.message);
            // The session is fine, and so is the previous view.
            let all = read_first(reader, &table, &view(&SortOrder::default(), None)).await;
            assert_eq!(all.unwrap().len(), 120);

            // What the builder itself refuses never reaches the server.
            let mut draft = Draft::default();
            let path = add(
                &mut draft,
                &[],
                &meta,
                "label",
                Operator::Equal,
                "bad\0value",
            );
            assert!(matches!(draft.check(&meta), Outcome::Invalid(_)));
            draft.row_mut(&path).unwrap().text = "fine".into();
            assert!(matches!(draft.check(&meta), Outcome::Filter(_)));
            let mut unfinished = Draft::default();
            unfinished.add_condition(&[], &meta).unwrap();
            assert!(matches!(unfinished.check(&meta), Outcome::Invalid(_)));
        }));
    });
}

#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn the_largest_supported_draft_applies_and_one_more_is_refused() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            prepare(&owner).await;
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c2_oracle", "t");
            let meta = reader.load_page(&table, 0).await.unwrap().meta.clone();

            // 32 conditions, four levels, and a list of 100 values:
            //   id IN (1..100) AND (g = 0 OR (n IS NOT NULL AND (n = 0 OR … 28 more)))
            let ids: Vec<String> = (1..=100).map(|id| id.to_string()).collect();
            let items: Vec<&str> = ids.iter().map(String::as_str).collect();
            let mut draft = Draft::default();
            draft.set_logic(&[], Logic::All);
            add_list(&mut draft, &[], &meta, "id", Operator::In, &items);
            let second = nest(&mut draft, &[], &meta, Logic::Any);
            set(&mut draft, &[1, 0], &meta, "g", Operator::Equal, "0");
            let third = nest(&mut draft, &second, &meta, Logic::All);
            set(&mut draft, &[1, 1, 0], &meta, "n", Operator::IsNotNull, "");
            let fourth = nest(&mut draft, &third, &meta, Logic::Any);
            set(&mut draft, &[1, 1, 1, 0], &meta, "n", Operator::Equal, "0");
            let mut sql_terms = vec!["n = 0".to_owned()];
            for k in 1..29 {
                let value = (k % 10).to_string();
                add(&mut draft, &fourth, &meta, "n", Operator::Equal, &value);
                sql_terms.push(format!("n = {value}"));
            }
            assert_eq!(draft.conditions(), 32);
            assert!(!draft.can_nest(&fourth));
            assert_eq!(draft.add_group(&fourth, &meta), Err(Limit::Depth));
            assert_eq!(draft.add_condition(&fourth, &meta), Err(Limit::Conditions));
            assert!(!draft.push_item(&[0], "101st".into()));

            let sql = format!(
                "id IN ({}) AND (g = 0 OR (n IS NOT NULL AND ({})))",
                ids.join(", "),
                sql_terms.join(" OR ")
            );
            let filter = built(&meta, &draft);
            let expected = oracle(&owner, "p21c2_oracle.t", KEY, &sql, "id").await;
            assert!(!expected.is_empty());
            check(
                reader,
                &table,
                &view(&SortOrder::default(), Some(&filter)),
                &expected,
                &[9, 200],
                "maximum complexity",
            )
            .await;
        }));
    });
}

#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn equal_drafts_are_one_view_and_different_groupings_are_never_shared() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            prepare(&owner).await;
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c2_oracle", "t");
            let meta = reader.load_page(&table, 0).await.unwrap().meta.clone();
            let draft = |outer: Logic| {
                let mut draft = Draft::default();
                draft.set_logic(&[], outer);
                add(&mut draft, &[], &meta, "n", Operator::Equal, "3");
                let group = nest(&mut draft, &[], &meta, Logic::Any);
                set(&mut draft, &[1, 0], &meta, "g", Operator::Equal, "1");
                add(&mut draft, &group, &meta, "label", Operator::Equal, "plain");
                view(&SortOrder::default(), Some(&built(&meta, &draft)))
            };
            // The same draft twice is the same view: a cached page of the
            // first is the second's.
            assert_eq!(draft(Logic::All), draft(Logic::All));
            // The same conditions under another operator are another view,
            // whose pages and cursors can never be taken for the first's.
            let (and, or) = (draft(Logic::All), draft(Logic::Any));
            assert_ne!(and, or);
            let a = read_first(reader, &table, &and).await.unwrap();
            let b = read_first(reader, &table, &or).await.unwrap();
            assert_ne!(a, b);
            // And a read of one view does not change the other's rows.
            assert_eq!(read_first(reader, &table, &and).await.unwrap(), a);
        }));
    });
}

#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn a_draft_made_before_a_schema_or_permission_change_is_refused() {
    on_a_large_stack(|| {
        runtime().unwrap().block_on(Box::pin(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE SCHEMA p21c2_guard;
                     GRANT USAGE ON SCHEMA p21c2_guard TO rustbase_reader;
                     CREATE TABLE p21c2_guard.t (id int PRIMARY KEY, price int, secret text);
                     INSERT INTO p21c2_guard.t VALUES (1, 10, 'a'), (2, 20, 'b');
                     GRANT SELECT ON p21c2_guard.t TO rustbase_reader;",
                )
                .await
                .unwrap();
            let session = connect().await;
            let reader = &session.reader;
            let table = table_in(&session, "p21c2_guard", "t");
            let first = reader.load_page(&table, 0).await.unwrap();
            let meta = first.meta.clone();
            let mut draft = Draft::default();
            add(&mut draft, &[], &meta, "price", Operator::Equal, "20");
            let filtered = view(&SortOrder::default(), Some(&built(&meta, &draft)));
            let guarded = || {
                let mut guarded = PageAsk::new(Target::Open, filtered.clone());
                guarded.expected_meta = Some(meta.clone());
                guarded
            };
            let page = reader.read_page(&table, &guarded(), None).await.unwrap();
            assert_eq!(page.cell(0, 0), Cell::Text("2".into()));

            // A rename keeps the attribute number: only the guard knows the
            // draft was made for another schema.
            owner
                .batch_execute("ALTER TABLE p21c2_guard.t RENAME COLUMN price TO cost")
                .await
                .unwrap();
            let stale = reader.read_page(&table, &guarded(), None).await;
            assert_eq!(stale.err().unwrap().kind, ReadKind::Rejected);
            // Without it the same attribute is the renamed column.
            let unguarded = PageAsk::new(Target::Open, filtered.clone());
            let page = reader.load_view(&table, &unguarded).await.unwrap();
            assert_eq!(page.cell(0, 0), Cell::Text("2".into()));

            // A column the role may no longer read is refused, naming no value.
            let mut secret = Draft::default();
            add(&mut secret, &[], &meta, "secret", Operator::Equal, "b");
            let secret = view(&SortOrder::default(), Some(&built(&meta, &secret)));
            owner
                .batch_execute(
                    "REVOKE SELECT ON p21c2_guard.t FROM rustbase_reader;
                     GRANT SELECT (id, cost) ON p21c2_guard.t TO rustbase_reader;",
                )
                .await
                .unwrap();
            let error = read_first(reader, &table, &secret).await.unwrap_err();
            assert_eq!(error.kind, ReadKind::InvalidView, "{}", error.message);
            assert!(!error.message.contains("'b'"), "{}", error.message);
        }));
    });
}
