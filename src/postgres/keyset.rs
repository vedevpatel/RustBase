//! Keyset pagination (P2.1b.1; architecture §3).
//!
//! A page is found by comparing values, not by counting rows: "the next
//! 100 rows after this one, in this order". Each page costs the same however
//! deep it is, and a page stays where it is when rows are inserted or
//! deleted before it. This module is the engine, free of any connection or
//! UI:
//!
//! - [`ViewSpec`]: what a view shows. The relation (by oid) and the session
//!   that read it, the metadata it was resolved against, the ordering asked
//!   for, a filter signature, and the primary key's columns appended as
//!   tie-breakers so the order is total: no two rows ever compare equal, so
//!   duplicate sort values cannot make a row repeat or vanish at a page
//!   boundary.
//! - [`Cursor`]: one row's exact sort values ([`CursorValues`], typed text
//!   from P2.1d), immutable, tied to the view it was read under. A cursor is
//!   honoured only by a read of the same view; anything else (another
//!   connection or role, a replaced relation, changed metadata, another
//!   ordering or filter) starts again from the first page.
//! - [`Seek`]: First, Last, after or before a cursor, or from a cursor
//!   inclusively (Refresh keeps the page anchored at its first row, or at
//!   its last when the first has no cursor). A row whose sort values are
//!   over 8 KiB has no cursor; a step across it goes from the nearest row
//!   that has one, passing over the rows between (`AfterSkipping`,
//!   `BeforeSkipping`). Nothing in a keyset view is read by position.
//! - [`page_query`]: the predicate and ORDER BY for a seek. Values are bound
//!   parameters, never text in the SQL.
//!
//! **Predicates.** "Strictly after c" in an order of columns s₁…sₙ is the
//! expanded lexicographic form `a₁ OR (e₁ AND a₂) OR (e₁ AND e₂ AND a₃) …`,
//! where eᵢ is "sᵢ equals cᵢ" (`IS NULL` when cᵢ is NULL, so it is always
//! indexable) and aᵢ is "sᵢ is after cᵢ" in that column's direction and
//! NULL placement:
//!
//! | Column order | cᵢ not NULL | cᵢ NULL |
//! | --- | --- | --- |
//! | ASC NULLS LAST | `s > c OR s IS NULL` | none |
//! | ASC NULLS FIRST | `s > c` | `s IS NOT NULL` |
//! | DESC NULLS FIRST | `s < c` | `s IS NOT NULL` |
//! | DESC NULLS LAST | `s < c OR s IS NULL` | none |
//!
//! When the first column is NOT NULL and its cursor value is known, a
//! redundant bound `s₁ >= c₁` (`<=` descending) is added: without it the
//! planner can only filter, and reads every row before the cursor (verified
//! with EXPLAIN; see the performance record). When every column is NOT NULL
//! and all go the same way, the row comparison `(s₁, s₂) > (c₁, c₂)` is used
//! instead: it is one index condition. It is never used with a nullable
//! column, because a row comparison is NULL when any pair is (PostgreSQL
//! docs, row-wise comparison), which would end the travel early.
//!
//! **Backward** reverses every column's direction and NULL placement and
//! reads "after" in that order; the client puts the rows back in view
//! order. **First** and **Last** read from either end with no predicate.
//! Every read asks for one row more than a page, to know whether there is
//! another page in that direction.
//!
//! **Operators** are named `OPERATOR(pg_catalog.<op>)`, whatever the search
//! path. ORDER BY uses the type's default btree operator class; a column is
//! orderable here only when that class is built from pg_catalog's
//! operators (`TableMeta`'s `orderable`), so the predicate compares in
//! exactly the order ORDER BY sorts. Other types page by OFFSET.
//!
//! **Live data.** Nothing holds a snapshot between pages. A cursor compares
//! values, so rows inserted or deleted elsewhere never invalidate it: an
//! insert after the cursor shows up on a later page, one before it on the
//! way back, and a deleted cursor row still marks its place. A row whose
//! sort value changes between two page reads can move across the boundary:
//! it may then appear on two pages, or on none. This is disclosed, not
//! hidden (see `docs/keyset-pagination.md`).

use std::sync::Arc;

use tokio_postgres::types::{ToSql, Type};

use super::connection::identifier;
use super::filter::{self, Filter, FilterError, FilterSql};
use super::metadata::TableMeta;
use super::value::{CursorProblem, CursorValues, ReadOnlyReason};

/// Sort keys a view may ask for, before the primary key's tie-breakers.
pub(super) const MAX_SORT_KEYS: usize = 8;

/// Branches a [`Strategy::Union`] seek may have; a longer ordering is read
/// with the single expanded predicate instead.
pub(super) const MAX_UNION_BRANCHES: usize = 8;

/// One column of an ordering, by `attnum` (which survives renames).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct SortKey {
    pub attnum: i16,
    pub descending: bool,
    pub nulls_first: bool,
}

impl SortKey {
    /// `ASC`, which puts NULLs last, as PostgreSQL's default does.
    pub fn ascending(attnum: i16) -> Self {
        Self {
            attnum,
            descending: false,
            nulls_first: false,
        }
    }

    /// `DESC`, which puts NULLs first, as PostgreSQL's default does.
    pub fn descending(attnum: i16) -> Self {
        Self {
            attnum,
            descending: true,
            nulls_first: true,
        }
    }

    /// The same direction with NULLs placed explicitly.
    pub fn nulls_first(self, nulls_first: bool) -> Self {
        Self {
            nulls_first,
            ..self
        }
    }
}

/// The order a view asks for, before the tie-breakers. Empty: the primary
/// key's order. Each column must be readable and orderable (see
/// `TableMeta`'s `orderable`); a request that names another is refused, not
/// read in another order ([`ViewError`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Ordering(Box<[SortKey]>);

impl Ordering {
    pub fn by(keys: impl IntoIterator<Item = SortKey>) -> Self {
        Self(keys.into_iter().collect())
    }

