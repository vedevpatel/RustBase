//! Column metadata of the tables a session reads, kept per session (P2.1a).
//!
//! A page read needs the table's readable columns, their types and its
//! primary key to build the row query. They used to be read before every
//! page, in a round trip of their own. Now each session keeps them, with the
//! row query built from them, for the tables it has read. They are never
//! trusted without a check: every page read reads them again *in the same
//! flight* as its rows, after the row statement (see `TablePage::load`), and
//! a read whose metadata no longer matches what built its query is
//! discarded and read again with the new metadata.
//!
//! - A change that committed before the row statement took its table lock
//!   (ALTER TABLE, DROP, a type change, GRANT or REVOKE on a column, a new
//!   primary key) is visible to the metadata statement that follows it, so
//!   the read is repeated. A change that lands between the two statements
//!   costs one extra read, never a stale page.
//! - The metadata is the table's, by oid, but the row query names the table.
//!   So the rows' own transaction also reads the name the table's oid has
//!   now, while the rows still hold their lock ([`TABLE_NAME_SQL`]): a table
//!   renamed and replaced under its old name, however alike, is not read as
//!   the original.
//! - Comparing is exact and allocates nothing (see [`TableMeta::matches`]).
//! - The cache belongs to the session's `ReadConnection`, so a reconnect, a
//!   replaced session, another database or another role starts empty. It is
//!   bounded ([`MAX_ENTRIES`], [`MAX_BYTES`]) and lives in memory only.

use std::sync::Arc;

use tokio_postgres::SimpleQueryRow;

use super::connection::{ReadError, ReadKind, TableRef};
use super::value::{MAX_KEY_BYTES, ReadOnlyReason};
use crate::grid::CellKind;

/// One row per readable column of table `oid`, in column order. Sent as text
/// in a simple query, with the reads' other statements (see
/// `connection::read_only`), so the oid is written into it.
pub(super) fn columns_sql(oid: u32) -> String {
    compact(&format!(
        "
    WITH primary_key AS (
        SELECT array_agg(k.attnum ORDER BY k.position) AS columns
        FROM pg_index i
        CROSS JOIN LATERAL unnest(i.indkey) WITH ORDINALITY AS k(attnum, position)
        WHERE i.indrelid = {oid}::oid AND i.indisprimary AND i.indisvalid
          AND k.position <= i.indnkeyatts
    ),
    -- A plain table that other tables inherit from: its primary key does
    -- not span the children, whose rows it also returns.
    inheritance AS (
        SELECT c.relkind = 'r'
               AND EXISTS (SELECT 1 FROM pg_inherits h WHERE h.inhparent = c.oid) AS parent
        FROM pg_class c WHERE c.oid = {oid}::oid
    )
    SELECT a.attname::text, coalesce(base.typcategory, t.typcategory) = 'N',
           array_position(primary_key.columns, a.attnum),
           coalesce(cardinality(primary_key.columns), 0),
           CASE WHEN t.typnamespace = 'pg_catalog'::regnamespace
                          AND t.typcategory <> 'A' AND a.atttypmod = -1
                THEN t.typname::text
                ELSE format_type(a.atttypid, a.atttypmod)
           END,
           CASE WHEN coalesce(base.typnamespace, t.typnamespace) = 'pg_catalog'::regnamespace
                THEN coalesce(base.typname, t.typname)::text
           END,
           a.attnum, a.atttypid,
           has_column_privilege(a.attrelid, 'xmin', 'SELECT'),
           inheritance.parent,
           a.attnotnull,
           -- Keyset paging (P2.1b.1) compares with pg_catalog's own
           -- operators, so it orders only by a type whose default btree
           -- operator class is built from them: the order ORDER BY uses is
           -- then the order the comparisons use. An extension type with
           -- operators of its own (citext) is not, and pages by OFFSET.
           -- The class ORDER BY picks: one for the type itself first, else
           -- one for enums, arrays or a type it is binary-coercible to.
           coalesce((
               SELECT NOT EXISTS (
                          SELECT 1 FROM pg_catalog.pg_amop ao
                          JOIN pg_catalog.pg_operator o ON o.oid = ao.amopopr
                          WHERE ao.amopfamily = oc.opcfamily
                            AND ao.amoplefttype = oc.opcintype
                            AND ao.amoprighttype = oc.opcintype
                            AND ao.amopstrategy IN (1, 3, 5)
                            AND o.oprnamespace <> 'pg_catalog'::pg_catalog.regnamespace)
               FROM pg_catalog.pg_opclass oc
               JOIN pg_catalog.pg_am am ON am.oid = oc.opcmethod AND am.amname = 'btree'
               WHERE oc.opcdefault
                 AND (oc.opcintype = coalesce(base.oid, t.oid)
                      OR (oc.opcintype = 'pg_catalog.anyenum'::pg_catalog.regtype
                          AND coalesce(base.typtype, t.typtype) = 'e')
                      OR (oc.opcintype = 'pg_catalog.anyarray'::pg_catalog.regtype
                          AND coalesce(base.typcategory, t.typcategory) = 'A')
                      OR EXISTS (
                          SELECT 1 FROM pg_catalog.pg_cast cast_
                          WHERE cast_.castsource = coalesce(base.oid, t.oid)
                            AND cast_.casttarget = oc.opcintype
                            AND cast_.castmethod = 'b' AND cast_.castcontext = 'i'))
               ORDER BY oc.opcintype = coalesce(base.oid, t.oid) DESC
               LIMIT 1
           ), false),
           -- What a filter (P2.1c.1) may do with the column: its type
           -- category, and the type its values are bound as (a domain's
           -- base type, so a filter value need not meet its constraints).
           coalesce(base.typcategory, t.typcategory), coalesce(base.oid, t.oid)
    FROM pg_attribute a
    JOIN pg_type t ON t.oid = a.atttypid
    LEFT JOIN LATERAL (
        WITH RECURSIVE bases AS (
            SELECT p.* FROM pg_type p WHERE p.oid = t.typbasetype
            UNION ALL
            SELECT p.* FROM pg_type p JOIN bases b ON p.oid = b.typbasetype
        )
        SELECT oid, typnamespace, typname, typcategory, typtype FROM bases WHERE typbasetype = 0
    ) base ON t.typtype = 'd'
    CROSS JOIN primary_key
    CROSS JOIN inheritance
    WHERE a.attrelid = {oid}::oid AND a.attnum > 0 AND NOT a.attisdropped
      AND has_column_privilege(a.attrelid, a.attnum, 'SELECT')
    ORDER BY a.attnum
"
    ))
}

