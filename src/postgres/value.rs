//! Exact, typed PostgreSQL values: row identity and full values (P2.1d).
//!
//! The grid shows [`Cell`](crate::grid::Cell)s: display previews, cut on the
//! server to 512 characters. They are never used to find a row or as a value
//! to write back. This module holds what is:
//!
//! - [`TypedText`]: a value as its type's text, complete, with the type's
//!   oid. Sent back as a text-format parameter of that type, PostgreSQL's
//!   own input function parses it, so it is exact for numeric (never a
//!   float), timestamps, intervals, enums, domains, arrays, bytea and
//!   `char(n)` alike. It can only be made here, from text the server sent
//!   under [`PINNED_SETTINGS`]: there is no way to make one from a `Cell`.
//! - [`RowKey`]: every primary key column's [`TypedText`], in the key's
//!   declared order (which need not be column order).
//! - [`RowVersion`]: the row's `xmin`, read with the page.
//! - [`FullValue`]: one column's complete value, or SQL NULL, loaded by key
//!   on demand and bounded by [`ValueLimit`].
//!
//! A page keeps its rows' keys in a few flat buffers ([`PageKeys`]), not one
//! allocation per cell; a [`RowKey`] is made only when one row is asked for.
//!
//! Text is exact only when the session that printed it and the one that
//! parses it agree on how values are written (`DateStyle`, `TimeZone` …).
//! Session settings cannot be relied on (a transaction pooler drops them),
//! so every transaction that reads values sets them itself, with `SET
//! LOCAL` ([`PINNED_SETTINGS`], decision D9).

use std::error::Error;
use std::fmt;
use std::sync::Arc;

use bytes::BytesMut;
use tokio_postgres::SimpleQueryRow;
use tokio_postgres::types::{Format, IsNull, Kind, ToSql, Type, to_sql_checked};

/// A complete row key larger than this, as its pinned text, leaves the row
/// read-only.
pub(super) const MAX_KEY_BYTES: usize = 8 * 1024;
/// The largest value loaded for inline editing.
pub(super) const MAX_INLINE_VALUE_BYTES: usize = 1 << 20;
/// The largest value loaded at all (for the value editor); larger values
/// stay read-only.
pub(super) const MAX_EXTENDED_VALUE_BYTES: usize = 16 << 20;

/// The value settings every transaction that reads values sets first (D9),
/// so text read in one transaction parses back to the same value in
/// another, whatever the session or a pooler did. `client_encoding` is what
/// tokio-postgres asked for at startup; it is pinned so that nothing in
/// between can change it.
pub(super) const PINNED_SETTINGS: &str = "SET LOCAL DateStyle = 'ISO, YMD'; \
     SET LOCAL IntervalStyle = 'postgres'; SET LOCAL TimeZone = 'UTC'; \
     SET LOCAL extra_float_digits = 1; SET LOCAL bytea_output = 'hex'; \
     SET LOCAL client_encoding = 'UTF8'";
/// Statements in [`PINNED_SETTINGS`].
pub(super) const PINNED_STATEMENTS: usize = 6;

/// A value as its type's complete text, with the type's oid. See the module
/// documentation for why this is exact.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct TypedText {
    type_oid: u32,
    text: Box<str>,
}

impl TypedText {
    /// Text the server sent for a value of type `type_oid`, read under
    /// [`PINNED_SETTINGS`]. Private: nothing outside this module can turn
    /// other text, such as a preview, into a key or a value.
    fn from_server(type_oid: u32, text: &str) -> Self {
        Self {
            type_oid,
            text: text.into(),
        }
    }

    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "P2.1d is read-only groundwork; P2.1e is the first caller"
        )
    )]
    pub fn type_oid(&self) -> u32 {
        self.type_oid
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The parameter type to send it as. Only the oid reaches the server
    /// (in Parse); the name is for error messages.
    pub fn param_type(&self) -> Type {
        param_type(self.type_oid)
    }

    /// Heap bytes held.
    fn heap_bytes(&self) -> usize {
        self.text.len()
    }
}