    /// The keys in priority order.
    pub fn keys(&self) -> &[SortKey] {
        &self.0
    }
}

/// Mistakes a keyset engine could make, switched on one at a time by the
/// negative controls to show the oracle tests would catch them.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Faults {
    /// Leave out the primary key tie-breakers.
    pub no_tie_breaker: bool,
    /// Use the row comparison even when a column or value can be NULL.
    pub row_comparison_with_nulls: bool,
    /// Read backward without reversing the order.
    pub uninverted_backward: bool,
    /// Write every NULL placement as the direction's default, whatever the
    /// view asked for.
    pub default_nulls: bool,
    /// Leave the filter out of the seek's predicate.
    pub unfiltered_seek: bool,
    /// Write the filter's groups without their parentheses, so AND and OR
    /// bind by SQL's precedence instead of the filter's grouping.
    pub ungrouped_filter: bool,
    /// Number the cursor's parameters from `$1`, over the filter's.
    pub cursor_params_from_one: bool,
    /// Read every seek with this strategy, whatever [`Strategy::choose`]
    /// would pick (the benchmark and the oracle tests compare both).
    pub strategy: Option<Strategy>,
}

/// What a view asks for: ordering and filter. The relation is the table
/// read; the tie-breakers come from its metadata.
///
/// Equality is exact and structural: the ordering's columns, directions
/// and NULL placements, and the filter's whole tree with its grouping,
/// operators and typed values. So cursors, cached pages and reads in flight
/// (`PageKey`) of two views can only be taken for each other when the views
/// are the same; there is no signature that two views could share.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct ViewRequest {
    pub ordering: Ordering,
    pub filter: Option<Arc<Filter>>,
    #[cfg(test)]
    pub faults: Faults,
}

impl ViewRequest {
    /// The view ordered by `ordering` and filtered by `filter`.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the filter builder sets `filter` on the applied view"
        )
    )]
    pub fn new(ordering: Ordering, filter: Option<Filter>) -> Self {
        Self {
            ordering,
            filter: filter.map(Arc::new),
            #[cfg(test)]
            faults: Faults::default(),
        }
    }

    /// Heap bytes held beyond the request itself: the ordering and the
    /// filter (counted whole by each holder).
    pub fn heap_bytes(&self) -> usize {
        self.ordering.0.len() * std::mem::size_of::<SortKey>()
            + self.filter.as_ref().map_or(0, |filter| filter.heap_bytes())
    }
}

/// Why a view cannot be read from a table as it is now. Unlike
/// [`Ineligible`], which a read answers with the OFFSET preview, these are
/// refused: reading anything else would show rows the view did not ask for,
/// or in another order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ViewError {
    Filter(FilterError),
    TooManySortKeys,
    /// No readable column has this `attnum` now.
    SortColumnMissing {
        attnum: i16,
    },
    /// Column `column`'s type cannot be ordered by keyset's rules.
    SortColumnUnorderable {
        column: usize,
    },
}

impl ViewError {
    pub fn message(self, meta: &TableMeta) -> String {
        match self {
            Self::Filter(error) => error.message(meta),
            Self::TooManySortKeys => format!("A view can sort by at most {MAX_SORT_KEYS} columns."),
            Self::SortColumnMissing { .. } => "A sorted column no longer exists or is no longer \
                                               readable. Clear the sort to continue."
                .into(),
            Self::SortColumnUnorderable { column } => format!(
                "Column \"{}\" ({}) cannot be sorted.",
                meta.columns[column].name, meta.columns[column].type_name
            ),
        }
    }
}

/// A view request checked against one read of a table's metadata: the
/// filter written for it, and the ordering asked for, resolved to columns.
/// What any read of the view needs, by keyset or by OFFSET.
pub(super) struct Selection {
    pub filter: Option<FilterSql>,
    sort: Vec<SortColumn>,
}

impl Selection {
    pub fn new(meta: &TableMeta, request: &ViewRequest) -> Result<Self, ViewError> {
        if request.ordering.0.len() > MAX_SORT_KEYS {
            return Err(ViewError::TooManySortKeys);
        }
        let mut sort: Vec<SortColumn> = Vec::new();
        for key in request.ordering.0.iter() {
            let column = meta
                .columns
                .iter()
                .position(|column| column.attnum == key.attnum)
                .ok_or(ViewError::SortColumnMissing { attnum: key.attnum })?;
            if !meta.columns[column].orderable {
                return Err(ViewError::SortColumnUnorderable { column });
            }
            if sort.iter().any(|sorted| sorted.column == column) {
                continue;
            }
            sort.push(SortColumn {
                column,
                descending: key.descending,
                nulls_first: key.nulls_first,
                not_null: meta.columns[column].not_null,
            });
        }
        #[cfg(test)]
        let render = if request.faults.ungrouped_filter {
            filter::render_ungrouped
        } else {
            filter::render
        };
        #[cfg(not(test))]
        let render = filter::render;
        let filter = request
            .filter
            .as_ref()
            .map(|filter| render(filter, meta))
            .transpose()
            .map_err(ViewError::Filter)?;
        Ok(Self { filter, sort })
    }

    /// The ORDER BY of an OFFSET read of the view (a table keyset cannot
    /// page): the ordering asked for, then the primary key's columns when
    /// the role can read them all. Returns it, if there is any order, and
    /// whether it is total, so that pages by position are stable. Without a
    /// readable key it is not: such a view is sorted but has one page.
    pub fn offset_order(&self, meta: &TableMeta) -> (Option<String>, bool) {
        let mut columns: Vec<usize> = self.sort.iter().map(|sorted| sorted.column).collect();
        let mut written: Vec<String> = self
            .sort
            .iter()
            .map(|sorted| order_term(meta, *sorted))
            .collect();
        let total = meta.ordered;
        if total {
            for &index in meta.key_columns() {
                if !columns.contains(&index) {
                    columns.push(index);
                    written.push(format!(
                        "source.{} ASC NULLS LAST",
                        identifier(&meta.columns[index].name)
                    ));
                }
            }
        }
        if written.is_empty() {
            (None, total)
        } else {
            (Some(written.join(", ")), total)
        }
    }