/// `sql` without its `--` comments, each run of whitespace made one space.
/// The column query goes with every read (P2.1a), so its comments and
/// indentation would cost bytes every time. Only for SQL written here, whose
/// string literals hold neither `--` nor runs of whitespace.
fn compact(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    for line in sql.lines() {
        let code = line.split_once("--").map_or(line, |(code, _)| code);
        for word in code.split_whitespace() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
        }
    }
    out
}

/// The schema and name table `oid` has now: no row once it is dropped.
pub(super) fn table_name_sql(oid: u32) -> String {
    format!(
        "SELECT n.nspname, c.relname FROM pg_catalog.pg_class c \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE c.oid = {oid}::oid"
    )
}

/// Whether `rows`, from [`table_name_sql`], name `table` as the session
/// lists it: the table the row query read, by name, is the table whose oid
/// the metadata is for. Names are unique within a schema, so a table that
/// still has the name is the one the name finds.
pub(super) fn same_table(rows: &[SimpleQueryRow], table: &TableRef) -> bool {
    named(rows, table.schema(), table.name())
}

fn named(rows: &[SimpleQueryRow], schema: &str, name: &str) -> bool {
    match rows {
        [row] => row.get(0) == Some(schema) && row.get(1) == Some(name),
        _ => false,
    }
}

/// The cursor a value load reads through; see `TableMeta::value_cursor`.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "P2.1d is read-only groundwork; P2.1e is the first caller"
    )
)]
pub(super) const VALUE_CURSOR: &str = "rustbase_value";

/// The cursor a keyset page read reads through; see
/// `TableMeta::keyset_select`.
pub(super) const PAGE_CURSOR: &str = "rustbase_page";

/// Tables a session keeps metadata for.
pub(super) const MAX_ENTRIES: usize = 64;
/// Bytes a session's metadata may hold, by [`TableMeta::bytes`]. One table
/// larger than this is still kept, alone.
pub(super) const MAX_BYTES: usize = 1 << 20;

/// What the catalog says about one column, as [`columns_sql`] returns it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ColumnInfo<'a> {
    pub name: &'a str,
    pub type_name: &'a str,
    /// The base type's name when it is a system type, through domains.
    pub base_type: Option<&'a str>,
    pub numeric: bool,
    /// 1-based position in the primary key.
    pub key_position: Option<i32>,
    /// `pg_attribute.attnum`: stays with the column through renames, and a
    /// column dropped and added again under its name gets a new one.
    pub attnum: i16,
    /// `pg_attribute.atttypid`: the column's own type, a domain or an enum
    /// included.
    pub type_oid: u32,
    /// `pg_attribute.attnotnull`.
    pub not_null: bool,
    /// Whether keyset paging may order by it (see [`columns_sql`]).
    pub orderable: bool,
    /// `pg_type.typcategory`, of the base type through domains.
    pub category: Option<&'a str>,
    /// The base type's oid through domains; the column's own otherwise.
    pub base_oid: u32,
}

impl<'a> ColumnInfo<'a> {
    /// A row of [`columns_sql`], in the simple query protocol's text form.
    fn from_row(row: &'a SimpleQueryRow) -> Self {
        Self {
            name: row.get(0).unwrap_or_default(),
            numeric: row.get(1) == Some("t"),
            key_position: row.get(2).and_then(|position| position.parse().ok()),
            type_name: row.get(4).unwrap_or_default(),
            base_type: row.get(5),
            attnum: row
                .get(6)
                .and_then(|attnum| attnum.parse().ok())
                .unwrap_or(0),
            type_oid: row.get(7).and_then(|oid| oid.parse().ok()).unwrap_or(0),
            not_null: row.get(10) == Some("t"),
            orderable: row.get(11) == Some("t"),
            category: row.get(12),
            base_oid: row.get(13).and_then(|oid| oid.parse().ok()).unwrap_or(0),
        }
    }
}

/// What [`columns_sql`] says of the table as a whole, repeated on each row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct TableInfo {
    /// How many columns the primary key has, readable or not.
    pub key_len: i32,
    /// Whether the role may read `xmin`, the row version. A role granted
    /// only some columns may not.
    pub versioned: bool,
    /// A plain table with inheritance children. Its primary key holds only
    /// for its own rows, while reading it returns the children's too, so
    /// two rows can have the same key. Declarative partitioning is not
    /// this: a partitioned table's key holds across its partitions.
    pub inheritance_parent: bool,
}

impl TableInfo {
    fn from_rows(rows: &[SimpleQueryRow]) -> Self {
        let first = rows.first();
        Self {
            key_len: first
                .and_then(|row| row.get(3))
                .and_then(|len| len.parse().ok())
                .unwrap_or(0),
            versioned: first.and_then(|row| row.get(8)) == Some("t"),
            inheritance_parent: first.and_then(|row| row.get(9)) == Some("t"),
        }
    }
}

pub(super) struct Column {
    pub name: String,
    pub type_name: String,
    pub kind: CellKind,
    pub primary_key: bool,
    /// The rest of what the catalog said, to compare with later reads.
    base_type: Option<Box<str>>,
    numeric: bool,
    key_position: Option<i32>,
    pub attnum: i16,
    pub type_oid: u32,
    pub not_null: bool,
    pub orderable: bool,
    /// The type category, through domains (see [`ColumnInfo::category`]).
    category: Option<Box<str>>,
    /// The type a filter binds its values as (see [`ColumnInfo::base_oid`]).
    pub base_oid: u32,
}

impl Column {
    fn new(info: ColumnInfo<'_>) -> Self {
        Self {
            name: info.name.into(),
            type_name: info.type_name.into(),
            kind: CellKind::postgres(info.base_type, info.numeric),
            primary_key: info.key_position.is_some(),
            base_type: info.base_type.map(Into::into),
            numeric: info.numeric,
            key_position: info.key_position,
            attnum: info.attnum,
            type_oid: info.type_oid,
            not_null: info.not_null,
            orderable: info.orderable,
            category: info.category.map(Into::into),
            base_oid: info.base_oid,
        }
    }

