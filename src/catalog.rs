//! The table catalog as the sidebar shows it: tables grouped by their
//! PostgreSQL schema, narrowed by a case-insensitive substring search, and
//! flattened into the rows of one virtualized list.
//!
//! Nothing here touches GPUI, the database or storage, so every rule can be
//! tested directly and a keystroke costs one pass over memory.
//!
//! * `Catalog` is built once per table list. It sorts the tables, groups them
//!   by schema and keeps a folded `schema.name` string for each, so searching
//!   never lowercases or sorts anything.
//! * `CatalogView` is one project's window onto a catalog: the query, which
//!   schemas the user collapsed, the keyboard highlight and the flat `Row`s
//!   the list draws. Rows are rebuilt only when one of those or the catalog
//!   changes, never because the window redrew.
//!
//! Identity is never parsed out of a display string. A row names its schema by
//! group and its table by index, so `a.b`.`c` and `a`.`b.c` stay different
//! tables even though both print as `a.b.c`.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

/// One table. Strings are owned once: the display name, and the folded
/// `schema.name` the search runs on.
#[derive(Debug)]
pub struct Entry {
    /// Index of the schema group this table belongs to.
    pub schema: u32,
    /// Position in the list the catalog was built from: the live session's
    /// tables, or the saved snapshot's. This is what opening a table needs.
    pub source: u32,
    pub name: Box<str>,
    /// Folded `schema.name`.
    key: Box<str>,
}

#[derive(Debug)]
pub struct Schema {
    pub name: Box<str>,
    entries: Range<u32>,
}

/// Lowercases character by character, so the folded text has as many
/// characters as the original and a match can be mapped back to it. Matching
/// is on folded text; nothing is normalized beyond case.
fn fold(text: &str) -> String {
    text.chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect()
}

/// Every table of one list, sorted and grouped. Immutable once built.
#[derive(Debug, Default)]
pub struct Catalog {
    schemas: Vec<Schema>,
    entries: Vec<Entry>,
}

impl Catalog {
    /// Builds the catalog from `(schema, table)` pairs in source order.
    ///
    /// Schemas, and tables within a schema, are ordered by their lowercase
    /// form, then exactly. The order depends on nothing but the names: not on
    /// the database's collation, nor on the order the pairs arrived in.
    pub fn new<'a>(tables: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        struct Item<'a> {
            schema: &'a str,
            name: &'a str,
            folded_schema: String,
            folded_name: String,
            source: u32,
        }
        let mut items: Vec<Item> = tables
            .into_iter()
            .enumerate()
            .map(|(source, (schema, name))| Item {
                schema,
                name,
                folded_schema: fold(schema),
                folded_name: fold(name),
                source: source as u32,
            })
            .collect();
        items.sort_by(|a, b| {
            (&a.folded_schema, a.schema, &a.folded_name, a.name, a.source).cmp(&(
                &b.folded_schema,
                b.schema,
                &b.folded_name,
                b.name,
                b.source,
            ))
        });

        let mut schemas: Vec<Schema> = Vec::new();
        let mut entries = Vec::with_capacity(items.len());
        for (position, item) in items.into_iter().enumerate() {
            if schemas.last().is_none_or(|s| *s.name != *item.schema) {
                schemas.push(Schema {
                    name: item.schema.into(),
                    entries: position as u32..position as u32,
                });
            }
            let group = schemas.len() - 1;
            schemas[group].entries.end = position as u32 + 1;
            entries.push(Entry {
                schema: group as u32,
                source: item.source,
                name: item.name.into(),
                key: format!("{}.{}", item.folded_schema, item.folded_name).into(),
            });
        }
        Self { schemas, entries }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn schema_count(&self) -> usize {
        self.schemas.len()
    }

    pub fn schema(&self, group: u32) -> &Schema {
        &self.schemas[group as usize]
    }

    pub fn entry(&self, index: u32) -> &Entry {
        &self.entries[index as usize]
    }

    /// The entry built from table `source` of the original list.
    pub fn entry_for_source(&self, source: u32) -> Option<u32> {
        self.entries
            .iter()
            .position(|entry| entry.source == source)
            .map(|index| index as u32)
    }

    fn group_entries(&self, group: usize) -> Range<u32> {
        self.schemas[group].entries.clone()
    }
}

/// One line of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// A schema header. `shown` is how many of its tables the list holds
    /// right now: all of them when browsing, the matches when searching.
    /// `nth` counts from 1 among the headers listed now and `of` is how many
    /// there are, so while a search leaves two schemas, they are 1 of 2 and
    /// 2 of 2 whatever their place in the whole catalog.
    Schema {
        group: u32,
        shown: u32,
        total: u32,
        expanded: bool,
        nth: u32,
        of: u32,
    },
    /// A table. `nth` counts from 1 among the tables shown in its schema and
    /// `of` is how many there are, for assistive technology: a virtualized
    /// list builds a few rows, so each has to say where it stands.
    Table { entry: u32, nth: u32, of: u32 },
}