    /// Whether the view is the default one: no filter, the key's order.
    pub fn is_default(&self) -> bool {
        self.filter.is_none() && self.sort.is_empty()
    }
}

/// One ORDER BY term of `sorted`, over the relation aliased `source`.
fn order_term(meta: &TableMeta, sorted: SortColumn) -> String {
    format!(
        "source.{} {} NULLS {}",
        identifier(&meta.columns[sorted.column].name),
        if sorted.descending { "DESC" } else { "ASC" },
        if sorted.nulls_first_written() {
            "FIRST"
        } else {
            "LAST"
        }
    )
}

/// One column of a resolved ordering: an index into the metadata's columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SortColumn {
    pub column: usize,
    pub descending: bool,
    pub nulls_first: bool,
    pub not_null: bool,
}

impl SortColumn {
    /// The same column in the opposite order: direction and NULL placement
    /// both flip, so the whole order reverses.
    fn reversed(self) -> Self {
        Self {
            descending: !self.descending,
            nulls_first: !self.nulls_first,
            ..self
        }
    }

    /// NULL placement as written in ORDER BY. A NOT NULL column has no
    /// NULLs to place, so it takes its direction's default: an index scan in
    /// either direction then matches it.
    fn nulls_first_written(self) -> bool {
        if self.not_null {
            self.descending
        } else {
            self.nulls_first
        }
    }
}

/// Why a table pages by OFFSET instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ineligible {
    /// Its rows cannot be identified (P2.1d): no key, an unreadable key or
    /// row version, or an inheritance parent.
    Identity(ReadOnlyReason),
    /// A primary key column's type has no default btree order made of
    /// pg_catalog's operators (`citext`). Requested sort columns never get
    /// here: they are checked first ([`Self::Invalid`]).
    Unorderable { column: usize },
    /// The view cannot be read from the table at all: refused, not read by
    /// OFFSET (see [`ViewError`]).
    Invalid(ViewError),
}

/// A view resolved against one read of a table's metadata.
pub(super) struct ViewSpec {
    connection: u64,
    oid: u32,
    meta: Arc<TableMeta>,
    request: ViewRequest,
    sort: Box<[SortColumn]>,
    /// The filter, written for this metadata, with its values.
    filter: Option<FilterSql>,
}

impl std::fmt::Debug for ViewSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewSpec")
            .field("connection", &self.connection)
            .field("oid", &self.oid)
            .field("request", &self.request)
            .field("sort", &self.sort)
            .finish()
    }
}

impl ViewSpec {
    /// `request` for the table `meta` describes, as read on connection
    /// `connection`: the ordering asked for, then every primary key column
    /// not already in it, ascending, in the key's declared order.
    pub fn resolve(
        connection: u64,
        meta: &Arc<TableMeta>,
        request: &ViewRequest,
    ) -> Result<Self, Ineligible> {
        // An invalid view is refused whatever the table's identity.
        let Selection { filter, sort } =
            Selection::new(meta, request).map_err(Ineligible::Invalid)?;
        if let Some(reason) = meta.read_only {
            return Err(Ineligible::Identity(reason));
        }
        let mut sort = sort;
        #[cfg(test)]
        if request.faults.default_nulls {
            for sorted in &mut sort {
                sorted.nulls_first = sorted.descending;
            }
        }
        #[cfg(test)]
        let tie_breakers = !request.faults.no_tie_breaker;
        #[cfg(not(test))]
        let tie_breakers = true;
        if tie_breakers {
            for &column in meta.key.iter() {
                if !sort.iter().any(|sorted| sorted.column == column) {
                    sort.push(SortColumn {
                        column,
                        descending: false,
                        nulls_first: false,
                        not_null: meta.columns[column].not_null,
                    });
                }
            }
        }
        if let Some(sorted) = sort
            .iter()
            .find(|sorted| !meta.columns[sorted.column].orderable)
        {
            return Err(Ineligible::Unorderable {
                column: sorted.column,
            });
        }
        Ok(Self {
            connection,
            oid: meta.oid,
            meta: meta.clone(),
            request: request.clone(),
            sort: sort.into(),
            filter,
        })
    }

    /// The view's filter, written for its metadata.
    pub fn filter(&self) -> Option<&FilterSql> {
        self.filter.as_ref()
    }

    /// Whether a cursor read under this view may be used for a read of
    /// `request` on connection `connection`, whose table now has `meta`.
    /// Any difference resets the view to its first page.
    pub fn accepts(&self, connection: u64, meta: &TableMeta, request: &ViewRequest) -> bool {
        self.connection == connection
            && self.oid == meta.oid
            && self.meta.same_as(meta)
            && self.request == *request
    }

    /// Whether `other` is the same view of the same table: the same
    /// connection, relation, metadata and request. Two resolutions of one
    /// view are separate allocations; a cursor from either means the same
    /// place (P2.1b.2's page cache compares cursors this way).
    pub fn same_view(&self, other: &ViewSpec) -> bool {
        std::ptr::eq(self, other)
            || (self.connection == other.connection
                && self.oid == other.oid
                && self.meta.same_as(&other.meta)
                && self.request == other.request)
    }

    /// The metadata the view was resolved against.
    pub fn meta(&self) -> &Arc<TableMeta> {
        &self.meta
    }

    /// Heap bytes the view holds itself, in its shared allocation: not its
    /// metadata, which is shared on its own.
    pub fn heap_bytes(&self) -> usize {
        2 * std::mem::size_of::<usize>()
            + std::mem::size_of::<Self>()
            + self.sort.len() * std::mem::size_of::<SortColumn>()
            + self.request.heap_bytes()
            + self.filter.as_ref().map_or(0, FilterSql::heap_bytes)
    }

    /// The sort columns as indexes into the metadata's columns, in order.
    pub fn sort_columns(&self) -> Vec<usize> {
        self.sort.iter().map(|sorted| sorted.column).collect()
    }