    fn info(&self) -> ColumnInfo<'_> {
        ColumnInfo {
            name: &self.name,
            type_name: &self.type_name,
            base_type: self.base_type.as_deref(),
            numeric: self.numeric,
            key_position: self.key_position,
            attnum: self.attnum,
            type_oid: self.type_oid,
            not_null: self.not_null,
            orderable: self.orderable,
            category: self.category.as_deref(),
            base_oid: self.base_oid,
        }
    }

    /// The system base type's name, through domains, when it is one.
    pub fn base_type(&self) -> Option<&str> {
        self.base_type.as_deref()
    }

    /// An array, directly or through domains.
    pub fn is_array(&self) -> bool {
        self.category.as_deref() == Some("A")
    }

    /// The column's complete text, as `source.<name>`: its type's text, but
    /// `character(n)` through its output function, so its padding survives
    /// (see `preview_expression`), and NULL kept apart from empty text.
    pub(super) fn full_text(&self, name: &str) -> String {
        if self.blank_padded() {
            format!(
                "CASE WHEN source.{name} IS NULL THEN NULL ELSE format('%s', source.{name}) END"
            )
        } else {
            format!("source.{name}::text")
        }
    }

    /// `character(n)`, directly or through domains: read through its output
    /// function so the padding survives (see `preview_expression`).
    fn blank_padded(&self) -> bool {
        self.base_type.as_deref() == Some("bpchar")
    }
}

/// A table's readable columns and the row query built from them.
pub(super) struct TableMeta {
    /// The table's oid: its identity, which its name is not.
    pub oid: u32,
    pub columns: Box<[Column]>,
    table: TableInfo,
    /// The primary key's columns, as indexes into `columns`, in the key's
    /// declared order. Empty when rows cannot be identified.
    pub key: Box<[usize]>,
    /// Why rows cannot be identified, when they cannot.
    pub read_only: Option<ReadOnlyReason>,
    /// The primary key's columns in declared order whenever the role can
    /// read them all (`ordered`), identified or not: what an OFFSET read
    /// orders by.
    key_order: Box<[usize]>,
    /// Rows come in primary key order, so OFFSET pages are stable. Then each
    /// row also brings its key, complete, its `xmin` and its key's size (see
    /// [`Self::build`]).
    pub ordered: bool,
    /// Rows per page.
    pub limit: usize,
    /// The row query, around its LIMIT and OFFSET (see [`Self::select`]).
    select_head: Box<str>,
    select_tail: Box<str>,
    /// The ` ORDER BY …` both end with (empty when unordered), which
    /// [`Self::view_select`] replaces.
    default_order: Box<str>,
    /// The table the query names, as the session's catalog listed it.
    schema: Box<str>,
    name: Box<str>,
}

impl TableMeta {
    /// Metadata from [`columns_sql`]'s rows for `table`.
    pub fn new(table: &TableRef, rows: &[SimpleQueryRow]) -> Result<Self, ReadError> {
        Self::build(
            table.oid(),
            table.schema(),
            table.name(),
            rows.iter()
                .map(ColumnInfo::from_row)
                .map(Column::new)
                .collect(),
            TableInfo::from_rows(rows),
        )
    }

    /// The row query: each column's preview, and for a table whose rows can
    /// be identified, three things more. Each key column is sent complete
    /// in its preview's place when the whole key is within
    /// [`MAX_KEY_BYTES`], so a short key costs no more bytes than its
    /// preview did. Then the row's `xmin`, then the key's size, measured on
    /// the server, so an oversized key is never sent and never taken for
    /// complete.
    pub(super) fn build(
        oid: u32,
        schema: &str,
        name: &str,
        columns: Box<[Column]>,
        table: TableInfo,
    ) -> Result<Self, ReadError> {
        let key_len = table.key_len;
        if columns.is_empty() {
            return Err(ReadError {
                message: "This table has no readable columns.".into(),
                reconnect: false,
                kind: ReadKind::Rejected,
            });
        }
        let mut key: Vec<_> = columns
            .iter()
            .enumerate()
            .filter_map(|(index, column)| column.key_position.map(|position| (position, index)))
            .collect();
        key.sort_unstable();
        let ordered = key_len > 0 && key.len() == key_len as usize;
        let read_only = if key_len == 0 {
            Some(ReadOnlyReason::NoPrimaryKey)
        } else if !ordered {
            Some(ReadOnlyReason::KeyNotReadable)
        } else if table.inheritance_parent {
            Some(ReadOnlyReason::InheritanceParent)
        } else if !table.versioned {
            Some(ReadOnlyReason::VersionNotReadable)
        } else {
            None
        };
        // The primary key's columns in declared order: what pages are
        // ordered by whenever the key is readable.
        let ordering: Vec<usize> = if ordered {
            key.iter().map(|&(_, index)| index).collect()
        } else {
            Vec::new()
        };
        // Rows are identified only with a complete key and their version.
        let identified = read_only.is_none();
        let key: Box<[usize]> = if identified {
            ordering.clone().into()
        } else {
            Box::default()
        };
        // Bound the number of cells as well as the per-cell preview. Regular
        // tables get 100 rows; very wide tables get smaller pages.
        let limit = (6_400 / columns.len()).clamp(1, 100);
        let names: Vec<_> = columns
            .iter()
            .map(|column| super::connection::identifier(&column.name))
            .collect();
        let previews = names
            .iter()
            .zip(columns.iter())
            .enumerate()
            .map(
                |(index, (name, column))| match key.iter().position(|&k| k == index) {
                    Some(part) => format!(
                        "CASE WHEN key_size.bytes <= {MAX_KEY_BYTES} THEN key_text.k{part} \
                     ELSE left(key_text.k{part}, {}) END",
                        super::connection::MAX_CELL_CHARS + 1
                    ),
                    None => super::connection::preview_expression(name, column.blank_padded()),
                },
            )
            .collect::<Vec<_>>()
            .join(", ");
        let order = if ordered {
            let keys = ordering
                .iter()
                .map(|&index| format!("source.{}", names[index]))
                .collect::<Vec<_>>()
                .join(", ");
            format!(" ORDER BY {keys}")
        } else {
            String::new()
        };
        // Apply the page boundary before formatting large values, so rows
        // skipped by OFFSET never pass through the text preview conversion.
        let readable_columns = names.join(", ");
        let relation = format!(
            "{}.{}",
            super::connection::identifier(schema),
            super::connection::identifier(name),
        );
        let (select_head, select_tail) = if identified {
            let texts = key
                .iter()
                .map(|&index| columns[index].full_text(&names[index]))
                .collect::<Vec<_>>()
                .join(", ");
            let parts = (0..key.len())
                .map(|part| format!("k{part}"))
                .collect::<Vec<_>>();
            let size = parts
                .iter()
                .map(|part| format!("octet_length(key_text.{part})"))
                .collect::<Vec<_>>()
                .join(" + ");
            (
                format!(
                    "SELECT {previews}, source.xmin::text, key_size.bytes FROM (
                SELECT {readable_columns}, source.xmin FROM {relation} AS source{order}"
                ),
                format!(
                    "\n             ) AS source
             CROSS JOIN LATERAL (SELECT {texts}) AS key_text({})
             CROSS JOIN LATERAL (SELECT {size}) AS key_size(bytes){order}",
                    parts.join(", ")
                ),
            )
        } else {
            (
                format!(
                    "SELECT {previews} FROM (
                SELECT {readable_columns} FROM {relation} AS source{order}"
                ),
                format!("\n             ) AS source{order}"),
            )
        };
        Ok(Self {
            oid,
            columns,
            table,
            key,
            read_only,
            key_order: ordering.into(),
            ordered,
            limit,
            select_head: select_head.into(),
            select_tail: select_tail.into(),
            default_order: order.into(),
            schema: schema.into(),
            name: name.into(),
        })
    }