impl fmt::Debug for TypedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}::oid{}", self.text, self.type_oid)
    }
}

/// The type a text-format parameter of type `type_oid` is declared as. Only
/// the oid reaches the server (in Parse); the name is for error messages.
fn param_type(type_oid: u32) -> Type {
    Type::from_oid(type_oid).unwrap_or_else(|| {
        Type::new(
            format!("oid {type_oid}"),
            type_oid,
            Kind::Simple,
            String::new(),
        )
    })
}

/// Sent as text, in the text format, so the server's input function for
/// the parameter's type parses it: the same function that made the value
/// from SQL. Never NULL: SQL NULL is [`FullValue::Null`], and keys have none.
impl ToSql for TypedText {
    fn to_sql(&self, _: &Type, out: &mut BytesMut) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        out.extend_from_slice(self.text.as_bytes());
        Ok(IsNull::No)
    }

    /// Any type: the oid sent is this value's own (see `param_type`).
    fn accepts(_: &Type) -> bool {
        true
    }

    fn encode_format(&self, _: &Type) -> Format {
        Format::Text
    }

    to_sql_checked!();
}

/// A value a person typed, to bind as a parameter of type `type_oid` (a
/// filter's operand, P2.1c.1). Sent exactly as [`TypedText`] is, in the text
/// format with the type's oid, so the server's own input function parses
/// and checks it: numeric stays exact, enums and arrays are checked, and
/// nothing is ever spliced into SQL text.
///
/// It is not a [`TypedText`] and cannot become one: a key, a cursor or a
/// value to write back is only ever what the server sent. Its `Debug` never
/// shows the text, so a filter's values stay out of logs and traces.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct TextParam {
    type_oid: u32,
    text: Box<str>,
}

impl TextParam {
    pub fn new(type_oid: u32, text: impl Into<Box<str>>) -> Self {
        Self {
            type_oid,
            text: text.into(),
        }
    }

    #[cfg(test)]
    pub fn type_oid(&self) -> u32 {
        self.type_oid
    }

    pub fn param_type(&self) -> Type {
        param_type(self.type_oid)
    }

    /// Heap bytes held.
    pub fn heap_bytes(&self) -> usize {
        self.text.len()
    }

    /// The text, for the tests that check what was bound.
    #[cfg(test)]
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl fmt::Debug for TextParam {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>::oid{}", self.text.len(), self.type_oid)
    }
}

/// As [`TypedText`]'s: text format, the parameter's own oid, never NULL.
impl ToSql for TextParam {
    fn to_sql(&self, _: &Type, out: &mut BytesMut) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        out.extend_from_slice(self.text.as_bytes());
        Ok(IsNull::No)
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    fn encode_format(&self, _: &Type) -> Format {
        Format::Text
    }

    to_sql_checked!();
}

/// A row's complete primary key, in the key's declared order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RowKey {
    parts: Box<[TypedText]>,
}

impl RowKey {
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "P2.1d is read-only groundwork; P2.1e is the first caller"
        )
    )]
    pub fn parts(&self) -> &[TypedText] {
        &self.parts
    }

    /// The key's size as the server measured it: its text bytes.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "P2.1d is read-only groundwork; P2.1e is the first caller"
        )
    )]
    pub fn bytes(&self) -> usize {
        self.parts.iter().map(TypedText::heap_bytes).sum()
    }

    /// Heap bytes held: the texts and their slots.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "P2.1d is read-only groundwork; P2.1e is the first caller"
        )
    )]
    pub fn heap_bytes(&self) -> usize {
        self.parts.len() * std::mem::size_of::<TypedText>() + self.bytes()
    }

    /// Parameters for a predicate on the key, in key order.
    pub fn params(&self) -> Vec<(&(dyn ToSql + Sync), Type)> {
        self.parts
            .iter()
            .map(|part| (part as &(dyn ToSql + Sync), part.param_type()))
            .collect()
    }

    /// Whether `texts`, the key as the server printed it now, is exactly
    /// this key. Equality in SQL can be looser than the text (`1.0 = 1.00`,
    /// `'ab' = 'ab  '` for `char(n)`, case-insensitive collations).
    pub fn same_text<'a>(&self, texts: impl ExactSizeIterator<Item = Option<&'a str>>) -> bool {
        texts.len() == self.parts.len()
            && texts
                .zip(self.parts.iter())
                .all(|(text, part)| text == Some(part.as_str()))
    }
}