/// A row's identity, independent of where it sits in the filtered list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowKey {
    Schema(u32),
    Table(u32),
}

impl Row {
    pub fn key(self) -> RowKey {
        match self {
            Row::Schema { group, .. } => RowKey::Schema(group),
            Row::Table { entry, .. } => RowKey::Table(entry),
        }
    }
}

/// What Enter does on the highlighted row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activation {
    /// Open table `source` of the list the catalog was built from.
    Open(u32),
    /// Collapse or expand a schema.
    Toggle(u32),
}

/// A project's window onto its catalog.
pub struct CatalogView {
    catalog: Arc<Catalog>,
    query: String,
    folded_query: String,
    /// Schemas the user collapsed, by name. Names, not indices, so the choice
    /// survives a refreshed catalog. Never larger than the schema count.
    collapsed: HashSet<Box<str>>,
    rows: Vec<Row>,
    matches: usize,
    schemas_shown: usize,
    cursor: Option<RowKey>,
}

impl CatalogView {
    pub fn new(catalog: Arc<Catalog>) -> Self {
        let mut view = Self {
            catalog,
            query: String::new(),
            folded_query: String::new(),
            collapsed: HashSet::new(),
            rows: Vec::new(),
            matches: 0,
            schemas_shown: 0,
            cursor: None,
        };
        view.rebuild();
        view
    }