    /// Builds the cursor of one row the server sent: the sort columns in
    /// their own places (complete when their total size is within the
    /// bound) and that size in column `size_column`.
    pub fn cursor(
        self: &Arc<Self>,
        row: &tokio_postgres::SimpleQueryRow,
        size_column: usize,
    ) -> Result<Cursor, CursorProblem> {
        let values = CursorValues::from_row(
            row,
            self.sort
                .iter()
                .map(|sorted| (self.meta.columns[sorted.column].type_oid, sorted.column)),
            size_column,
        )?;
        Ok(Cursor {
            view: self.clone(),
            values,
        })
    }
}

/// One row's place in a view: its exact sort values, under the view they
/// were read with. Immutable.
#[derive(Clone)]
pub(super) struct Cursor {
    view: Arc<ViewSpec>,
    values: CursorValues,
}

impl std::fmt::Debug for Cursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cursor")
            .field("values", &self.values)
            .finish_non_exhaustive()
    }
}

impl Cursor {
    pub fn view(&self) -> &Arc<ViewSpec> {
        &self.view
    }

    pub fn values(&self) -> &CursorValues {
        &self.values
    }

    /// A cursor with other values under the same view: for the negative
    /// controls, which must show a wrong value finds the wrong page.
    #[cfg(test)]
    pub fn forged(&self, values: CursorValues) -> Self {
        Self {
            view: self.view.clone(),
            values,
        }
    }
}

/// Where a keyset read starts.
#[derive(Clone, Debug)]
pub(super) enum Seek {
    /// The first page.
    First,
    /// The last page: the end, read backward.
    Last,
    /// The page that follows a row.
    After(Cursor),
    /// The page that starts at a row, that row included: Refresh.
    AtOrAfter(Cursor),
    /// The page that ends just before a row.
    Before(Cursor),
    /// The page that ends at a row, that row included: Refresh when the
    /// page's first row has no cursor (over 8 KiB) but its last row has.
    AtOrBefore(Cursor),
    /// The page after a row, once `skip` rows after it are passed: Next
    /// when the page's last rows have no cursor, from the nearest row
    /// before them that has one. `skip` is under a page.
    AfterSkipping(Cursor, usize),
    /// The page before a row, once `skip` rows before it are passed:
    /// Previous when the page's first rows have no cursor.
    BeforeSkipping(Cursor, usize),
}

impl Seek {
    pub fn backward(&self) -> bool {
        matches!(
            self,
            Self::Last | Self::Before(_) | Self::AtOrBefore(_) | Self::BeforeSkipping(..)
        )
    }

    pub fn cursor(&self) -> Option<&Cursor> {
        match self {
            Self::First | Self::Last => None,
            Self::After(cursor)
            | Self::AtOrAfter(cursor)
            | Self::Before(cursor)
            | Self::AtOrBefore(cursor)
            | Self::AfterSkipping(cursor, _)
            | Self::BeforeSkipping(cursor, _) => Some(cursor),
        }
    }

    /// Rows passed over after the cursor before the page starts.
    pub fn skip(&self) -> usize {
        match self {
            Self::AfterSkipping(_, skip) | Self::BeforeSkipping(_, skip) => *skip,
            _ => 0,
        }
    }

    /// What a read of this seek did, for the page it produced.
    pub fn landed(&self) -> Landed {
        match self {
            Self::First => Landed::First,
            Self::Last => Landed::Last,
            Self::After(_) | Self::AfterSkipping(..) => Landed::After,
            Self::AtOrAfter(_) => Landed::AtOrAfter,
            Self::Before(_) | Self::BeforeSkipping(..) => Landed::Before,
            Self::AtOrBefore(_) => Landed::AtOrBefore,
        }
    }
}

/// Which seek produced a page: the one asked for, or First or Last when the
/// read found nothing in its direction and read from that end instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Landed {
    First,
    Last,
    After,
    AtOrAfter,
    Before,
    AtOrBefore,
}

/// What page a read asks for.
#[derive(Clone, Debug)]
pub(super) enum Target {
    /// A table just opened: its first page, by keyset when the table can be
    /// paged that way, else by OFFSET.
    Open,
    /// The OFFSET preview from row `offset`, in the default view only, and
    /// only below the preview limit: a read asked for anything else fails
    /// rather than read another page. Keyset views never ask for it.
    Offset(usize),
    /// A keyset page. A cursor read under another view, or a table that can
    /// no longer be paged by keyset, is reset to the first page.
    Keyset(Seek),
}

/// One page read's request: the page, and the view it belongs to.
#[derive(Clone)]
pub(super) struct PageAsk {
    pub target: Target,
    pub view: ViewRequest,
    /// Rows per page instead of the table's own: Refresh from the last row
    /// reads as many rows as the page has, and the oracle tests cross many
    /// page boundaries with few rows.
    pub rows: Option<usize>,
    /// The schema that supplied the attribute numbers for a sort edit.
    pub expected_meta: Option<Arc<TableMeta>>,
}

impl std::fmt::Debug for PageAsk {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.debug_struct("PageAsk")
            .field("target", &self.target)
            .field("view", &self.view)
            .field("rows", &self.rows)
            .field(
                "expected_table",
                &self.expected_meta.as_ref().map(|meta| meta.oid),
            )
            .finish()
    }
}

impl PageAsk {
    pub fn new(target: Target, view: ViewRequest) -> Self {
        Self {
            target,
            view,
            rows: None,
            expected_meta: None,
        }
    }

    pub fn matches_meta(&self, meta: &TableMeta) -> bool {
        self.expected_meta
            .as_ref()
            .is_none_or(|expected| expected.same_as(meta))
    }

    /// Rows per page asked for, instead of the table's own.
    pub fn page_rows(&self) -> Option<usize> {
        self.rows
    }

    /// The OFFSET preview page from row `offset`, in the default view.
    #[cfg(any(test, feature = "trace"))]
    pub fn offset(offset: usize) -> Self {
        Self::new(Target::Offset(offset), ViewRequest::default())
    }
}