    /// Whether `other` was built from exactly the catalog rows this was: the
    /// same table, name, columns, key and flags. Two reads of an unchanged
    /// table give equal metadata even when the cache was rebuilt between
    /// them; any change a read would notice ([`Self::matches`]) makes them
    /// differ. Keyset cursors are valid only under the metadata they were
    /// read with.
    pub fn same_as(&self, other: &TableMeta) -> bool {
        self.oid == other.oid
            && self.schema == other.schema
            && self.name == other.name
            && self.matches_infos(other.table, other.columns.iter().map(Column::info))
    }

    /// The keyset page query (P2.1b.1), declared as [`PAGE_CURSOR`]: the
    /// rows of the table matching `predicate` (none: every row), in `order`,
    /// at most `fetch`, after passing over `skip` (a step across a page
    /// boundary whose row has no cursor goes from the nearest row that has
    /// one; `skip` is under a page). Only for a table whose rows can be
    /// identified.
    ///
    /// Each row is laid out as [`Self::select`]'s, previews, `xmin` and the
    /// key's size, so pages read either way decode alike. `sort` lists the
    /// sort columns, as indexes into `columns`, in sort order: when they are
    /// not exactly the key's columns, each row also brings their combined
    /// size (`cursor_size`), and a sort column outside the key is sent
    /// complete in its preview's place whenever that size is within
    /// [`MAX_KEY_BYTES`], as the key is. Returns the SQL and the index of
    /// the size column that bounds the row's cursor.
    ///
    /// The predicate's values are `$n` parameters (see `keyset`); nothing
    /// else reaches this text but identifiers and integers.
    pub fn keyset_select(
        &self,
        sort: &[usize],
        branches: &[String],
        order: &str,
        fetch: usize,
        skip: usize,
    ) -> (String, usize) {
        debug_assert!(self.read_only.is_none(), "keyset needs identified rows");
        let names: Vec<_> = self
            .columns
            .iter()
            .map(|column| super::connection::identifier(&column.name))
            .collect();
        let width = self.columns.len();
        let mut sorted_key: Vec<usize> = self.key.to_vec();
        sorted_key.sort_unstable();
        let mut sorted_sort: Vec<usize> = sort.to_vec();
        sorted_sort.sort_unstable();
        // Sort columns outside the key, in sort order, each once.
        let mut extra: Vec<usize> = Vec::new();
        for &column in sort {
            if !self.key.contains(&column) && !extra.contains(&column) {
                extra.push(column);
            }
        }
        let own_size = sorted_key != sorted_sort;
        let cut = super::connection::MAX_CELL_CHARS + 1;
        let previews = names
            .iter()
            .zip(self.columns.iter())
            .enumerate()
            .map(|(index, (name, column))| {
                if let Some(part) = self.key.iter().position(|&k| k == index) {
                    format!(
                        "CASE WHEN key_size.bytes <= {MAX_KEY_BYTES} THEN key_text.k{part} \
                         ELSE left(key_text.k{part}, {cut}) END"
                    )
                } else if let Some(part) = extra.iter().position(|&e| e == index) {
                    format!(
                        "CASE WHEN cursor_size.bytes <= {MAX_KEY_BYTES} THEN sort_text.s{part} \
                         ELSE left(sort_text.s{part}, {cut}) END"
                    )
                } else {
                    super::connection::preview_expression(name, column.blank_padded())
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let readable_columns = names.join(", ");
        let relation = format!(
            "{}.{}",
            super::connection::identifier(&self.schema),
            super::connection::identifier(&self.name),
        );
        let key_texts = self
            .key
            .iter()
            .map(|&index| self.columns[index].full_text(&names[index]))
            .collect::<Vec<_>>()
            .join(", ");
        let key_parts = (0..self.key.len())
            .map(|part| format!("k{part}"))
            .collect::<Vec<_>>()
            .join(", ");
        let key_size = (0..self.key.len())
            .map(|part| format!("octet_length(key_text.k{part})"))
            .collect::<Vec<_>>()
            .join(" + ");
        let offset = if skip > 0 {
            format!(" OFFSET {skip}")
        } else {
            String::new()
        };
        let branch = |predicate: &str, limit: usize| {
            format!(
                "SELECT {readable_columns}, source.xmin FROM {relation} AS source \
                 WHERE {predicate} ORDER BY {order} LIMIT {limit}"
            )
        };
        // One read of the relation, or several merged (`Strategy::Union`):
        // each branch reads at most as many rows as the page needs, in the
        // view's order, and the union is ordered and cut once more.
        let rows = match branches {
            [] => format!(
                "SELECT {readable_columns}, source.xmin FROM {relation} AS source \
                 ORDER BY {order} LIMIT {fetch}{offset}"
            ),
            [predicate] => format!("{}{offset}", branch(predicate, fetch)),
            _ => format!(
                "SELECT * FROM ({}) AS source ORDER BY {order} LIMIT {fetch}{offset}",
                branches
                    .iter()
                    .map(|predicate| format!("({})", branch(predicate, fetch + skip)))
                    .collect::<Vec<_>>()
                    .join(" UNION ALL ")
            ),
        };
        let mut sql = format!(
            "DECLARE {PAGE_CURSOR} NO SCROLL CURSOR FOR SELECT {previews}, source.xmin::text, \
             key_size.bytes{} FROM ({rows}) AS source \
             CROSS JOIN LATERAL (SELECT {key_texts}) AS key_text({key_parts}) \
             CROSS JOIN LATERAL (SELECT {key_size}) AS key_size(bytes)",
            if own_size { ", cursor_size.bytes" } else { "" },
        );
        if own_size {
            let texts = extra
                .iter()
                .map(|&index| self.columns[index].full_text(&names[index]))
                .collect::<Vec<_>>();
            if !texts.is_empty() {
                let parts = (0..extra.len())
                    .map(|part| format!("s{part}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                sql.push_str(&format!(
                    " CROSS JOIN LATERAL (SELECT {}) AS sort_text({parts})",
                    texts.join(", ")
                ));
            }
            // Exactly the sort columns' bytes, each counted once.
            let mut counted: Vec<usize> = Vec::new();
            let size = sort
                .iter()
                .filter(|&&column| {
                    let first = !counted.contains(&column);
                    counted.push(column);
                    first
                })
                .map(|&column| match self.key.iter().position(|&k| k == column) {
                    Some(part) => format!("coalesce(octet_length(key_text.k{part}), 0)"),
                    None => {
                        let part = extra.iter().position(|&e| e == column).expect("extra");
                        format!("coalesce(octet_length(sort_text.s{part}), 0)")
                    }
                })
                .collect::<Vec<_>>()
                .join(" + ");
            sql.push_str(&format!(
                " CROSS JOIN LATERAL (SELECT {size}) AS cursor_size(bytes)"
            ));
        }
        sql.push_str(&format!(" ORDER BY {order}"));
        (sql, if own_size { width + 2 } else { width + 1 })
    }

    /// The OFFSET row query of a view that is not the default one (P2.1c.1),
    /// for a table keyset cannot page: [`Self::select`]'s rows and layout,
    /// with `predicate` (the filter; `$n` parameters) and `order` (the
    /// ordering asked for and the key, when readable) in place of the key's
    /// order. Declared as [`PAGE_CURSOR`], so the filter's values are bound
    /// inside the read-only transaction, as keyset reads bind theirs.
    pub fn view_select(
        &self,
        predicate: Option<&str>,
        order: Option<&str>,
        fetch: usize,
        offset: usize,
    ) -> String {
        let filter = predicate.map_or_else(String::new, |p| format!(" WHERE {p}"));
        let order = order.map_or_else(String::new, |order| format!(" ORDER BY {order}"));
        let head = self
            .select_head
            .strip_suffix(self.default_order.as_ref())
            .expect("the head ends with the default order");
        let tail = self
            .select_tail
            .strip_suffix(self.default_order.as_ref())
            .expect("the tail ends with the default order");
        format!(
            "DECLARE {PAGE_CURSOR} NO SCROLL CURSOR FOR {head}{filter}{order} \
             LIMIT {fetch} OFFSET {offset}{tail}{order}"
        )
    }

    /// Declares [`VALUE_CURSOR`] over the row whose key is `$1`, `$2` … (in
    /// key order, typed text of each key column's type), selecting column
    /// `column`'s complete text when it is at most `limit` bytes, its size,
    /// the row's `xmin` and its key as text, to compare with the key asked
    /// for. At most two rows, so that more than one is noticed.
    ///
    /// A cursor, because DECLARE can only run inside a transaction block:
    /// sent as its own message after the read-only transaction's START, it
    /// refuses to run when that START failed, instead of reading outside it
    /// (see `connection::read_only`). Equality is `pg_catalog`'s, whatever
    /// the search path. Values reach the server only as parameters.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "P2.1d is read-only groundwork; P2.1e is the first caller"
        )
    )]
    pub fn value_cursor(&self, column: usize, limit: usize) -> String {
        let names: Vec<_> = self
            .columns
            .iter()
            .map(|column| super::connection::identifier(&column.name))
            .collect();
        let keys = self
            .key
            .iter()
            .map(|&index| self.columns[index].full_text(&names[index]))
            .collect::<Vec<_>>()
            .join(", ");
        let predicate = self
            .key
            .iter()
            .enumerate()
            .map(|(part, &index)| {
                format!(
                    "source.{} OPERATOR(pg_catalog.=) ${}",
                    names[index],
                    part + 1
                )
            })
            .collect::<Vec<_>>()
            .join(" AND ");
        format!(
            "DECLARE {VALUE_CURSOR} NO SCROLL CURSOR FOR \
             SELECT CASE WHEN octet_length(full_value.content) <= {limit} \
                         THEN full_value.content END, \
                    octet_length(full_value.content), source.xmin::text, {keys} \
             FROM {}.{} AS source \
             CROSS JOIN LATERAL (SELECT {}) AS full_value(content) \
             WHERE {predicate} LIMIT 2",
            super::connection::identifier(&self.schema),
            super::connection::identifier(&self.name),
            self.columns[column].full_text(&names[column]),
        )
    }