/// The row's `xmin`: which transaction wrote this version of the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RowVersion(u32);

impl RowVersion {
    fn parse(text: Option<&str>) -> Option<Self> {
        text?.parse().ok().map(Self)
    }
}

/// One column's complete value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FullValue {
    Null,
    Text(TypedText),
}

/// How large a value may be loaded.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "P2.1d is read-only groundwork; P2.1e is the first caller"
    )
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ValueLimit {
    /// For editing in place: [`MAX_INLINE_VALUE_BYTES`].
    Inline,
    /// For the value editor: [`MAX_EXTENDED_VALUE_BYTES`].
    Extended,
}

impl ValueLimit {
    pub fn bytes(self) -> usize {
        match self {
            Self::Inline => MAX_INLINE_VALUE_BYTES,
            Self::Extended => MAX_EXTENDED_VALUE_BYTES,
        }
    }
}

/// Why rows cannot be identified exactly, and so stay read-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadOnlyReason {
    /// The table has no primary key; its rows are an unordered preview.
    NoPrimaryKey,
    /// The role may not read every primary key column.
    KeyNotReadable,
    /// Other tables inherit from this one (traditional inheritance): its
    /// primary key does not span their rows, which it also shows, so a key
    /// can name more than one row.
    InheritanceParent,
    /// The role may not read the row version (`xmin`), as when it was
    /// granted only some columns.
    VersionNotReadable,
    /// This row's key is larger than [`MAX_KEY_BYTES`].
    KeyTooLarge { bytes: usize },
    /// The server did not send this row's key or version.
    KeyUnavailable,
}

impl ReadOnlyReason {
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "P2.1d is read-only groundwork; P2.1e is the first caller"
        )
    )]
    pub fn message(self) -> String {
        match self {
            Self::NoPrimaryKey => "This table has no primary key, so its rows cannot be \
                                   identified exactly. It is read-only."
                .into(),
            Self::KeyNotReadable => "Your role cannot read every primary key column, so rows \
                                     cannot be identified exactly. The table is read-only."
                .into(),
            Self::InheritanceParent => "Other tables inherit from this one, and its primary \
                                        key does not cover their rows, so a key can match more \
                                        than one row. The table is read-only."
                .into(),
            Self::VersionNotReadable => "Your role cannot read the row version (xmin), so changes \
                                         by others could not be detected. The table is read-only."
                .into(),
            Self::KeyTooLarge { bytes } => format!(
                "This row's primary key is {bytes} bytes, more than the {} KiB that can \
                 identify a row. The row is read-only.",
                MAX_KEY_BYTES / 1024
            ),
            Self::KeyUnavailable => {
                "This row's key could not be read. The row is read-only.".into()
            }
        }
    }
}

/// The keys and versions of one page's rows, kept in a few flat buffers:
/// one text for all key parts, their ends, and per row its version and key
/// size. Nothing is allocated per cell or per row.
pub(super) struct PageKeys {
    /// Key columns' type oids, in key order.
    types: Box<[u32]>,
    text: String,
    /// End of each key part in `text`, `types.len()` per row. A row whose
    /// key is not here has empty parts.
    ends: Vec<u32>,
    versions: Vec<Option<RowVersion>>,
    /// The key's size as the server measured it, or `None` when it did not
    /// say. Above [`MAX_KEY_BYTES`] the parts are empty.
    sizes: Vec<Option<u32>>,
}