/// Exactly which page a read asks for, as the page cache and the
/// deduplication of in-flight reads (P2.1b.2) tell requests apart: the
/// relation (by oid), the view (ordering, filter), the seek with its
/// direction and inclusiveness, the cursor's typed values and the view it
/// was read under, the rows passed over and the page size. Two keys are
/// equal only when a read of either would send the same statement with the
/// same parameters. The connection, role and project are the cache
/// partition's (`page_cache::Scope`), and the metadata is checked against
/// the session's current metadata on every lookup.
#[derive(Clone, Debug)]
pub(super) struct PageKey {
    oid: u32,
    view: ViewRequest,
    target: Target,
    rows: Option<usize>,
}

impl PageKey {
    pub fn new(oid: u32, ask: &PageAsk) -> Self {
        Self {
            oid,
            view: ask.view.clone(),
            target: ask.target.clone(),
            rows: ask.rows,
        }
    }

    pub fn oid(&self) -> u32 {
        self.oid
    }

    /// The keyset seek asked for, if any.
    pub fn seek(&self) -> Option<&Seek> {
        match &self.target {
            Target::Keyset(seek) => Some(seek),
            Target::Open | Target::Offset(_) => None,
        }
    }

    /// Rows per page asked for, when not the table's own.
    pub fn rows(&self) -> Option<usize> {
        self.rows
    }

    /// The key of `seek` in the same table and view, with the same page
    /// size.
    pub fn sibling(&self, seek: Seek) -> Self {
        Self {
            oid: self.oid,
            view: self.view.clone(),
            target: Target::Keyset(seek),
            rows: self.rows,
        }
    }

    /// The cursor the read starts from, if any.
    pub fn cursor(&self) -> Option<&Cursor> {
        match &self.target {
            Target::Keyset(seek) => seek.cursor(),
            Target::Open | Target::Offset(_) => None,
        }
    }

    /// Whether a page read for this key may be shown for a read of the view
    /// on connection `connection`, whose table now has `meta`: a cursor read
    /// under other metadata (or another view) would be reset by the server
    /// read, so the cached answer to it is not the answer now.
    pub fn valid_under(&self, connection: u64, meta: &TableMeta) -> bool {
        self.cursor()
            .is_none_or(|cursor| cursor.view().accepts(connection, meta, &self.view))
    }

    /// Heap bytes the key holds: the cursor's values (shared with the page
    /// it came from, counted again here) and the ordering.
    pub fn heap_bytes(&self) -> usize {
        self.cursor().map_or(0, |cursor| cursor.values.heap_bytes()) + self.view.heap_bytes()
    }

    /// Which variant of [`Target`] and [`Seek`], with the rows passed over.
    fn shape(&self) -> (u8, usize) {
        match &self.target {
            Target::Open => (0, 0),
            Target::Offset(offset) => (1, *offset),
            Target::Keyset(seek) => (
                match seek {
                    Seek::First => 2,
                    Seek::Last => 3,
                    Seek::After(_) => 4,
                    Seek::AtOrAfter(_) => 5,
                    Seek::Before(_) => 6,
                    Seek::AtOrBefore(_) => 7,
                    Seek::AfterSkipping(..) => 8,
                    Seek::BeforeSkipping(..) => 9,
                },
                seek.skip(),
            ),
        }
    }
}

impl PartialEq for PageKey {
    fn eq(&self, other: &Self) -> bool {
        self.oid == other.oid
            && self.rows == other.rows
            && self.view == other.view
            && self.shape() == other.shape()
            && match (self.cursor(), other.cursor()) {
                (None, None) => true,
                (Some(a), Some(b)) => a.values == b.values && a.view().same_view(b.view()),
                _ => false,
            }
    }
}

impl Eq for PageKey {}

impl std::hash::Hash for PageKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.oid.hash(state);
        self.rows.hash(state);
        self.view.hash(state);
        self.shape().hash(state);
        if let Some(cursor) = self.cursor() {
            cursor.values.hash(state);
        }
    }
}

/// Why a read did not follow its request as asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reset {
    /// The cursor was read under another view: another connection or role,
    /// a replaced relation, changed metadata, ordering or filter. The read
    /// started again from the first page.
    ViewChanged,
    /// The table can no longer be paged by keyset; the read went back to the
    /// first page of its OFFSET preview.
    Fallback(Ineligible),
}

/// What a keyset read found, beside its rows.
#[derive(Debug)]
pub(super) struct KeysetPage {
    /// The seek that produced the rows.
    pub landed: Landed,
    /// Whether rows may come before the first row, and after the last. A
    /// read knows the side it looked at (it asked for one row more); the
    /// side it came from is assumed to have rows, unless it is an end.
    pub before: bool,
    pub after: bool,
    /// The first and last rows' cursors, or why there is none; `None` on
    /// an empty page. For the tests: steps go from [`Self::front`] and
    /// [`Self::back`].
    #[cfg(test)]
    pub first: Option<Result<Cursor, CursorProblem>>,
    #[cfg(test)]
    pub last: Option<Result<Cursor, CursorProblem>>,
    /// The cursor nearest each end of the page that could be made, with its
    /// row's index: the first and last rows' own, unless their sort values
    /// are over 8 KiB. Steps across such a boundary go from these.
    pub front: Option<(usize, Cursor)>,
    pub back: Option<(usize, Cursor)>,
}

/// How a seek's predicate is written. Both read exactly the rows after the
/// cursor in the view's order; they differ in what an index can do with
/// them (see `docs/filtering-and-sorting.md` and the performance record).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Strategy {
    /// One predicate: the row comparison when every column is NOT NULL and
    /// all run one way (one index range), else the expanded form with its
    /// leading bound. An index reads the expanded form from the bound on,
    /// filtering within the cursor's group of equal leading values: up to a
    /// whole group per page when the directions are mixed.
    Single,
    /// One branch per term of the expanded form (`s₁ = c₁ AND s₂ > c₂`,
    /// then `s₁ > c₁`, and `IS NULL` apart), each a conjunction of
    /// equalities and one range that an index on the view's order reads in
    /// order, each under the page's LIMIT, merged by `UNION ALL` and sorted
    /// once more: at most `branches × (page + 1)` rows at any depth.
    Union,
}