    /// Whether `rows`, from [`table_name_sql`] for [`Self::oid`], name the
    /// table this metadata's queries name.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "P2.1d is read-only groundwork; P2.1e is the first caller"
        )
    )]
    pub fn named_by(&self, rows: &[SimpleQueryRow]) -> bool {
        named(rows, &self.schema, &self.name)
    }

    /// The primary key's columns, in declared order, when the role can read
    /// them all; empty otherwise.
    pub fn key_columns(&self) -> &[usize] {
        &self.key_order
    }

    /// Key columns' type oids, in key order.
    pub fn key_types(&self) -> Box<[u32]> {
        self.key
            .iter()
            .map(|&index| self.columns[index].type_oid)
            .collect()
    }

    /// The row query for `fetch` rows from `offset`. The bounds are written
    /// into it, as the simple query protocol takes no parameters; they are
    /// integers, so nothing a server or a user named reaches the SQL text
    /// but through [`identifier`](super::connection::identifier).
    pub fn select(&self, fetch: usize, offset: usize) -> String {
        format!(
            "{} LIMIT {fetch} OFFSET {offset}{}",
            self.select_head, self.select_tail
        )
    }

    /// Whether `rows`, from [`columns_sql`], describe exactly these columns:
    /// the same names, types, base types and primary key, in the same order.
    /// Anything else, a column added, dropped, renamed, retyped, granted or
    /// revoked, or a key changed, would change the query or what the page
    /// shows. Borrows the rows' text, so a match allocates nothing.
    pub fn matches(&self, rows: &[SimpleQueryRow]) -> bool {
        self.matches_infos(
            TableInfo::from_rows(rows),
            rows.iter().map(ColumnInfo::from_row),
        )
    }

    fn matches_infos<'a>(
        &self,
        table: TableInfo,
        infos: impl ExactSizeIterator<Item = ColumnInfo<'a>>,
    ) -> bool {
        table == self.table
            && infos.len() == self.columns.len()
            && infos
                .zip(self.columns.iter())
                .all(|(info, column)| info == column.info())
    }

    /// Whether the row query names `table` as the session lists it.
    fn names(&self, table: &TableRef) -> bool {
        *self.schema == *table.schema() && *self.name == *table.name()
    }

    /// Heap bytes held, approximately: what the cache's byte bound counts.
    pub fn bytes(&self) -> usize {
        let columns: usize = self
            .columns
            .iter()
            .map(|column| {
                std::mem::size_of::<Column>()
                    + column.name.capacity()
                    + column.type_name.capacity()
                    + column.base_type.as_ref().map_or(0, |base| base.len())
                    + column
                        .category
                        .as_ref()
                        .map_or(0, |category| category.len())
            })
            .sum();
        std::mem::size_of::<Self>()
            + columns
            + self.key.len() * std::mem::size_of::<usize>()
            + self.select_head.len()
            + self.select_tail.len()
            + self.default_order.len()
            + self.schema.len()
            + self.name.len()
    }

    /// One `int8` primary key column, for the shell fixture's page.
    #[cfg(feature = "trace")]
    pub fn synthetic() -> Self {
        let id = Column::new(ColumnInfo {
            name: "id",
            type_name: "int8",
            base_type: Some("int8"),
            numeric: true,
            key_position: Some(1),
            attnum: 1,
            type_oid: 20,
            not_null: true,
            orderable: true,
            category: Some("N"),
            base_oid: 20,
        });
        let table = TableInfo {
            key_len: 1,
            versioned: true,
            inheritance_parent: false,
        };
        Self::build(0, "public", "synthetic", Box::new([id]), table).expect("one column")
    }
}