impl PageKeys {
    pub fn with_capacity(types: Box<[u32]>, rows: usize, text: usize) -> Self {
        let parts = types.len();
        Self {
            types,
            text: String::with_capacity(text),
            ends: Vec::with_capacity(rows * parts),
            versions: Vec::with_capacity(rows),
            sizes: Vec::with_capacity(rows),
        }
    }

    /// Adds one row: its key parts as the server printed them (complete
    /// only when `size` is within [`MAX_KEY_BYTES`]), its `xmin` and its
    /// key size, as text. `parts` must give one entry per key column.
    pub fn push<'a>(
        &mut self,
        parts: impl Iterator<Item = Option<&'a str>>,
        xmin: Option<&str>,
        size: Option<&str>,
    ) {
        let size = size.and_then(|size| size.parse::<u32>().ok());
        let start = self.ends.len();
        let fits = size.is_some_and(|size| size as usize <= MAX_KEY_BYTES);
        let mut complete = fits;
        for part in parts {
            match part {
                Some(text) if complete => self.text.push_str(text),
                _ => complete = false,
            }
            self.ends.push(self.text.len() as u32);
        }
        debug_assert_eq!(self.ends.len() - start, self.types.len());
        if !complete {
            // Never keep part of a key: drop what this row added.
            let before = if start == 0 { 0 } else { self.ends[start - 1] };
            self.text.truncate(before as usize);
            self.ends[start..].fill(before);
        }
        self.versions.push(RowVersion::parse(xmin));
        // A key that should have fitted but was not all sent has no size, so
        // it is never mistaken for a short one.
        self.sizes.push(if fits && !complete { None } else { size });
    }

    #[cfg(test)]
    pub fn rows(&self) -> usize {
        self.versions.len()
    }

    pub fn version(&self, row: usize) -> Option<RowVersion> {
        self.versions[row]
    }

    /// Row `row`'s complete key, or why it has none.
    pub fn key(&self, row: usize) -> Result<RowKey, ReadOnlyReason> {
        let size = self.sizes[row].ok_or(ReadOnlyReason::KeyUnavailable)? as usize;
        if size > MAX_KEY_BYTES {
            return Err(ReadOnlyReason::KeyTooLarge { bytes: size });
        }
        let parts = self.types.len();
        let ends = &self.ends[row * parts..(row + 1) * parts];
        let mut start = match row {
            0 => 0,
            _ => self.ends[row * parts - 1] as usize,
        };
        if self.versions[row].is_none()
            || ends.last().map(|&end| end as usize - start) != Some(size)
        {
            // The parts were not all sent, or do not add up to the size the
            // server measured.
            return Err(ReadOnlyReason::KeyUnavailable);
        }
        let parts = ends
            .iter()
            .zip(self.types.iter())
            .map(|(&end, &type_oid)| {
                let part = TypedText::from_server(type_oid, &self.text[start..end as usize]);
                start = end as usize;
                part
            })
            .collect();
        Ok(RowKey { parts })
    }

    /// Heap bytes held, approximately.
    pub fn heap_bytes(&self) -> usize {
        self.types.len() * 4
            + self.text.capacity()
            + self.ends.capacity() * 4
            + self.versions.capacity() * std::mem::size_of::<Option<RowVersion>>()
            + self.sizes.capacity() * std::mem::size_of::<Option<u32>>()
    }
}

/// The exact sort values of one row at a page boundary, in the view's sort
/// order: what a keyset cursor compares against (P2.1b.1). `None` is SQL
/// NULL. Made only from what the server sent for one row, checked against
/// the size the server measured, so a value cut to its preview is never
/// taken for the value: such a row has no cursor, and paging from it falls
/// back (see `keyset`).
///
/// Shared, not copied: a page's cursors, the steps built from them and the
/// page cache's keys (P2.1b.2) all hold the same allocation.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct CursorValues {
    values: Arc<[Option<TypedText>]>,
}