impl Strategy {
    /// The row comparison is already one index range, and one term is one
    /// branch: [`Self::Single`]. Otherwise [`Self::Union`], up to
    /// [`MAX_UNION_BRANCHES`] branches.
    fn choose(row_comparison: bool, branches: usize) -> Self {
        if row_comparison || !(2..=MAX_UNION_BRANCHES).contains(&branches) {
            Self::Single
        } else {
            Self::Union
        }
    }
}

/// A keyset read's statement: the WHERE of each branch it reads (none: no
/// predicate at all; several: a [`Strategy::Union`]), the ORDER BY, and the
/// parameters: the filter's, then the cursor's.
pub(super) struct PageQuery<'a> {
    pub branches: Vec<String>,
    pub order: String,
    /// Rows to pass over before the page (see [`Seek::AfterSkipping`]).
    pub skip: usize,
    /// The strategy written: read by the tests and the benchmark.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "read by the tests and the benchmark")
    )]
    pub strategy: Strategy,
    filter: Option<&'a FilterSql>,
    /// Indexes into the cursor's values, one per `$n` after the filter's,
    /// in order.
    params: Vec<usize>,
    cursor: Option<CursorValues>,
}

impl PageQuery<'_> {
    /// The parameters: the filter's values, then the cursor's, typed text
    /// with each column's own type.
    pub fn params(&self) -> Vec<(&(dyn ToSql + Sync), Type)> {
        let mut params: Vec<(&(dyn ToSql + Sync), Type)> = self
            .filter
            .map(|filter| filter.params().collect())
            .unwrap_or_default();
        if let Some(cursor) = &self.cursor {
            params.extend(self.params.iter().map(|&index| {
                let value = cursor.values()[index]
                    .as_ref()
                    .expect("only non-NULL values are bound");
                (value as &(dyn ToSql + Sync), value.param_type())
            }));
        }
        params
    }
}

/// `filter` and `predicate` both, as one WHERE.
fn conjoin(filter: Option<&FilterSql>, predicate: String) -> String {
    match filter {
        Some(filter) => format!("{} AND ({predicate})", filter.sql),
        None => predicate,
    }
}