/// One column of a table made without a server, for the filter and view
/// unit tests: (name, system base type, type oid, category, primary key
/// position, NOT NULL, orderable).
#[cfg(test)]
pub(super) type TestColumn = (
    &'static str,
    &'static str,
    u32,
    &'static str,
    Option<i32>,
    bool,
    bool,
);

#[cfg(test)]
impl TableMeta {
    /// A table of `columns` (attnums from 1), identified by its primary key.
    pub fn for_test(columns: &[TestColumn]) -> Self {
        let key_len = columns.iter().filter(|column| column.4.is_some()).count() as i32;
        let columns = columns
            .iter()
            .enumerate()
            .map(
                |(index, &(name, base, type_oid, category, key_position, not_null, orderable))| {
                    Column::new(ColumnInfo {
                        name,
                        type_name: base,
                        base_type: Some(base),
                        numeric: category == "N",
                        key_position,
                        attnum: index as i16 + 1,
                        type_oid,
                        not_null,
                        orderable,
                        category: Some(category),
                        base_oid: type_oid,
                    })
                },
            )
            .collect();
        let table = TableInfo {
            key_len,
            versioned: true,
            inheritance_parent: false,
        };
        Self::build(42, "public", "t", columns, table).expect("columns")
    }
}

/// What a session's metadata cache has done, for tests and the benchmark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct CacheStats {
    /// Reads that found the table's metadata.
    pub hits: u64,
    /// Reads that had to read it first.
    pub misses: u64,
    /// Entries dropped because a read found them changed, or failed.
    pub invalidations: u64,
    /// Entries dropped to stay within the bounds.
    pub evictions: u64,
    pub entries: usize,
    pub bytes: usize,
}

struct Entry {
    oid: u32,
    meta: Arc<TableMeta>,
    bytes: usize,
    used: u64,
}

/// A session's table metadata, least recently used first out. Used under
/// the session's client lock, so reads never race on it.
#[derive(Default)]
pub(super) struct MetadataCache {
    entries: Vec<Entry>,
    clock: u64,
    bytes: usize,
    /// Read by tests and the latency benchmark only.
    #[cfg_attr(not(test), allow(dead_code))]
    stats: CacheStats,
}

impl MetadataCache {
    /// The metadata of `table`, counted as a hit or a miss.
    pub fn get(&mut self, table: &TableRef) -> Option<Arc<TableMeta>> {
        self.clock += 1;
        let clock = self.clock;
        match self
            .entries
            .iter_mut()
            .find(|entry| entry.oid == table.oid() && entry.meta.names(table))
        {
            Some(entry) => {
                entry.used = clock;
                self.stats.hits += 1;
                Some(entry.meta.clone())
            }
            None => {
                self.stats.misses += 1;
                None
            }
        }
    }

    /// The metadata kept for `table`, without counting a hit or a miss or
    /// marking it used: what the page cache (P2.1b.2) compares a cached
    /// page's metadata with before showing it.
    pub fn peek(&self, table: &TableRef) -> Option<Arc<TableMeta>> {
        self.entries
            .iter()
            .find(|entry| entry.oid == table.oid() && entry.meta.names(table))
            .map(|entry| entry.meta.clone())
    }