/// Why a page boundary row has no cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CursorProblem {
    /// Its sort values are larger than [`MAX_KEY_BYTES`] together.
    TooLarge { bytes: usize },
    /// The server did not send them all, or they do not add up to the size
    /// it measured.
    Unavailable,
}

impl CursorValues {
    /// The sort values of `row`, a row the server sent under
    /// [`PINNED_SETTINGS`]: `(type oid, column)` per sort column, in sort
    /// order, and in column `size` the server's own byte count of them all.
    /// Only a server row can make a cursor: nothing outside tokio-postgres
    /// can make a `SimpleQueryRow`, and [`Self::from_server`] is private.
    pub fn from_row(
        row: &SimpleQueryRow,
        parts: impl Iterator<Item = (u32, usize)>,
        size: usize,
    ) -> Result<Self, CursorProblem> {
        let text = |index: usize| row.try_get(index).ok().flatten();
        Self::from_server(
            parts.map(|(type_oid, index)| (type_oid, text(index))),
            text(size),
        )
    }

    /// The same, from the row's texts, for tests that need a server's
    /// answer without a server.
    #[cfg(test)]
    pub fn from_texts<'a>(
        parts: impl Iterator<Item = (u32, Option<&'a str>)>,
        size: Option<&str>,
    ) -> Result<Self, CursorProblem> {
        Self::from_server(parts, size)
    }

    fn from_server<'a>(
        parts: impl Iterator<Item = (u32, Option<&'a str>)>,
        size: Option<&str>,
    ) -> Result<Self, CursorProblem> {
        let size: usize = size
            .and_then(|size| size.parse().ok())
            .ok_or(CursorProblem::Unavailable)?;
        if size > MAX_KEY_BYTES {
            return Err(CursorProblem::TooLarge { bytes: size });
        }
        let values: Arc<[Option<TypedText>]> = parts
            .map(|(type_oid, text)| text.map(|text| TypedText::from_server(type_oid, text)))
            .collect();
        let sent: usize = values.iter().flatten().map(TypedText::heap_bytes).sum();
        if sent != size {
            return Err(CursorProblem::Unavailable);
        }
        Ok(Self { values })
    }

    pub fn values(&self) -> &[Option<TypedText>] {
        &self.values
    }

    /// Heap bytes held: the shared slice (with its reference counts) and
    /// the texts. Counted whole by each holder, so a sum over holders can
    /// only overstate what is retained.
    pub fn heap_bytes(&self) -> usize {
        2 * std::mem::size_of::<usize>()
            + self.values.len() * std::mem::size_of::<Option<TypedText>>()
            + self
                .values
                .iter()
                .flatten()
                .map(TypedText::heap_bytes)
                .sum::<usize>()
    }
}

impl fmt::Debug for CursorValues {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.values.iter()).finish()
    }
}

/// What loading one value by key found.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ValueOutcome {
    /// The row with exactly this key. `changed` when its version is not the
    /// one the page read: the value is the row's current one.
    Loaded {
        value: FullValue,
        version: RowVersion,
        changed: bool,
    },
    /// The value is larger than the limit asked for; it was not sent.
    TooLarge { bytes: u64, limit: ValueLimit },
    /// No row the role can see has this key: it was deleted, its key was
    /// changed, or row security hides it now. These cannot be told apart.
    Missing,
    /// A row equal to the key under its type's equality has another text
    /// now (`1.0` and `1.00`, or a case-insensitive key): it may not be the
    /// row that was read, so its value is not returned.
    Rekeyed,
}