/// The predicate and order of a keyset read of `view` from `seek`.
pub(super) fn page_query<'a>(view: &'a ViewSpec, seek: &Seek) -> PageQuery<'a> {
    let names: Vec<String> = view
        .sort
        .iter()
        .map(|sorted| {
            format!(
                "source.{}",
                identifier(&view.meta.columns[sorted.column].name)
            )
        })
        .collect();
    #[cfg(test)]
    let faults = view.request.faults;
    #[cfg(test)]
    let invert = !faults.uninverted_backward;
    #[cfg(not(test))]
    let invert = true;
    let backward = seek.backward();
    let columns: Vec<SortColumn> = view
        .sort
        .iter()
        .map(|&sorted| {
            if backward && invert {
                sorted.reversed()
            } else {
                sorted
            }
        })
        .collect();
    let order = columns
        .iter()
        .zip(&names)
        .map(|(sorted, name)| {
            format!(
                "{name} {} NULLS {}",
                if sorted.descending { "DESC" } else { "ASC" },
                if sorted.nulls_first_written() {
                    "FIRST"
                } else {
                    "LAST"
                }
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let filter = view.filter.as_ref();
    let (inclusive, cursor) = match seek {
        Seek::First | Seek::Last => {
            return PageQuery {
                branches: filter
                    .map(|filter| filter.sql.clone())
                    .into_iter()
                    .collect(),
                order,
                skip: 0,
                strategy: Strategy::Single,
                filter,
                params: Vec::new(),
                cursor: None,
            };
        }
        Seek::After(cursor)
        | Seek::Before(cursor)
        | Seek::AfterSkipping(cursor, _)
        | Seek::BeforeSkipping(cursor, _) => (false, cursor),
        Seek::AtOrAfter(cursor) | Seek::AtOrBefore(cursor) => (true, cursor),
    };
    // A cursor seek binds the filter's values too, even when a fault leaves
    // its SQL out: the parameter numbers stay the same.
    #[cfg(test)]
    let filtered = if faults.unfiltered_seek { None } else { filter };
    #[cfg(not(test))]
    let filtered = filter;
    // In the read's own direction, "before" a cursor is "after" it.
    let columns = if backward && !invert {
        // The fault: the predicate still looks backward, the order does not.
        view.sort.iter().map(|&sorted| sorted.reversed()).collect()
    } else {
        columns
    };
    let values = cursor.values.values();
    let base = filter.map_or(0, FilterSql::len);
    #[cfg(test)]
    let base = if faults.cursor_params_from_one {
        0
    } else {
        base
    };
    #[cfg(test)]
    let forced_rows = faults.row_comparison_with_nulls;
    #[cfg(not(test))]
    let forced_rows = false;
    let same_way = columns
        .iter()
        .all(|sorted| sorted.descending == columns[0].descending);
    let complete =
        columns.iter().all(|sorted| sorted.not_null) && values.iter().all(Option::is_some);
    let row_comparison = same_way && (complete || forced_rows);
    let mut union = Predicate::new(base);
    let terms = union.terms(&columns, &names, values, inclusive);
    let chosen = Strategy::choose(row_comparison, terms.len());
    #[cfg(test)]
    let chosen = faults.strategy.unwrap_or(chosen);
    let (strategy, branches, params) = match chosen {
        Strategy::Union if !terms.is_empty() => (
            Strategy::Union,
            terms
                .into_iter()
                .map(|term| conjoin(filtered, term))
                .collect(),
            union.params,
        ),
        _ => {
            let mut single = Predicate::new(base);
            let predicate = single.after(&columns, &names, values, inclusive, forced_rows);
            (
                Strategy::Single,
                vec![conjoin(filtered, predicate)],
                single.params,
            )
        }
    };
    PageQuery {
        branches,
        order,
        skip: seek.skip(),
        strategy,
        filter,
        params,
        cursor: Some(cursor.values.clone()),
    }
}

/// Builds a predicate, numbering each non-NULL cursor value it binds once,
/// after the `base` parameters the filter binds.
struct Predicate {
    base: usize,
    params: Vec<usize>,
}

impl Predicate {
    fn new(base: usize) -> Self {
        Self {
            base,
            params: Vec::new(),
        }
    }

    fn param(&mut self, index: usize) -> String {
        let number = match self.params.iter().position(|&bound| bound == index) {
            Some(position) => position + 1,
            None => {
                self.params.push(index);
                self.params.len()
            }
        };
        format!("${}", self.base + number)
    }

    /// The terms of "after `values`" (or at them, when `inclusive`) in the
    /// order of `columns`, each a conjunction of equalities and at most one
    /// range: the branches of a [`Strategy::Union`]. Their union is exactly
    /// [`Self::after`]'s rows, and no two overlap.
    fn terms(
        &mut self,
        columns: &[SortColumn],
        names: &[String],
        values: &[Option<super::value::TypedText>],
        inclusive: bool,
    ) -> Vec<String> {
        let mut terms: Vec<String> = Vec::new();
        let mut equal: Vec<String> = Vec::new();
        for (index, (sorted, name)) in columns.iter().zip(names).enumerate() {
            let op = if sorted.descending { "<" } else { ">" };
            let nulls_last = !sorted.nulls_first;
            let mut afters: Vec<String> = Vec::new();
            match &values[index] {
                Some(_) => {
                    afters.push(format!(
                        "{name} OPERATOR(pg_catalog.{op}) {}",
                        self.param(index)
                    ));
                    if nulls_last && !sorted.not_null {
                        afters.push(format!("{name} IS NULL"));
                    }
                }
                None if nulls_last => {}
                None => afters.push(format!("{name} IS NOT NULL")),
            }
            for after in afters {
                let mut parts = equal.clone();
                parts.push(after);
                terms.push(parts.join(" AND "));
            }
            equal.push(match &values[index] {
                Some(_) => format!("{name} OPERATOR(pg_catalog.=) {}", self.param(index)),
                None => format!("{name} IS NULL"),
            });
        }
        if inclusive {
            terms.push(equal.join(" AND "));
        }
        terms
    }

    /// Rows after `values` (or at them, when `inclusive`) in the order of
    /// `columns`.
    fn after(
        &mut self,
        columns: &[SortColumn],
        names: &[String],
        values: &[Option<super::value::TypedText>],
        inclusive: bool,
        forced_rows: bool,
    ) -> String {
        let same_way = columns
            .iter()
            .all(|sorted| sorted.descending == columns[0].descending);
        let complete =
            columns.iter().all(|sorted| sorted.not_null) && values.iter().all(Option::is_some);
        if same_way && (complete || forced_rows) {
            let op = match (columns[0].descending, inclusive) {
                (false, false) => ">",
                (false, true) => ">=",
                (true, false) => "<",
                (true, true) => "<=",
            };
            let right: Vec<String> = values
                .iter()
                .enumerate()
                .map(|(index, value)| match value {
                    Some(_) => self.param(index),
                    None => "NULL".into(),
                })
                .collect();
            return if names.len() == 1 {
                format!("{} OPERATOR(pg_catalog.{op}) {}", names[0], right[0])
            } else {
                format!(
                    "({}) OPERATOR(pg_catalog.{op}) ({})",
                    names.join(", "),
                    right.join(", ")
                )
            };
        }
        let mut terms: Vec<String> = Vec::new();
        let mut equal: Vec<String> = Vec::new();
        for (index, (sorted, name)) in columns.iter().zip(names).enumerate() {
            if let Some(after) = self.column_after(*sorted, name, &values[index], index) {
                let mut parts = equal.clone();
                parts.push(after);
                terms.push(parts.join(" AND "));
            }
            equal.push(match &values[index] {
                Some(_) => format!("{name} OPERATOR(pg_catalog.=) {}", self.param(index)),
                None => format!("{name} IS NULL"),
            });
        }
        if inclusive {
            terms.push(equal.join(" AND "));
        }
        if terms.is_empty() {
            return "false".into();
        }
        let expanded = terms
            .iter()
            .map(|term| format!("({term})"))
            .collect::<Vec<_>>()
            .join(" OR ");
        match &values[0] {
            // A bound on the first column alone, which an index can use.
            Some(_) if columns[0].not_null => {
                let op = if columns[0].descending { "<=" } else { ">=" };
                format!(
                    "{} OPERATOR(pg_catalog.{op}) {} AND ({expanded})",
                    names[0],
                    self.param(0)
                )
            }
            _ => expanded,
        }
    }

    /// Rows whose column `sorted` is after `value`, or `None` when none can
    /// be (a NULL value already placed last).
    fn column_after(
        &mut self,
        sorted: SortColumn,
        name: &str,
        value: &Option<super::value::TypedText>,
        index: usize,
    ) -> Option<String> {
        let op = if sorted.descending { "<" } else { ">" };
        let nulls_last = !sorted.nulls_first;
        match value {
            Some(_) => {
                let compare = format!("{name} OPERATOR(pg_catalog.{op}) {}", self.param(index));
                Some(if nulls_last && !sorted.not_null {
                    format!("({compare} OR {name} IS NULL)")
                } else {
                    compare
                })
            }
            None if nulls_last => None,
            None => Some(format!("{name} IS NOT NULL")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::postgres::value::TypedText;

    fn column(index: usize, descending: bool, nulls_first: bool, not_null: bool) -> SortColumn {
        SortColumn {
            column: index,
            descending,
            nulls_first,
            not_null,
        }
    }

    fn names(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("source.\"c{i}\"")).collect()
    }

    fn after(
        columns: &[SortColumn],
        values: &[Option<&str>],
        inclusive: bool,
    ) -> (String, Vec<usize>) {
        let values: Vec<_> = values
            .iter()
            .map(|value| value.map(|text| TypedText::forged(23, text)))
            .collect();
        let mut builder = Predicate::new(0);
        let sql = builder.after(columns, &names(columns.len()), &values, inclusive, false);
        (sql, builder.params)
    }

    #[test]
    fn not_null_columns_in_one_direction_use_a_row_comparison() {
        let asc = [column(0, false, false, true), column(1, false, false, true)];
        assert_eq!(
            after(&asc, &[Some("1"), Some("2")], false),
            (
                "(source.\"c0\", source.\"c1\") OPERATOR(pg_catalog.>) ($1, $2)".into(),
                vec![0, 1]
            )
        );
        assert_eq!(
            after(&asc[..1], &[Some("1")], true).0,
            "source.\"c0\" OPERATOR(pg_catalog.>=) $1"
        );
        let desc = [column(0, true, true, true)];
        assert_eq!(
            after(&desc, &[Some("9")], false).0,
            "source.\"c0\" OPERATOR(pg_catalog.<) $1"
        );
    }

    #[test]
    fn mixed_directions_expand_with_a_leading_bound() {
        let mixed = [column(0, false, false, true), column(1, true, true, true)];
        let (sql, params) = after(&mixed, &[Some("1"), Some("2")], false);
        assert_eq!(
            sql,
            "source.\"c0\" OPERATOR(pg_catalog.>=) $1 AND \
             ((source.\"c0\" OPERATOR(pg_catalog.>) $1) OR \
             (source.\"c0\" OPERATOR(pg_catalog.=) $1 AND source.\"c1\" OPERATOR(pg_catalog.<) $2))"
        );
        assert_eq!(params, [0, 1], "each value is bound once");
        let (inclusive, _) = after(&mixed, &[Some("1"), Some("2")], true);
        assert!(inclusive.ends_with(
            " OR (source.\"c0\" OPERATOR(pg_catalog.=) $1 AND source.\"c1\" OPERATOR(pg_catalog.=) $2))"
        ));
    }

    #[test]
    fn nulls_follow_each_columns_placement() {
        let key = column(1, false, false, true);
        // ASC NULLS LAST, cursor not NULL: later values, then the NULLs.
        let (sql, _) = after(
            &[column(0, false, false, false), key],
            &[Some("5"), Some("1")],
            false,
        );
        assert!(
            sql.starts_with(
                "((source.\"c0\" OPERATOR(pg_catalog.>) $1 OR source.\"c0\" IS NULL)) OR "
            ),
            "{sql}"
        );
        assert!(
            !sql.contains(">= $1"),
            "no leading bound on a nullable column: {sql}"
        );
        // ASC NULLS LAST, cursor NULL: only NULLs with a later key.
        let (sql, params) = after(
            &[column(0, false, false, false), key],
            &[None, Some("1")],
            false,
        );
        assert_eq!(
            sql,
            "(source.\"c0\" IS NULL AND source.\"c1\" OPERATOR(pg_catalog.>) $1)"
        );
        assert_eq!(params, [1]);
        // ASC NULLS FIRST, cursor NULL: every non-NULL, then later NULLs.
        let (sql, _) = after(
            &[column(0, false, true, false), key],
            &[None, Some("1")],
            false,
        );
        assert_eq!(
            sql,
            "(source.\"c0\" IS NOT NULL) OR \
             (source.\"c0\" IS NULL AND source.\"c1\" OPERATOR(pg_catalog.>) $1)"
        );
        // DESC NULLS FIRST, cursor not NULL: smaller values only.
        let (sql, _) = after(
            &[column(0, true, true, false), key],
            &[Some("5"), Some("1")],
            false,
        );
        assert!(
            sql.starts_with("(source.\"c0\" OPERATOR(pg_catalog.<) $1) OR "),
            "{sql}"
        );
        // DESC NULLS LAST, cursor not NULL: smaller values, then NULLs.
        let (sql, _) = after(
            &[column(0, true, false, false), key],
            &[Some("5"), Some("1")],
            false,
        );
        assert!(
            sql.starts_with(
                "((source.\"c0\" OPERATOR(pg_catalog.<) $1 OR source.\"c0\" IS NULL)) OR "
            ),
            "{sql}"
        );
        // A NULL cursor value is never bound, and never compared with `=`.
        let (sql, params) = after(
            &[column(0, true, false, false), key],
            &[None, Some("1")],
            false,
        );
        assert!(!sql.contains("= NULL") && !sql.contains("$2"), "{sql}");
        assert_eq!(params, [1]);
    }

    #[test]
    fn nothing_is_after_the_last_null() {
        // The only column is nullable and placed last: nothing follows NULL.
        let (sql, params) = after(&[column(0, false, false, false)], &[None], false);
        assert_eq!(sql, "false");
        assert!(params.is_empty());
        let (sql, _) = after(&[column(0, false, false, false)], &[None], true);
        assert_eq!(sql, "(source.\"c0\" IS NULL)");
    }

    #[test]
    fn reversing_flips_direction_and_null_placement() {
        let asc = column(0, false, false, false);
        assert_eq!(asc.reversed(), column(0, true, true, false));
        assert_eq!(asc.reversed().reversed(), asc);
        // NOT NULL columns are written with their direction's default.
        assert!(!column(0, false, true, true).nulls_first_written());
        assert!(column(0, true, false, true).nulls_first_written());
        assert!(column(0, false, true, false).nulls_first_written());
    }

    #[test]
    fn values_never_enter_the_sql_text() {
        let hostile = "1); DROP TABLE x; --";
        let mixed = [column(0, false, false, false), column(1, true, true, true)];
        let (sql, params) = after(&mixed, &[Some(hostile), Some("'quoted'")], false);
        assert!(!sql.contains("DROP") && !sql.contains("quoted"), "{sql}");
        assert_eq!(params.len(), 2);
    }
}