    /// Keeps `meta` for table `oid`, replacing what was kept, then drops the
    /// least recently used others until within the bounds.
    pub fn insert(&mut self, oid: u32, meta: Arc<TableMeta>) {
        self.clock += 1;
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.oid == oid)
            && Arc::ptr_eq(&entry.meta, &meta)
        {
            entry.used = self.clock;
            return;
        }
        self.remove(oid);
        let bytes = meta.bytes();
        self.bytes += bytes;
        self.entries.push(Entry {
            oid,
            meta,
            bytes,
            used: self.clock,
        });
        while self.entries.len() > MAX_ENTRIES || (self.bytes > MAX_BYTES && self.entries.len() > 1)
        {
            // The newest entry has the latest clock, so it is never chosen.
            let (oldest, _) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.used)
                .expect("more than one entry");
            let entry = self.entries.swap_remove(oldest);
            self.bytes -= entry.bytes;
            self.stats.evictions += 1;
        }
    }

    /// Drops the metadata of table `oid`, if any was kept.
    pub fn invalidate(&mut self, oid: u32) {
        if self.remove(oid) {
            self.stats.invalidations += 1;
        }
    }

    fn remove(&mut self, oid: u32) -> bool {
        match self.entries.iter().position(|entry| entry.oid == oid) {
            Some(index) => {
                let entry = self.entries.swap_remove(index);
                self.bytes -= entry.bytes;
                true
            }
            None => false,
        }
    }

    #[cfg(test)]
    pub fn stats(&self) -> CacheStats {
        CacheStats {
            entries: self.entries.len(),
            bytes: self.bytes,
            ..self.stats
        }
    }

    /// Forgets every entry, keeping the counts: the negative control for
    /// the round-trip checks.
    #[cfg(test)]
    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info<'a>(name: &'a str, type_name: &'a str, key: Option<i32>) -> ColumnInfo<'a> {
        ColumnInfo {
            name,
            type_name,
            base_type: Some(type_name),
            numeric: type_name == "int4",
            key_position: key,
            attnum: 1,
            type_oid: 25,
            not_null: key.is_some(),
            orderable: true,
            category: Some(if type_name == "int4" { "N" } else { "S" }),
            base_oid: 25,
        }
    }

    fn table_meta(schema: &str, name: &str, infos: &[ColumnInfo<'_>], key_len: i32) -> TableMeta {
        let table = TableInfo {
            key_len,
            versioned: true,
            inheritance_parent: false,
        };
        TableMeta::build(
            7,
            schema,
            name,
            infos.iter().copied().map(Column::new).collect(),
            table,
        )
        .unwrap()
    }

    fn orders() -> [ColumnInfo<'static>; 3] {
        [
            info("id", "int4", Some(1)),
            info("label", "text", None),
            info("code", "bpchar", None),
        ]
    }

    #[test]
    fn the_column_query_is_sent_without_comments_or_indentation() {
        let sql = columns_sql(42);
        assert!(!sql.contains("--") && !sql.contains("  ") && !sql.contains('\n'));
        assert!(sql.starts_with("WITH primary_key AS ( SELECT array_agg"));
        assert!(sql.contains("i.indrelid = 42::oid") && sql.ends_with("ORDER BY a.attnum"));
        assert_eq!(
            compact("SELECT 1 -- one\n  FROM t -- table\n\n WHERE x = 'a b'"),
            "SELECT 1 FROM t WHERE x = 'a b'"
        );
    }

    #[test]
    fn builds_the_row_query_with_its_bounds_written_in() {
        let meta = table_meta("Demo Space", "a\"b", &orders(), 1);
        assert!(meta.ordered);
        assert_eq!(meta.limit, 100);
        // P2.1a's query, with the key sent complete in its preview's place
        // when it fits, then `xmin` and the key's size.
        assert_eq!(
            meta.select(101, 200),
            "SELECT CASE WHEN key_size.bytes <= 8192 THEN key_text.k0 \
             ELSE left(key_text.k0, 513) END, left(source.\"label\"::text, 513), \
             left(CASE WHEN source.\"code\" IS NULL THEN NULL ELSE format('%s', source.\"code\") \
             END, 513), source.xmin::text, key_size.bytes FROM (
                SELECT \"id\", \"label\", \"code\", source.xmin FROM \"Demo Space\".\"a\"\"b\" \
             AS source ORDER BY source.\"id\" LIMIT 101 OFFSET 200
             ) AS source
             CROSS JOIN LATERAL (SELECT source.\"id\"::text) AS key_text(k0)
             CROSS JOIN LATERAL (SELECT octet_length(key_text.k0)) AS key_size(bytes) \
             ORDER BY source.\"id\""
        );
        assert_eq!((meta.key.as_ref(), meta.read_only), (&[0][..], None));
        // A keyless table's query is the one main sent, with `$1` and `$2`
        // replaced by the bounds: no keys, no `xmin`.
        let keyless = table_meta("s", "t", &orders()[1..], 0);
        assert_eq!(
            keyless.select(101, 0),
            "SELECT left(source.\"label\"::text, 513), \
             left(CASE WHEN source.\"code\" IS NULL THEN NULL ELSE format('%s', source.\"code\") \
             END, 513) FROM (
                SELECT \"label\", \"code\" FROM \"s\".\"t\" AS source LIMIT 101 OFFSET 0
             ) AS source"
        );
        assert_eq!(keyless.read_only, Some(ReadOnlyReason::NoPrimaryKey));
        // A role that may not read `xmin` gets P2.1a's ordered query: no
        // identity, the same order.
        let unversioned = TableMeta::build(
            7,
            "s",
            "t",
            orders().iter().copied().map(Column::new).collect(),
            TableInfo {
                key_len: 1,
                versioned: false,
                inheritance_parent: false,
            },
        )
        .unwrap();
        assert_eq!(
            unversioned.select(101, 0),
            "SELECT left(source.\"id\"::text, 513), left(source.\"label\"::text, 513), \
             left(CASE WHEN source.\"code\" IS NULL THEN NULL ELSE format('%s', source.\"code\") \
             END, 513) FROM (
                SELECT \"id\", \"label\", \"code\" FROM \"s\".\"t\" AS source \
             ORDER BY source.\"id\" LIMIT 101 OFFSET 0
             ) AS source ORDER BY source.\"id\""
        );
        assert!(unversioned.ordered && unversioned.key.is_empty());
        assert_eq!(
            unversioned.read_only,
            Some(ReadOnlyReason::VersionNotReadable)
        );
        // A key that is not fully readable leaves the table unordered.
        let partial = table_meta("s", "t", &orders(), 2);
        assert!(!partial.ordered && !partial.select(1, 0).contains("ORDER BY"));
        assert!(!partial.select(1, 0).contains("xmin") && partial.key.is_empty());
        assert_eq!(partial.read_only, Some(ReadOnlyReason::KeyNotReadable));
        // Wide tables get smaller pages.
        let names: Vec<String> = (0..128).map(|n| format!("c{n}")).collect();
        let wide: Vec<_> = names.iter().map(|n| info(n, "text", None)).collect();
        assert_eq!(table_meta("s", "t", &wide, 0).limit, 50);
        let empty = TableMeta::build(7, "s", "t", Box::new([]), TableInfo::default());
        assert!(matches!(empty, Err(error) if error.kind == ReadKind::Rejected));
    }

    #[test]
    fn any_change_to_the_columns_is_a_mismatch() {
        let cached = table_meta("s", "t", &orders(), 1);
        let same = orders();
        let table = |key_len| TableInfo {
            key_len,
            versioned: true,
            inheritance_parent: false,
        };
        assert!(cached.matches_infos(table(1), same.iter().copied()));

        let mut changes: Vec<(&str, Vec<ColumnInfo<'_>>, i32)> = Vec::new();
        let mut added = orders().to_vec();
        added.push(info("extra", "text", None));
        changes.push(("column added", added, 1));
        changes.push(("column dropped or revoked", orders()[..2].to_vec(), 1));
        let mut renamed = orders();
        renamed[1].name = "title";
        changes.push(("column renamed", renamed.to_vec(), 1));
        let mut retyped = orders();
        retyped[1].type_name = "character(8)";
        changes.push(("type changed", retyped.to_vec(), 1));
        let mut rebased = orders();
        rebased[2].base_type = Some("text");
        changes.push(("base type changed (padding)", rebased.to_vec(), 1));
        let mut numeric = orders();
        numeric[1].numeric = true;
        changes.push(("category changed", numeric.to_vec(), 1));
        let mut rekeyed = orders();
        rekeyed[0].key_position = None;
        rekeyed[1].key_position = Some(1);
        changes.push(("primary key moved", rekeyed.to_vec(), 1));
        changes.push(("key widened", orders().to_vec(), 2));
        let mut swapped = orders();
        swapped.swap(0, 1);
        changes.push(("columns reordered", swapped.to_vec(), 1));
        let mut renumbered = orders();
        renumbered[1].attnum = 9;
        changes.push(("column dropped and added again", renumbered.to_vec(), 1));
        let mut retyped_oid = orders();
        retyped_oid[0].type_oid = 20;
        changes.push(("type oid changed, same name", retyped_oid.to_vec(), 1));
        let inherited = TableInfo {
            inheritance_parent: true,
            ..table(1)
        };
        assert!(
            !cached.matches_infos(inherited, orders().iter().copied()),
            "a child added was not noticed"
        );
        for (what, infos, key_len) in changes {
            assert!(
                !cached.matches_infos(table(key_len), infos.iter().copied()),
                "{what} was not noticed"
            );
        }
    }

    fn table(oid: u32, name: &str) -> TableRef {
        TableRef::for_test(oid, "s", name)
    }

    #[test]
    fn counts_hits_misses_and_invalidations() {
        let mut cache = MetadataCache::default();
        let t = table(1, "t");
        assert!(cache.get(&t).is_none());
        let kept = Arc::new(table_meta("s", "t", &orders(), 1));
        cache.insert(1, kept.clone());
        assert!(Arc::ptr_eq(&cache.get(&t).unwrap(), &kept));
        // The same entry again changes nothing.
        cache.insert(1, kept.clone());
        assert_eq!(cache.stats().entries, 1);
        // The same oid under another name is not this entry.
        assert!(cache.get(&table(1, "renamed")).is_none());
        cache.invalidate(1);
        cache.invalidate(1);
        assert!(cache.get(&t).is_none());
        assert_eq!(
            cache.stats(),
            CacheStats {
                hits: 1,
                misses: 3,
                invalidations: 1,
                evictions: 0,
                entries: 0,
                bytes: 0,
            }
        );
    }

    #[test]
    fn stays_within_its_bounds_dropping_the_least_recently_used() {
        let mut cache = MetadataCache::default();
        let small = || Arc::new(table_meta("s", "t", &orders(), 1));
        for oid in 0..MAX_ENTRIES as u32 {
            cache.insert(oid, small());
        }
        // Reading table 0 makes table 1 the least recently used.
        assert!(cache.get(&table(0, "t")).is_some());
        cache.insert(1_000, small());
        let stats = cache.stats();
        assert_eq!((stats.entries, stats.evictions), (MAX_ENTRIES, 1));
        assert!(cache.get(&table(1, "t")).is_none());
        assert!(cache.get(&table(0, "t")).is_some());
        assert!(cache.get(&table(1_000, "t")).is_some());

        // Large tables: the byte bound holds, and the newest is kept even
        // when it alone exceeds it.
        let names: Vec<String> = (0..1_600).map(|n| format!("{n:0>60}")).collect();
        let wide: Vec<_> = names.iter().map(|n| info(n, "text", None)).collect();
        let large = Arc::new(table_meta("s", "t", &wide, 0));
        assert!(large.bytes() > MAX_BYTES / 4, "{}", large.bytes());
        for oid in 2_000..2_010 {
            cache.insert(oid, large.clone());
            assert!(cache.stats().bytes <= MAX_BYTES.max(large.bytes()));
        }
        assert!(cache.get(&table(2_009, "t")).is_some());
        let alone = Arc::new(table_meta("s", "t", &wide.repeat(4), 0));
        assert!(alone.bytes() > MAX_BYTES);
        cache.insert(3_000, alone.clone());
        assert_eq!(cache.stats().entries, 1);
        assert_eq!(cache.stats().bytes, alone.bytes());
    }
}