    pub fn catalog(&self) -> &Arc<Catalog> {
        &self.catalog
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn searching(&self) -> bool {
        !self.folded_query.is_empty()
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn row(&self, position: usize) -> Option<Row> {
        self.rows.get(position).copied()
    }

    /// Tables in the list right now: all, or the matches.
    #[cfg(any(test, feature = "trace"))]
    pub fn matches(&self) -> usize {
        self.matches
    }

    pub fn total(&self) -> usize {
        self.catalog.len()
    }

    /// The schemas the user collapsed, for tests.
    #[cfg(test)]
    pub fn collapsed_count(&self) -> usize {
        self.collapsed.len()
    }

    /// Swaps in a refreshed catalog. The query and the collapsed schemas
    /// stay; the highlight stays on the same schema or table if it still
    /// exists.
    pub fn replace_catalog(&mut self, catalog: Arc<Catalog>) {
        let identity = self.cursor.map(|key| match key {
            RowKey::Schema(group) => (self.catalog.schema(group).name.clone(), None),
            RowKey::Table(entry) => {
                let entry = self.catalog.entry(entry);
                (
                    self.catalog.schema(entry.schema).name.clone(),
                    Some(entry.name.clone()),
                )
            }
        });
        self.catalog = catalog;
        let names: HashSet<&str> = self.catalog.schemas.iter().map(|s| &*s.name).collect();
        self.collapsed.retain(|name| names.contains(&**name));
        self.cursor = identity.and_then(|(schema, table)| {
            let group = self.catalog.schemas.iter().position(|s| s.name == schema)?;
            match table {
                None => Some(RowKey::Schema(group as u32)),
                Some(table) => self
                    .catalog
                    .group_entries(group)
                    .find(|&index| self.catalog.entry(index).name == table)
                    .map(RowKey::Table),
            }
        });
        self.rebuild();
    }

    /// Applies a query. Returns whether the list changed. A new query puts the
    /// highlight on the first result, so Enter opens the best match.
    pub fn set_query(&mut self, query: &str) -> bool {
        if query == self.query {
            return false;
        }
        self.query = query.to_owned();
        self.folded_query = fold(query);
        self.rebuild();
        if self.searching() {
            self.cursor = self.first_selectable().map(Row::key);
        }
        true
    }

    /// Expands or collapses a schema. Does nothing while searching, when every
    /// schema with a match is open. Returns whether the list changed.
    pub fn set_expanded(&mut self, group: u32, expanded: bool) -> bool {
        if self.searching() {
            return false;
        }
        let name = self.catalog.schema(group).name.clone();
        let changed = if expanded {
            self.collapsed.remove(&name)
        } else {
            self.collapsed.insert(name)
        };
        if changed {
            self.rebuild();
        }
        changed
    }

    /// Opens the schema of `entry`, so the table is in the list. Returns its
    /// row position when it is there.
    pub fn reveal(&mut self, entry: u32) -> Option<usize> {
        let group = self.catalog.entry(entry).schema;
        if !self.searching() {
            self.set_expanded(group, true);
        }
        self.position_of(RowKey::Table(entry))
    }

    /// Whether a schema is open when browsing.
    pub fn is_expanded(&self, group: u32) -> bool {
        !self.collapsed.contains(&self.catalog.schema(group).name)
    }

    pub fn position_of(&self, key: RowKey) -> Option<usize> {
        self.rows.iter().position(|row| row.key() == key)
    }

    // ---- the highlight -------------------------------------------------------

    pub fn cursor(&self) -> Option<RowKey> {
        self.cursor
    }

    /// Everything a frame shows of this list's state, as one string: the
    /// query, how many rows are listed, where the highlight is, and how many
    /// schemas are collapsed. The benchmark waits for a frame whose key equals
    /// the state an input should have produced, so a redraw of the state
    /// before the input cannot answer it. The trailing `;` ends the key, so
    /// one state is never a prefix of another.
    #[cfg(any(test, feature = "trace"))]
    pub fn state_key(&self) -> String {
        format!(
            "{}|{}|{}|{};",
            self.query,
            self.rows.len(),
            self.cursor_position().map_or(-1, |at| at as i64),
            self.collapsed.len()
        )
    }

    pub fn cursor_position(&self) -> Option<usize> {
        self.position_of(self.cursor?)
    }

    pub fn set_cursor(&mut self, key: Option<RowKey>) {
        self.cursor = key.filter(|key| self.position_of(*key).is_some());
    }

    /// Whether a row can hold the highlight: while searching, headers cannot,
    /// so the arrows walk results only.
    fn selectable(&self, row: Row) -> bool {
        !self.searching() || matches!(row, Row::Table { .. })
    }

    fn first_selectable(&self) -> Option<Row> {
        self.rows.iter().copied().find(|row| self.selectable(*row))
    }

    /// Moves the highlight by `delta` selectable rows, wrapping at both ends.
    /// Returns the new position.
    pub fn move_cursor(&mut self, delta: isize) -> Option<usize> {
        let len = self.rows.len();
        if len == 0 || delta == 0 {
            return self.cursor_position();
        }
        let step = delta.signum();
        let mut position = match self.cursor_position() {
            Some(position) => position as isize,
            // Nothing highlighted yet: Down starts at the top, Up at the bottom.
            None if step > 0 => -1,
            None => len as isize,
        };
        let mut remaining = delta.unsigned_abs();
        let mut guard = len + 1;
        while remaining > 0 && guard > 0 {
            position = (position + step).rem_euclid(len as isize);
            guard -= 1;
            if self.selectable(self.rows[position as usize]) {
                remaining -= 1;
            }
        }
        if remaining > 0 {
            // No row can hold the highlight (searching, with no results).
            return None;
        }
        self.cursor = Some(self.rows[position as usize].key());
        Some(position as usize)
    }

    /// What Enter does on the highlighted row, if anything.
    pub fn activation(&self) -> Option<Activation> {
        match self.row(self.cursor_position()?)? {
            Row::Schema { group, .. } if !self.searching() => Some(Activation::Toggle(group)),
            Row::Schema { .. } => None,
            Row::Table { entry, .. } => Some(Activation::Open(self.catalog.entry(entry).source)),
        }
    }

    /// The schema group under the highlight when it is on a header.
    pub fn cursor_schema(&self) -> Option<u32> {
        match self.row(self.cursor_position()?)? {
            Row::Schema { group, .. } => Some(group),
            Row::Table { .. } => None,
        }
    }

    // ---- matching ------------------------------------------------------------

    /// Where the query matches inside `text`, as a byte range of `text`.
    /// Matching ignores case only.
    pub fn match_range(&self, text: &str) -> Option<Range<usize>> {
        if self.folded_query.is_empty() {
            return None;
        }
        let folded = fold(text);
        let start = folded.find(&self.folded_query)?;
        let first = folded[..start].chars().count();
        let length = self.folded_query.chars().count();
        let mut offsets = text.char_indices().map(|(at, _)| at);
        let from = offsets.nth(first)?;
        let to = offsets.nth(length - 1).unwrap_or(text.len());
        Some(from..to)
    }

    fn rebuild(&mut self) {
        let catalog = self.catalog.clone();
        let searching = self.searching();
        self.rows.clear();
        self.matches = 0;
        self.schemas_shown = 0;
        for (index, schema) in catalog.schemas.iter().enumerate() {
            let group = index as u32;
            let total = schema.entries.len() as u32;
            if searching {
                let header = self.rows.len();
                let nth = self.schemas_shown as u32 + 1;
                self.rows.push(Row::Schema {
                    group,
                    shown: 0,
                    total,
                    expanded: true,
                    nth,
                    of: 0,
                });
                let mut shown = 0;
                for entry in schema.entries.clone() {
                    if catalog
                        .entry(entry)
                        .key
                        .contains(self.folded_query.as_str())
                    {
                        shown += 1;
                        self.rows.push(Row::Table {
                            entry,
                            nth: shown,
                            of: 0,
                        });
                    }
                }
                if shown == 0 {
                    self.rows.truncate(header);
                    continue;
                }
                self.rows[header] = Row::Schema {
                    group,
                    shown,
                    total,
                    expanded: true,
                    nth,
                    of: 0,
                };
                for row in &mut self.rows[header + 1..] {
                    if let Row::Table { of, .. } = row {
                        *of = shown;
                    }
                }
                self.matches += shown as usize;
            } else {
                let expanded = !self.collapsed.contains(&schema.name);
                self.rows.push(Row::Schema {
                    group,
                    shown: total,
                    total,
                    expanded,
                    nth: group + 1,
                    of: 0,
                });
                if expanded {
                    for (nth, entry) in schema.entries.clone().enumerate() {
                        self.rows.push(Row::Table {
                            entry,
                            nth: nth as u32 + 1,
                            of: total,
                        });
                    }
                }
                self.matches += total as usize;
            }
            self.schemas_shown += 1;
        }
        let listed = self.schemas_shown as u32;
        for row in &mut self.rows {
            if let Row::Schema { of, .. } = row {
                *of = listed;
            }
        }
        if self
            .cursor
            .is_some_and(|key| self.position_of(key).is_none())
        {
            self.cursor = None;
        }
    }

    // ---- words for the screen and for assistive technology --------------------

    /// One sentence about what the list holds, for the status line and for a
    /// screen reader.
    pub fn summary(&self) -> String {
        if self.searching() {
            if self.matches == 0 {
                return format!("No tables match “{}”", self.query);
            }
            return format!(
                "{} of {} match “{}” in {}",
                self.matches,
                count(self.total(), "table"),
                self.query,
                count(self.schemas_shown, "schema"),
            );
        }
        format!(
            "{} in {}",
            count(self.total(), "table"),
            count(self.catalog.schema_count(), "schema")
        )
    }

    /// The accessible name of a schema header.
    pub fn schema_label(&self, group: u32, shown: u32, total: u32, expanded: bool) -> String {
        let name = &self.catalog.schema(group).name;
        let state = if expanded { "expanded" } else { "collapsed" };
        if shown == total {
            format!("Schema {name}, {state}, {}", count(total as usize, "table"))
        } else {
            format!("Schema {name}, {state}, {} of {total} tables match", shown)
        }
    }

    /// The accessible name of a table: the whole identifier, even where the
    /// screen cuts it short.
    pub fn table_label(&self, entry: u32) -> String {
        let entry = self.catalog.entry(entry);
        format!(
            "Table {}, schema {}",
            entry.name,
            self.catalog.schema(entry.schema).name
        )
    }
}

/// `1 table`, `2 tables`.
pub fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// `(schema, table)` pairs for a synthetic catalog: `schemas` schemas holding
/// `tables` tables between them, with a few shared names and long identifiers
/// so scrolling and searching meet realistic collisions. For tests and
/// fixtures only: production discovery limits are untouched.
#[cfg(any(test, feature = "trace"))]
pub fn synthetic(tables: usize, schemas: usize) -> Vec<(String, String)> {
    (0..tables)
        .map(|n| {
            let schema = if n % 97 == 0 {
                format!("tenant_{:03}", n % schemas.max(1))
            } else {
                format!("schema_{:02}", n % schemas.max(1))
            };
            let name = match n % 50 {
                0 => "users".to_owned(),
                1 => "orders".to_owned(),
                _ => format!("table_{n:05}"),
            };
            (schema, name)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(pairs: &[(&str, &str)]) -> CatalogView {
        CatalogView::new(Arc::new(Catalog::new(pairs.iter().copied())))
    }

    fn names(view: &CatalogView) -> Vec<String> {
        view.rows()
            .iter()
            .map(|row| match *row {
                Row::Schema { group, .. } => format!("[{}]", view.catalog().schema(group).name),
                Row::Table { entry, .. } => view.catalog().entry(entry).name.to_string(),
            })
            .collect()
    }

    fn sample() -> CatalogView {
        build(&[
            ("public", "users"),
            ("app", "orders"),
            ("public", "Orders"),
            ("app", "audit_log"),
            ("analytics", "events"),
        ])
    }

    #[test]
    fn an_empty_catalog_has_no_rows() {
        let mut view = build(&[]);
        assert!(view.rows().is_empty());
        assert_eq!(view.summary(), "0 tables in 0 schemas");
        assert_eq!(view.move_cursor(1), None);
        assert_eq!(view.activation(), None);
        view.set_query("x");
        assert_eq!(view.summary(), "No tables match “x”");
    }

    #[test]
    fn one_table_is_one_header_and_one_row() {
        let view = build(&[("public", "users")]);
        assert_eq!(names(&view), ["[public]", "users"]);
        assert_eq!(view.summary(), "1 table in 1 schema");
    }

    #[test]
    fn tables_group_by_schema_in_a_stable_order() {
        let view = sample();
        assert_eq!(
            names(&view),
            [
                "[analytics]",
                "events",
                "[app]",
                "audit_log",
                "orders",
                "[public]",
                "Orders",
                "users"
            ]
        );
        // Same names in another arrival order, same list.
        let shuffled = build(&[
            ("analytics", "events"),
            ("public", "Orders"),
            ("app", "audit_log"),
            ("app", "orders"),
            ("public", "users"),
        ]);
        assert_eq!(names(&shuffled), names(&view));
    }

    #[test]
    fn the_same_table_name_in_two_schemas_stays_two_tables() {
        let view = sample();
        let orders: Vec<_> = view
            .rows()
            .iter()
            .filter_map(|row| match *row {
                Row::Table { entry, .. }
                    if view
                        .catalog()
                        .entry(entry)
                        .name
                        .eq_ignore_ascii_case("orders") =>
                {
                    Some((
                        view.catalog()
                            .schema(view.catalog().entry(entry).schema)
                            .name
                            .to_string(),
                        view.catalog().entry(entry).source,
                    ))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            orders,
            [("app".to_owned(), 1), ("public".to_owned(), 2)],
            "each keeps the index of its own table in the source list"
        );
    }

    #[test]
    fn identifiers_with_dots_stay_apart() {
        let mut view = build(&[("a.b", "c"), ("a", "b.c")]);
        assert_eq!(names(&view), ["[a]", "b.c", "[a.b]", "c"]);
        view.set_query("a.b.c");
        // Both print as a.b.c; both match; each is still its own table.
        assert_eq!(view.matches(), 2);
        let sources: Vec<u32> = view
            .rows()
            .iter()
            .filter_map(|row| match *row {
                Row::Table { entry, .. } => Some(view.catalog().entry(entry).source),
                _ => None,
            })
            .collect();
        assert_eq!(sources, [1, 0]);
    }

    #[test]
    fn long_unicode_and_quoted_names_group_and_match() {
        let long = "x".repeat(200);
        let mut view = build(&[
            ("Demo Space", "Payloads"),
            ("Demo Space", "Wide"),
            ("données", "Écoles"),
            ("sch\"ema", "tab\"le"),
            ("public", &long),
        ]);
        assert_eq!(view.matches(), 5);
        view.set_query("écoles");
        assert_eq!(view.matches(), 1, "case folds beyond ASCII");
        view.set_query("demo space");
        assert_eq!(view.matches(), 2, "a space is part of the name");
        view.set_query("\"");
        assert_eq!(view.matches(), 1);
        view.set_query(&"X".repeat(150));
        assert_eq!(view.matches(), 1);
    }

    #[test]
    fn search_matches_table_schema_and_qualified_names() {
        let mut view = sample();
        view.set_query("ORD");
        assert_eq!(names(&view), ["[app]", "orders", "[public]", "Orders"]);
        view.set_query("analytics");
        assert_eq!(
            names(&view),
            ["[analytics]", "events"],
            "a schema name matches its tables"
        );
        view.set_query("app.aud");
        assert_eq!(
            names(&view),
            ["[app]", "audit_log"],
            "a qualified name matches"
        );
        view.set_query("zzz");
        assert!(view.rows().is_empty());
        assert_eq!(view.summary(), "No tables match “zzz”");
    }

    #[test]
    fn counts_follow_the_matches() {
        let mut view = sample();
        assert_eq!(view.summary(), "5 tables in 3 schemas");
        view.set_query("orders");
        assert_eq!(view.summary(), "2 of 5 tables match “orders” in 2 schemas");
        let shown: Vec<u32> = view
            .rows()
            .iter()
            .filter_map(|row| match *row {
                Row::Schema { shown, .. } => Some(shown),
                _ => None,
            })
            .collect();
        assert_eq!(shown, [1, 1]);
    }

    #[test]
    fn searching_opens_collapsed_schemas_and_clearing_restores_them() {
        let mut view = sample();
        let app = 1;
        assert!(view.set_expanded(app, false));
        assert_eq!(
            names(&view),
            [
                "[analytics]",
                "events",
                "[app]",
                "[public]",
                "Orders",
                "users"
            ]
        );
        view.set_query("audit");
        assert_eq!(
            names(&view),
            ["[app]", "audit_log"],
            "the match is shown inside a collapsed schema"
        );
        assert!(
            !view.set_expanded(app, true),
            "schemas do not toggle while searching"
        );
        assert!(view.set_query(""));
        assert_eq!(
            names(&view),
            [
                "[analytics]",
                "events",
                "[app]",
                "[public]",
                "Orders",
                "users"
            ]
        );
        assert!(view.set_expanded(app, true));
        assert_eq!(view.rows().len(), 8);
    }

    #[test]
    fn setting_the_same_query_changes_nothing() {
        let mut view = sample();
        assert!(view.set_query("ord"));
        assert!(!view.set_query("ord"));
        assert!(view.set_query(""));
        assert!(!view.set_query(""));
    }

    #[test]
    fn the_highlight_starts_on_the_first_result_and_wraps() {
        let mut view = sample();
        assert_eq!(
            view.cursor_position(),
            None,
            "browsing starts with no highlight"
        );
        view.set_query("o");
        let tables: Vec<usize> = view
            .rows()
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row, Row::Table { .. }))
            .map(|(at, _)| at)
            .collect();
        assert_eq!(
            view.cursor_position(),
            Some(tables[0]),
            "the first result, not its header"
        );
        for &expected in &tables[1..] {
            assert_eq!(view.move_cursor(1), Some(expected), "headers are skipped");
        }
        assert_eq!(
            view.move_cursor(1),
            Some(tables[0]),
            "past the last result it wraps"
        );
        assert_eq!(view.move_cursor(-1), tables.last().copied(), "and back");
    }

    #[test]
    fn browsing_arrows_visit_headers_and_tables_and_wrap() {
        let mut view = sample();
        assert_eq!(
            view.move_cursor(1),
            Some(0),
            "Down from nothing goes to the top"
        );
        assert_eq!(
            view.move_cursor(-1),
            Some(view.rows().len() - 1),
            "Up from the top wraps"
        );
        assert_eq!(view.move_cursor(1), Some(0));
        view.set_cursor(None);
        assert_eq!(
            view.move_cursor(-1),
            Some(view.rows().len() - 1),
            "Up from nothing goes to the bottom"
        );
    }

    #[test]
    fn enter_opens_the_underlying_table_after_filtering() {
        let mut view = sample();
        view.set_query("audit");
        assert_eq!(
            view.activation(),
            Some(Activation::Open(3)),
            "source index of audit_log"
        );
        view.set_query("users");
        assert_eq!(view.activation(), Some(Activation::Open(0)));
        view.set_query("orders");
        view.move_cursor(1);
        assert_eq!(
            view.activation(),
            Some(Activation::Open(2)),
            "the second result, public.Orders"
        );
    }

    #[test]
    fn enter_on_a_header_toggles_it_only_when_browsing() {
        let mut view = sample();
        view.move_cursor(1);
        assert_eq!(view.activation(), Some(Activation::Toggle(0)));
        assert_eq!(view.cursor_schema(), Some(0));
        view.set_query("o");
        assert!(matches!(view.activation(), Some(Activation::Open(_))));
    }

    #[test]
    fn collapsing_keeps_the_highlight_on_the_header() {
        let mut view = sample();
        view.move_cursor(3); // analytics, events, app
        let group = view.cursor_schema().unwrap();
        assert!(view.set_expanded(group, false));
        assert_eq!(view.cursor_schema(), Some(group));
        assert!(view.set_expanded(group, true));
    }

    #[test]
    fn a_refreshed_catalog_keeps_query_collapsed_schemas_and_highlight() {
        let mut view = sample();
        view.set_expanded(1, false); // app
        view.set_query("orders");
        let before = view.activation();
        assert_eq!(before, Some(Activation::Open(1)));
        // A reconnect lists a new table first; the source indices all shift.
        let fresh = Catalog::new([
            ("zeta", "new"),
            ("public", "users"),
            ("app", "orders"),
            ("public", "Orders"),
            ("app", "audit_log"),
            ("analytics", "events"),
        ]);
        view.replace_catalog(Arc::new(fresh));
        assert_eq!(view.query(), "orders");
        assert_eq!(view.matches(), 2);
        assert_eq!(
            view.activation(),
            Some(Activation::Open(2)),
            "same table, new index"
        );
        view.set_query("");
        assert!(
            !names(&view).contains(&"audit_log".to_owned()),
            "app is still collapsed after the refresh"
        );
    }

    #[test]
    fn a_schema_that_disappears_is_forgotten() {
        let mut view = sample();
        view.set_expanded(1, false);
        assert_eq!(view.collapsed_count(), 1);
        view.replace_catalog(Arc::new(Catalog::new([("public", "users")])));
        assert_eq!(
            view.collapsed_count(),
            0,
            "state never outgrows the catalog"
        );
        assert_eq!(view.cursor(), None);
    }

    #[test]
    fn a_vanished_highlight_is_dropped_not_misplaced() {
        let mut view = sample();
        view.set_query("audit");
        assert!(view.cursor().is_some());
        view.replace_catalog(Arc::new(Catalog::new([("app", "orders")])));
        assert_eq!(view.matches(), 0);
        assert_eq!(view.cursor(), None);
        assert_eq!(view.activation(), None);
    }

    #[test]
    fn reveal_opens_the_schema_of_a_table() {
        let mut view = sample();
        view.set_expanded(2, false); // public
        let users = view.catalog().entry_for_source(0).unwrap();
        let at = view.reveal(users).expect("revealed");
        assert!(matches!(view.row(at), Some(Row::Table { .. })));
        assert_eq!(view.collapsed_count(), 0);
    }

    #[test]
    fn rows_say_where_they_stand_for_assistive_technology() {
        let mut view = sample();
        let tables: Vec<(u32, u32)> = view
            .rows()
            .iter()
            .filter_map(|row| match *row {
                Row::Table { nth, of, .. } => Some((nth, of)),
                _ => None,
            })
            .collect();
        assert_eq!(tables, [(1, 1), (1, 2), (2, 2), (1, 2), (2, 2)]);
        view.set_query("orders");
        let tables: Vec<(u32, u32)> = view
            .rows()
            .iter()
            .filter_map(|row| match *row {
                Row::Table { nth, of, .. } => Some((nth, of)),
                _ => None,
            })
            .collect();
        assert_eq!(tables, [(1, 1), (1, 1)], "set sizes follow the matches");
    }

    #[test]
    fn accessible_names_carry_the_full_identifier() {
        let view = build(&[("sch\"ema.x", "a.very.long.table.name")]);
        assert_eq!(
            view.table_label(0),
            "Table a.very.long.table.name, schema sch\"ema.x"
        );
        assert_eq!(
            view.schema_label(0, 1, 1, true),
            "Schema sch\"ema.x, expanded, 1 table"
        );
        assert_eq!(
            view.schema_label(0, 1, 4, false),
            "Schema sch\"ema.x, collapsed, 1 of 4 tables match"
        );
    }

    #[test]
    fn match_ranges_map_back_to_the_original_text() {
        let mut view = sample();
        view.set_query("RD");
        assert_eq!(view.match_range("orders"), Some(1..3));
        assert_eq!(view.match_range("Orders"), Some(1..3));
        assert_eq!(view.match_range("events"), None);
        // Characters whose lowercase has another byte length still map.
        view.set_query("é");
        assert_eq!(view.match_range("ÉCOLE"), Some(0..2));
        view.set_query("k");
        assert_eq!(
            view.match_range("\u{212A}ey"),
            Some(0..3),
            "the Kelvin sign is three bytes"
        );
        view.set_query("");
        assert_eq!(view.match_range("anything"), None);
    }

    #[test]
    fn a_ten_thousand_table_catalog_filters_and_scrolls_by_rows() {
        let pairs = synthetic(10_000, 40);
        let owned: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(s, n)| (s.as_str(), n.as_str()))
            .collect();
        let mut view = CatalogView::new(Arc::new(Catalog::new(owned)));
        assert_eq!(view.total(), 10_000);
        assert!(view.rows().len() >= 10_000);
        view.set_query("table_0123");
        assert_eq!(view.matches(), 10, "table_01230 to table_01239");
        let rows = view.rows().len();
        assert!(rows <= 10 + view.catalog().schema_count());
        view.set_query("");
        assert!(view.rows().len() >= 10_000);
    }

    #[test]
    fn the_state_key_tells_every_state_an_input_can_leave_apart() {
        let pairs = synthetic(200, 8);
        let owned: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(s, n)| (s.as_str(), n.as_str()))
            .collect();
        let mut view = CatalogView::new(Arc::new(Catalog::new(owned)));
        view.set_cursor(None);
        let start = view.state_key();

        // Each input changes the key, so a frame of the state before it can
        // never answer a marker made for the state after.
        let mut seen = vec![start.clone()];
        fn note(seen: &mut Vec<String>, view: &CatalogView, what: &str) {
            let key = view.state_key();
            assert!(!seen.contains(&key), "{what} left the key as it was: {key}");
            seen.push(key);
        }
        view.set_query("t");
        note(&mut seen, &view, "typing a letter");
        view.set_query("ta");
        note(&mut seen, &view, "typing another");
        view.set_query("");
        assert_ne!(view.state_key(), start, "the highlight stays after a clear");
        view.set_cursor(None);
        assert_eq!(view.state_key(), start, "clearing returns to the start");
        view.move_cursor(1);
        note(&mut seen, &view, "moving the highlight");
        view.move_cursor(1);
        note(&mut seen, &view, "moving it again");
        view.move_cursor(-1);
        assert_eq!(
            view.state_key(),
            seen[seen.len() - 2],
            "moving back is the state of one move"
        );
        view.set_cursor(None);
        assert_eq!(view.state_key(), start);
        assert!(view.set_expanded(0, false));
        note(&mut seen, &view, "collapsing a schema");
        assert!(view.set_expanded(0, true));
        assert_eq!(view.state_key(), start, "expanding returns to the start");

        // The key ends its own text, so no state is a prefix of another:
        // matching a marker by prefix cannot be fooled by a longer query or a
        // larger count.
        view.set_query("ta");
        let short = view.state_key();
        view.set_query("tab");
        let long = view.state_key();
        assert!(!long.starts_with(&short) && !short.starts_with(&long));
        assert!(!"q|123|3|0;".starts_with("q|12|3|0;"));
    }

    /// Position and set size of every schema header in the list now.
    fn header_places(view: &CatalogView) -> Vec<(u32, u32, u32)> {
        view.rows()
            .iter()
            .filter_map(|row| match *row {
                Row::Schema { group, nth, of, .. } => Some((group, nth, of)),
                Row::Table { .. } => None,
            })
            .collect()
    }

    #[test]
    fn schema_headers_count_themselves_among_those_listed_not_among_all() {
        // Forty schemas; only the last two hold a table named "needle".
        let mut pairs: Vec<(String, String)> = (0..40)
            .map(|n| (format!("s{n:02}"), "hay".to_owned()))
            .collect();
        pairs[38].1 = "needle".into();
        pairs[39].1 = "needle".into();
        let owned: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(s, n)| (s.as_str(), n.as_str()))
            .collect();
        let mut view = CatalogView::new(Arc::new(Catalog::new(owned)));
        // Browsing: every schema is listed, so place and size are the whole.
        let all = header_places(&view);
        assert_eq!(all.len(), 40);
        assert!(
            all.iter()
                .all(|&(group, nth, of)| nth == group + 1 && of == 40)
        );

        // Searching leaves two: they are 1 of 2 and 2 of 2, not 39 and 40 of 40.
        view.set_query("needle");
        assert_eq!(header_places(&view), [(38, 1, 2), (39, 2, 2)]);
        // The tables inside say the same of themselves.
        let tables: Vec<(u32, u32)> = view
            .rows()
            .iter()
            .filter_map(|row| match *row {
                Row::Table { nth, of, .. } => Some((nth, of)),
                Row::Schema { .. } => None,
            })
            .collect();
        assert_eq!(tables, [(1, 1), (1, 1)]);

        // One match in the middle is the only header: 1 of 1.
        view.set_query("s20.hay");
        assert_eq!(header_places(&view), [(20, 1, 1)]);

        // Clearing returns to the whole set.
        view.set_query("");
        assert_eq!(header_places(&view)[39], (39, 40, 40));

        // Negative control: the figures the code used before, the original
        // index and the catalog's schema count, are exactly what this test
        // rejects for the filtered list.
        view.set_query("needle");
        let wrong: Vec<(u32, u32, u32)> = header_places(&view)
            .iter()
            .map(|&(group, _, _)| (group, group + 1, view.catalog().schema_count() as u32))
            .collect();
        assert_ne!(wrong, header_places(&view));
    }

    #[test]
    fn a_311_table_catalog_groups_every_table_once_and_finds_each_by_name() {
        let pairs = synthetic(311, 12);
        let owned: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(s, n)| (s.as_str(), n.as_str()))
            .collect();
        let mut view = CatalogView::new(Arc::new(Catalog::new(owned)));
        let groups = view.catalog().schema_count();
        assert_eq!(view.total(), 311);
        assert_eq!(view.rows().len(), 311 + groups, "a header per schema");
        // Every table is reachable by its qualified name, and opens itself.
        for (source, (schema, name)) in pairs.iter().enumerate() {
            view.set_query(&format!("{schema}.{name}"));
            assert!(view.matches() >= 1, "{schema}.{name} not found");
            let entry = view.catalog().entry_for_source(source as u32).unwrap();
            assert!(
                view.position_of(RowKey::Table(entry)).is_some(),
                "{schema}.{name} is not listed while searching for it"
            );
        }
    }

    #[test]
    fn filtering_a_thousand_tables_is_far_under_a_millisecond_of_work() {
        // A guard against an accidental quadratic step, not a benchmark: the
        // measured figure is in the pull request.
        let pairs = synthetic(1_000, 12);
        let owned: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(s, n)| (s.as_str(), n.as_str()))
            .collect();
        let mut view = CatalogView::new(Arc::new(Catalog::new(owned)));
        let started = std::time::Instant::now();
        for round in 0..200 {
            view.set_query(if round % 2 == 0 { "table_00" } else { "users" });
        }
        let each = started.elapsed() / 200;
        assert!(
            each < std::time::Duration::from_millis(5),
            "{each:?} per query"
        );
    }
}