/// Turns the one row a value load found into its outcome. `column(i)` is
/// the row's column `i` as `TableMeta::value_cursor` selects them: the
/// value or nothing, its size, `xmin`, then the key's parts. `type_oid` is
/// the loaded column's type; `key` and `read_version` are what the page read.
pub(super) fn value_outcome<'a>(
    column: impl Fn(usize) -> Option<&'a str>,
    type_oid: u32,
    key: &RowKey,
    read_version: RowVersion,
    limit: ValueLimit,
) -> Result<ValueOutcome, &'static str> {
    if !key.same_text((3..3 + key.parts.len()).map(&column)) {
        return Ok(ValueOutcome::Rekeyed);
    }
    let version = RowVersion::parse(column(2)).ok_or("the row's version was not sent")?;
    let value = match (column(0), column(1)) {
        (Some(text), Some(size)) if size.parse() == Ok(text.len()) => {
            FullValue::Text(TypedText::from_server(type_oid, text))
        }
        (None, None) => FullValue::Null,
        (None, Some(size)) => {
            let bytes = size
                .parse()
                .map_err(|_| "the value's size was not a number")?;
            return Ok(ValueOutcome::TooLarge { bytes, limit });
        }
        _ => return Err("the value and its size disagree"),
    };
    Ok(ValueOutcome::Loaded {
        value,
        version,
        changed: version != read_version,
    })
}

#[cfg(test)]
impl TypedText {
    /// For tests that need a value the server did not send: the negative
    /// controls, which must show the server refusing or missing it.
    pub fn forged(type_oid: u32, text: &str) -> Self {
        Self::from_server(type_oid, text)
    }
}

#[cfg(test)]
impl CursorValues {
    /// Values the server did not send, for the negative controls.
    pub fn forged(values: Vec<Option<TypedText>>) -> Self {
        Self {
            values: values.into(),
        }
    }
}

#[cfg(test)]
impl RowVersion {
    pub fn forged(xmin: u32) -> Self {
        Self(xmin)
    }
}

#[cfg(test)]
impl RowKey {
    pub fn forged(parts: Vec<TypedText>) -> Self {
        Self {
            parts: parts.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INT4: u32 = 23;
    const TEXT: u32 = 25;

    fn keys(types: &[u32]) -> PageKeys {
        PageKeys::with_capacity(types.into(), 4, 0)
    }

    #[test]
    fn keeps_each_rows_key_parts_in_order_without_allocating_per_row() {
        let mut page = keys(&[TEXT, INT4]);
        page.push([Some("b"), Some("1")].into_iter(), Some("700"), Some("2"));
        page.push([Some(""), Some("22")].into_iter(), Some("701"), Some("2"));
        page.push([Some("ü"), Some("-3")].into_iter(), Some("702"), Some("4"));
        assert_eq!(page.rows(), 3);
        // One buffer for every part: no per-row text.
        assert_eq!(page.text, "b122ü-3");
        let key = page.key(1).unwrap();
        let texts: Vec<_> = key
            .parts()
            .iter()
            .map(|p| (p.as_str(), p.type_oid()))
            .collect();
        assert_eq!(
            texts,
            [("", TEXT), ("22", INT4)],
            "empty text is kept apart"
        );
        assert_eq!(page.key(2).unwrap().parts()[0].as_str(), "ü");
        assert_eq!(page.version(0), Some(RowVersion(700)));
        assert_eq!(page.key(0).unwrap().bytes(), 2);
    }

    #[test]
    fn a_key_that_is_too_large_or_incomplete_is_never_kept() {
        let mut page = keys(&[TEXT]);
        let big = "x".repeat(MAX_KEY_BYTES + 1);
        let limit = "y".repeat(MAX_KEY_BYTES);
        page.push([Some(limit.as_str())].into_iter(), Some("1"), Some("8192"));
        // The server sent a preview of an oversized key: never a key.
        page.push([Some(&big[..513])].into_iter(), Some("2"), Some("8193"));
        page.push([Some("short")].into_iter(), Some("3"), None);
        page.push([None].into_iter(), Some("4"), Some("0"));
        assert_eq!(page.key(0).unwrap().bytes(), MAX_KEY_BYTES);
        assert_eq!(
            page.key(1),
            Err(ReadOnlyReason::KeyTooLarge {
                bytes: MAX_KEY_BYTES + 1
            })
        );
        assert_eq!(page.key(2), Err(ReadOnlyReason::KeyUnavailable));
        assert_eq!(page.key(3), Err(ReadOnlyReason::KeyUnavailable));
        assert_eq!(page.text.len(), MAX_KEY_BYTES, "nothing kept of the others");

        // Parts that do not add up to the measured size (a truncated part).
        let mut short = keys(&[TEXT, TEXT]);
        short.push([Some("abc"), Some("de")].into_iter(), Some("9"), Some("6"));
        assert_eq!(short.key(0), Err(ReadOnlyReason::KeyUnavailable));
        // A missing version.
        let mut unversioned = keys(&[TEXT]);
        unversioned.push([Some("a")].into_iter(), None, Some("1"));
        assert_eq!(unversioned.key(0), Err(ReadOnlyReason::KeyUnavailable));
    }

    #[test]
    fn read_only_reasons_say_why() {
        assert!(
            ReadOnlyReason::NoPrimaryKey
                .message()
                .contains("no primary key")
        );
        assert!(
            ReadOnlyReason::VersionNotReadable
                .message()
                .contains("xmin")
        );
        let large = ReadOnlyReason::KeyTooLarge { bytes: 9000 }.message();
        assert!(
            large.contains("9000 bytes") && large.contains("8 KiB"),
            "{large}"
        );
    }

    #[test]
    fn typed_text_is_sent_as_text_with_its_own_type() {
        let numeric = TypedText::forged(1700, "12345678901234567890.123456789012345678901");
        let mut out = BytesMut::new();
        assert!(matches!(
            numeric.to_sql_checked(&Type::NUMERIC, &mut out),
            Ok(IsNull::No)
        ));
        assert_eq!(&out[..], numeric.as_str().as_bytes());
        assert!(matches!(
            numeric.encode_format(&Type::NUMERIC),
            Format::Text
        ));
        assert_eq!(numeric.param_type(), Type::NUMERIC);
        // An enum or domain has no built-in type; its own oid is sent.
        let custom = TypedText::forged(90_001, "paid");
        assert_eq!(custom.param_type().oid(), 90_001);
    }

    #[test]
    fn a_value_is_returned_only_for_exactly_the_key_that_was_read() {
        let key = RowKey::forged(vec![TypedText::forged(1700, "1.0")]);
        let read = RowVersion(10);
        let outcome = |content, size, xmin, key_text: &'static str| {
            let row: [Option<&'static str>; 4] = [content, size, xmin, Some(key_text)];
            value_outcome(|index| row[index], TEXT, &key, read, ValueLimit::Inline)
        };
        assert_eq!(
            outcome(Some("v"), Some("1"), Some("10"), "1.0"),
            Ok(ValueOutcome::Loaded {
                value: FullValue::Text(TypedText::forged(TEXT, "v")),
                version: read,
                changed: false
            })
        );
        assert!(matches!(
            outcome(Some(""), Some("0"), Some("11"), "1.0"),
            Ok(ValueOutcome::Loaded {
                value: FullValue::Text(_),
                changed: true,
                ..
            })
        ));
        assert!(matches!(
            outcome(None, None, Some("10"), "1.0"),
            Ok(ValueOutcome::Loaded {
                value: FullValue::Null,
                ..
            })
        ));
        assert_eq!(
            outcome(Some("v"), Some("1"), Some("10"), "1.00"),
            Ok(ValueOutcome::Rekeyed)
        );
        assert_eq!(
            outcome(None, Some("2000000"), Some("10"), "1.0"),
            Ok(ValueOutcome::TooLarge {
                bytes: 2_000_000,
                limit: ValueLimit::Inline
            })
        );
        // A value cut on the way is never taken as the value.
        assert!(outcome(Some("ab"), Some("3"), Some("10"), "1.0").is_err());
    }
}
