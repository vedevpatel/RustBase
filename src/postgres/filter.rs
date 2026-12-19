//! Typed filters (P2.1c.1; architecture §3).
//!
//! A filter is a tree of conditions under explicit AND and OR groups. Each
//! condition names a column by its catalog identity (`attnum` and the type
//! it had when the filter was made), an operator from a fixed list, and
//! values a person typed. Nothing in it is SQL: the SQL is written here,
//! from the table's metadata, and every value is a bound parameter.
//!
//! - [`Filter`]: the tree, normalised and checked against fixed bounds when
//!   it is made ([`Filter::new`]). Two filters are the same view only when
//!   their trees are equal, values and grouping included: `a AND (b OR c)`
//!   and `(a AND b) OR c` never compare equal, so a cursor, a cached page or
//!   a read in flight of one is never taken for the other.
//! - [`render`]: the filter against one read of a table's metadata. It
//!   refuses a column that is gone or has another type now, and an operator
//!   the column's type does not support, before anything is sent. It returns
//!   the predicate and its parameters ([`FilterSql`]).
//!
//! **Values.** Each value is sent as [`TextParam`]: text in the text format
//! with a type oid, which the server's own input function parses, exactly as
//! P2.1d sends keys. Numeric stays exact, enum labels and array literals are
//! checked by the server, and a value the type cannot read fails the read
//! with its SQLSTATE, never with the value. Comparisons bind the column's
//! base type (a domain's own type would apply its constraints to the value
//! searched for); text matching binds `text`.
//!
//! **NULL, empty text and "NULL".** SQL NULL is never a value: it is asked
//! for with `IS NULL` and `IS NOT NULL`. An empty value is the empty string,
//! and the text `NULL` is those four characters (for a text column, the
//! string; for an integer column, a value the server refuses).
//!
//! **Three-valued logic.** A condition on a NULL column is unknown, and a
//! row is shown only when the whole filter is true. So `<>` and `NOT IN`
//! never show rows where the column is NULL (as in SQL: `x NOT IN (1, 2)`
//! is unknown for a NULL `x`); a filter that wants them says `OR x IS
//! NULL`. A list holds no NULLs (they would make `NOT IN` match nothing).
//!
//! **Text matching.** `LIKE` and `ILIKE` take the pattern as typed: `%` and
//! `_` are wildcards and `\` escapes them. Contains, starts with and ends
//! with match the typed text literally: `%`, `_` and `\` in it are escaped
//! here, then the wildcards are added.
//!
//! **Operators** are `OPERATOR(pg_catalog.…)`, whatever the search path.
//! Comparisons, equality and lists need the column's type to be orderable
//! as keyset paging defines it (a default btree operator class built from
//! pg_catalog's operators), so `=` is the type's own equality. Text matching
//! needs a system text type (`text`, `varchar`, `char(n)`, `name`), through
//! domains. Containment (`@>`) needs an array or `jsonb`. `IS [NOT] NULL`
//! works on any column. Extension types such as `citext` are not filtered
//! by value (see E.1).

use std::fmt;
use std::hash::Hash;

use tokio_postgres::types::{ToSql, Type};

use super::connection::identifier;
use super::metadata::{Column, TableMeta};
use super::value::TextParam;

/// Conditions in one filter.
pub(super) const MAX_CONDITIONS: usize = 32;
/// Groups nested in one filter, the outermost included.
pub(super) const MAX_DEPTH: usize = 4;
/// Values in one `IN` or `NOT IN` list.
pub(super) const MAX_LIST_VALUES: usize = 100;
/// Values bound by one filter, lists included. With the cursor's values
/// (bounded by the 8 KiB cursor) a read stays far below PostgreSQL's 65,535.
pub(super) const MAX_VALUES: usize = 256;
/// Bytes of all of one filter's values together.
pub(super) const MAX_VALUE_BYTES: usize = 64 * 1024;

/// Text a person typed as a filter's value. Its `Debug` never shows it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct FilterValue(Box<str>);

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
)]
impl FilterValue {
    pub fn new(text: impl Into<Box<str>>) -> Self {
        Self(text.into())
    }

    fn len(&self) -> usize {
        self.0.len()
    }
}

impl fmt::Debug for FilterValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.0.len())
    }
}

/// A column as the catalog names it: by `attnum`, which survives renames,
/// and the type it had when the filter was made, so a filter is never
/// applied to a column that was retyped since (its values were typed for
/// the old type).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ColumnRef {
    pub attnum: i16,
    pub type_oid: u32,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
)]
impl ColumnRef {
    /// Column `column` of `meta`, as it is now.
    pub fn of(meta: &TableMeta, column: usize) -> Self {
        Self {
            attnum: meta.columns[column].attnum,
            type_oid: meta.columns[column].type_oid,
        }
    }
}

/// The operators a filter can use; nothing else is ever written.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Operator {
    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    IsNull,
    IsNotNull,
    /// `LIKE` with the pattern as typed.
    Like,
    /// `ILIKE` with the pattern as typed.
    ILike,
    /// The typed text anywhere in the value, literally.
    Contains {
        ignore_case: bool,
    },
    StartsWith {
        ignore_case: bool,
    },
    EndsWith {
        ignore_case: bool,
    },
    In,
    NotIn,
    /// `@>`: the array holds every element given, or the `jsonb` value
    /// holds the given structure.
    ContainsAll,
}

/// How many values an operator takes.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arity {
    None,
    One,
    List,
}

/// Which kind of column an operator needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Needs {
    Anything,
    Orderable,
    Text,
    Container,
}

impl Operator {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
    )]
    fn arity(self) -> Arity {
        match self {
            Self::IsNull | Self::IsNotNull => Arity::None,
            Self::In | Self::NotIn => Arity::List,
            _ => Arity::One,
        }
    }

    fn needs(self) -> Needs {
        match self {
            Self::IsNull | Self::IsNotNull => Needs::Anything,
            Self::Equal
            | Self::NotEqual
            | Self::Less
            | Self::LessOrEqual
            | Self::Greater
            | Self::GreaterOrEqual
            | Self::In
            | Self::NotIn => Needs::Orderable,
            Self::Like
            | Self::ILike
            | Self::Contains { .. }
            | Self::StartsWith { .. }
            | Self::EndsWith { .. } => Needs::Text,
            Self::ContainsAll => Needs::Container,
        }
    }

    /// As a person would read it, for messages.
    pub fn label(self) -> &'static str {
        match self {
            Self::Equal => "=",
            Self::NotEqual => "<>",
            Self::Less => "<",
            Self::LessOrEqual => "<=",
            Self::Greater => ">",
            Self::GreaterOrEqual => ">=",
            Self::IsNull => "is null",
            Self::IsNotNull => "is not null",
            Self::Like => "like",
            Self::ILike => "ilike",
            Self::Contains { .. } => "contains",
            Self::StartsWith { .. } => "starts with",
            Self::EndsWith { .. } => "ends with",
            Self::In => "in",
            Self::NotIn => "not in",
            Self::ContainsAll => "contains (@>)",
        }
    }

    /// Whether a column of this kind supports it.
    fn supports(self, column: &Column) -> bool {
        match self.needs() {
            Needs::Anything => true,
            Needs::Orderable => column.orderable,
            Needs::Text => matches!(
                column.base_type(),
                Some("text" | "varchar" | "bpchar" | "name")
            ),
            Needs::Container => column.is_array() || column.base_type() == Some("jsonb"),
        }
    }
}

/// An operator's values.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
)]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Operand {
    None,
    One(FilterValue),
    List(Box<[FilterValue]>),
}

/// One condition: a column, an operator and its values.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Condition {
    pub column: ColumnRef,
    pub operator: Operator,
    pub operand: Operand,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
)]
impl Condition {
    pub fn new(column: ColumnRef, operator: Operator, operand: Operand) -> Self {
        Self {
            column,
            operator,
            operand,
        }
    }

    /// `operator` with no value (`IS NULL`, `IS NOT NULL`).
    pub fn unary(column: ColumnRef, operator: Operator) -> Self {
        Self::new(column, operator, Operand::None)
    }

    /// `operator` with one value.
    pub fn value(column: ColumnRef, operator: Operator, value: &str) -> Self {
        Self::new(column, operator, Operand::One(FilterValue::new(value)))
    }

    /// `IN` or `NOT IN` with these values.
    pub fn list<'a>(
        column: ColumnRef,
        operator: Operator,
        values: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        Self::new(
            column,
            operator,
            Operand::List(values.into_iter().map(FilterValue::new).collect()),
        )
    }

    fn values(&self) -> &[FilterValue] {
        match &self.operand {
            Operand::None => &[],
            Operand::One(value) => std::slice::from_ref(value),
            Operand::List(values) => values,
        }
    }
}

/// A filter's tree: conditions, and groups whose members must all hold
/// (`All`, AND) or of which one must (`Any`, OR).
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
)]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Expr {
    Condition(Condition),
    All(Box<[Expr]>),
    Any(Box<[Expr]>),
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
)]
impl Expr {
    pub fn all(members: impl IntoIterator<Item = Expr>) -> Self {
        Self::All(members.into_iter().collect())
    }

    pub fn any(members: impl IntoIterator<Item = Expr>) -> Self {
        Self::Any(members.into_iter().collect())
    }

    /// The same tree with groups inside groups of their own kind merged
    /// into them, and groups of one member replaced by it. Order is kept.
    /// Equivalent spellings of one grouping then compare equal; different
    /// groupings never do.
    fn normalised(mut self) -> Self {
        fn merge(members: Box<[Expr]>, all: bool) -> Vec<Expr> {
            let mut merged = Vec::with_capacity(members.len());
            for member in members.into_vec() {
                let mut member = member.normalised();
                match (&mut member, all) {
                    (Expr::All(inner), true) | (Expr::Any(inner), false) => {
                        merged.append(&mut std::mem::take(inner).into_vec())
                    }
                    _ => merged.push(member),
                }
            }
            merged
        }
        // `Expr` has a `Drop`, so its members are taken out, not moved out.
        let (mut members, all) = match &mut self {
            Self::Condition(_) => return self,
            Self::All(members) => (merge(std::mem::take(members), true), true),
            Self::Any(members) => (merge(std::mem::take(members), false), false),
        };
        if members.len() == 1 {
            return members.pop().expect("one member");
        }
        if all {
            Self::All(members.into())
        } else {
            Self::Any(members.into())
        }
    }
}

/// Dropping a tree walks it with a list of its own, not the call stack, so a
/// tree of any depth is freed on any thread. [`Filter::new`] refuses deep
/// trees without recursing, but it still has to drop what it refused, and
/// the derived drop recurses once per level.
impl Drop for Expr {
    fn drop(&mut self) {
        let (Self::All(members) | Self::Any(members)) = self else {
            return;
        };
        if members.is_empty() {
            return;
        }
        let mut pending = std::mem::take(members).into_vec();
        while let Some(mut expr) = pending.pop() {
            // Emptied here, so its own drop (at the end of this turn) has
            // nothing left to walk.
            if let Self::All(members) | Self::Any(members) = &mut expr {
                pending.append(&mut std::mem::take(members).into_vec());
            }
        }
    }
}

/// Why a filter cannot be used. Messages name columns and limits, never
/// values.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FilterError {
    EmptyGroup,
    TooDeep,
    TooManyConditions,
    TooManyValues,
    ListTooLong,
    ValuesTooLarge,
    /// An operator was given the wrong number of values.
    WrongValues {
        operator: Operator,
    },
    /// PostgreSQL text cannot hold a NUL character.
    NulCharacter,
    /// No readable column has this `attnum` now.
    ColumnMissing {
        attnum: i16,
    },
    /// Column `column` has another type than when the filter was made.
    ColumnRetyped {
        column: usize,
    },
    /// Column `column`'s type does not support `operator`.
    Unsupported {
        column: usize,
        operator: Operator,
    },
}

impl FilterError {
    /// What to tell the person, with column names from `meta` where the
    /// error is about a column.
    pub fn message(self, meta: &TableMeta) -> String {
        let name = |column: usize| meta.columns[column].name.as_str();
        match self {
            Self::EmptyGroup => "A filter group has no conditions.".into(),
            Self::TooDeep => format!("Filters can nest groups at most {MAX_DEPTH} deep."),
            Self::TooManyConditions => {
                format!("A filter can have at most {MAX_CONDITIONS} conditions.")
            }
            Self::TooManyValues => format!("A filter can have at most {MAX_VALUES} values."),
            Self::ListTooLong => {
                format!("A list can have at most {MAX_LIST_VALUES} values.")
            }
            Self::ValuesTooLarge => format!(
                "A filter's values can total at most {} KiB.",
                MAX_VALUE_BYTES / 1024
            ),
            Self::WrongValues { operator } => {
                format!(
                    "\"{}\" was given the wrong number of values.",
                    operator.label()
                )
            }
            Self::NulCharacter => "A filter value contains a NUL character, which PostgreSQL \
                                   text cannot hold."
                .into(),
            Self::ColumnMissing { .. } => "A filtered column no longer exists or is no longer \
                                           readable. Clear the filter to continue."
                .into(),
            Self::ColumnRetyped { column } => format!(
                "Column \"{}\" changed type since the filter was made. Clear the filter to \
                 continue.",
                name(column)
            ),
            Self::Unsupported { column, operator } => format!(
                "Column \"{}\" ({}) cannot be filtered with \"{}\".",
                name(column),
                meta.columns[column].type_name,
                operator.label()
            ),
        }
    }
}

/// A checked filter tree; see the module documentation.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Filter {
    root: Expr,
}

impl Filter {
    /// `root`, normalised (see [`Expr::normalised`]), if it is within every
    /// bound: at most [`MAX_DEPTH`] nested groups, [`MAX_CONDITIONS`]
    /// conditions, [`MAX_VALUES`] values (lists of at most
    /// [`MAX_LIST_VALUES`]) of [`MAX_VALUE_BYTES`] together, no empty group,
    /// and each operator with the values it takes.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
    )]
    pub fn new(root: Expr) -> Result<Self, FilterError> {
        // The tree as given first, without recursion: an empty group
        // anywhere is refused before normalising could merge it away, and
        // nesting deeper than the bound is refused before anything recurses
        // into it.
        check_shape(&root)?;
        let root = root.normalised();
        let mut tally = Tally::default();
        tally.walk(&root, 0)?;
        Ok(Self { root })
    }

    /// One condition.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
    )]
    pub fn condition(condition: Condition) -> Result<Self, FilterError> {
        Self::new(Expr::Condition(condition))
    }

    /// Heap bytes held: the tree's nodes and the values' text.
    pub fn heap_bytes(&self) -> usize {
        fn walk(expr: &Expr) -> usize {
            match expr {
                Expr::Condition(condition) => {
                    let values = condition.values();
                    let list = match &condition.operand {
                        Operand::List(values) => values.len() * size_of::<FilterValue>(),
                        _ => 0,
                    };
                    list + values.iter().map(FilterValue::len).sum::<usize>()
                }
                Expr::All(members) | Expr::Any(members) => members
                    .iter()
                    .map(|member| size_of::<Expr>() + walk(member))
                    .sum(),
            }
        }
        size_of::<Self>() + walk(&self.root)
    }
}

/// The tree as given, before normalising: no group is empty, groups nest
/// at most [`MAX_DEPTH`] deep as written (a group of one member counts, as
/// does a group inside a group of its kind), and there are at most
/// [`MAX_CONDITIONS`] conditions. Iterative, and it stops at the first
/// excess, so no input, however deep or wide, costs more than the bounds
/// allow: every leaf is a condition or an empty group, so it visits at most
/// about `MAX_CONDITIONS × MAX_DEPTH` nodes.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
)]
fn check_shape(root: &Expr) -> Result<(), FilterError> {
    let mut pending = vec![(root, 0usize)];
    let mut conditions = 0;
    while let Some((expr, depth)) = pending.pop() {
        match expr {
            Expr::Condition(_) => {
                conditions += 1;
                if conditions > MAX_CONDITIONS {
                    return Err(FilterError::TooManyConditions);
                }
            }
            Expr::All(members) | Expr::Any(members) => {
                if members.is_empty() {
                    return Err(FilterError::EmptyGroup);
                }
                if depth + 1 > MAX_DEPTH {
                    return Err(FilterError::TooDeep);
                }
                // Each member holds a condition or an empty group, so more
                // members than conditions allowed is an error either way.
                if members.len() > MAX_CONDITIONS {
                    return Err(FilterError::TooManyConditions);
                }
                pending.extend(members.iter().map(|member| (member, depth + 1)));
            }
        }
    }
    Ok(())
}

/// What [`Filter::new`] counts.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
)]
#[derive(Default)]
struct Tally {
    conditions: usize,
    values: usize,
    bytes: usize,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no filter controls yet; P2.1c.2 builds filters")
)]
impl Tally {
    fn walk(&mut self, expr: &Expr, depth: usize) -> Result<(), FilterError> {
        match expr {
            Expr::Condition(condition) => {
                self.conditions += 1;
                if self.conditions > MAX_CONDITIONS {
                    return Err(FilterError::TooManyConditions);
                }
                let wrong = FilterError::WrongValues {
                    operator: condition.operator,
                };
                match (condition.operator.arity(), &condition.operand) {
                    (Arity::None, Operand::None) | (Arity::One, Operand::One(_)) => {}
                    (Arity::List, Operand::List(values)) if values.is_empty() => return Err(wrong),
                    (Arity::List, Operand::List(values)) if values.len() > MAX_LIST_VALUES => {
                        return Err(FilterError::ListTooLong);
                    }
                    (Arity::List, Operand::List(_)) => {}
                    _ => return Err(wrong),
                }
                for value in condition.values() {
                    if value.0.contains('\0') {
                        return Err(FilterError::NulCharacter);
                    }
                    self.values += 1;
                    self.bytes += value.len();
                }
                if self.values > MAX_VALUES {
                    return Err(FilterError::TooManyValues);
                }
                if self.bytes > MAX_VALUE_BYTES {
                    return Err(FilterError::ValuesTooLarge);
                }
                Ok(())
            }
            Expr::All(members) | Expr::Any(members) => {
                if members.is_empty() {
                    return Err(FilterError::EmptyGroup);
                }
                if depth + 1 > MAX_DEPTH {
                    return Err(FilterError::TooDeep);
                }
                members
                    .iter()
                    .try_for_each(|member| self.walk(member, depth + 1))
            }
        }
    }
}

/// A filter written for one read of a table: the predicate, over the
/// relation aliased `source`, with its values as `$1` … `$n`, and the
/// values in that order.
#[derive(Debug)]
pub(super) struct FilterSql {
    pub sql: String,
    params: Vec<TextParam>,
}

impl FilterSql {
    /// How many parameters the predicate binds: the cursor's are numbered
    /// after them.
    pub fn len(&self) -> usize {
        self.params.len()
    }

    /// The parameters, in order.
    pub fn params(&self) -> impl Iterator<Item = (&(dyn ToSql + Sync), Type)> {
        self.params
            .iter()
            .map(|param| (param as &(dyn ToSql + Sync), param.param_type()))
    }

    /// Heap bytes held.
    pub fn heap_bytes(&self) -> usize {
        self.sql.capacity()
            + self.params.capacity() * size_of::<TextParam>()
            + self.params.iter().map(TextParam::heap_bytes).sum::<usize>()
    }

    #[cfg(test)]
    pub fn param_texts(&self) -> Vec<(&str, u32)> {
        self.params
            .iter()
            .map(|param| (param.as_str(), param.type_oid()))
            .collect()
    }
}

/// `text`'s oid: text matching binds its patterns as `text`.
const TEXT: u32 = 25;

/// `filter` against `meta`, the table's metadata now: every column still
/// there with the type it had, every operator supported by its column's
/// type. Nothing is sent before this succeeds.
pub(super) fn render(filter: &Filter, meta: &TableMeta) -> Result<FilterSql, FilterError> {
    render_grouped(filter, meta, true)
}

/// [`render`] with the groups' parentheses left out: the negative control
/// for grouping, whose AND then binds tighter than the filter said.
#[cfg(test)]
pub(super) fn render_ungrouped(
    filter: &Filter,
    meta: &TableMeta,
) -> Result<FilterSql, FilterError> {
    render_grouped(filter, meta, false)
}

fn render_grouped(
    filter: &Filter,
    meta: &TableMeta,
    grouped: bool,
) -> Result<FilterSql, FilterError> {
    let mut out = FilterSql {
        sql: String::new(),
        params: Vec::new(),
    };
    write(&filter.root, meta, &mut out, grouped)?;
    Ok(out)
}

fn write(
    expr: &Expr,
    meta: &TableMeta,
    out: &mut FilterSql,
    grouped: bool,
) -> Result<(), FilterError> {
    let (members, joint) = match expr {
        Expr::Condition(condition) => return condition_sql(condition, meta, out),
        Expr::All(members) => (members, " AND "),
        Expr::Any(members) => (members, " OR "),
    };
    if grouped {
        out.sql.push('(');
    }
    for (index, member) in members.iter().enumerate() {
        if index > 0 {
            out.sql.push_str(joint);
        }
        write(member, meta, out, grouped)?;
    }
    if grouped {
        out.sql.push(')');
    }
    Ok(())
}

fn condition_sql(
    condition: &Condition,
    meta: &TableMeta,
    out: &mut FilterSql,
) -> Result<(), FilterError> {
    let ColumnRef { attnum, type_oid } = condition.column;
    let index = meta
        .columns
        .iter()
        .position(|column| column.attnum == attnum)
        .ok_or(FilterError::ColumnMissing { attnum })?;
    let column = &meta.columns[index];
    if column.type_oid != type_oid {
        return Err(FilterError::ColumnRetyped { column: index });
    }
    let operator = condition.operator;
    if !operator.supports(column) {
        return Err(FilterError::Unsupported {
            column: index,
            operator,
        });
    }
    let name = format!("source.{}", identifier(&column.name));
    let mut bind = |type_oid: u32, text: Box<str>| {
        out.params.push(TextParam::new(type_oid, text));
        format!("${}", out.params.len())
    };
    let one = |values: &[FilterValue]| values[0].0.clone();
    let values = condition.values();
    let compare = |op: &str, param: String| format!("{name} OPERATOR(pg_catalog.{op}) {param}");
    let sql = match operator {
        Operator::IsNull => format!("{name} IS NULL"),
        Operator::IsNotNull => format!("{name} IS NOT NULL"),
        Operator::Equal => compare("=", bind(column.base_oid, one(values))),
        // `NOT (x = v)`: the same three-valued result as `x <> v`, with the
        // operator every orderable type has.
        Operator::NotEqual => format!("NOT ({})", compare("=", bind(column.base_oid, one(values)))),
        Operator::Less => compare("<", bind(column.base_oid, one(values))),
        Operator::LessOrEqual => compare("<=", bind(column.base_oid, one(values))),
        Operator::Greater => compare(">", bind(column.base_oid, one(values))),
        Operator::GreaterOrEqual => compare(">=", bind(column.base_oid, one(values))),
        Operator::Like => compare("~~", bind(TEXT, one(values))),
        Operator::ILike => compare("~~*", bind(TEXT, one(values))),
        Operator::Contains { ignore_case }
        | Operator::StartsWith { ignore_case }
        | Operator::EndsWith { ignore_case } => {
            let literal = escape_like(&values[0].0);
            let pattern = match operator {
                Operator::Contains { .. } => format!("%{literal}%"),
                Operator::StartsWith { .. } => format!("{literal}%"),
                _ => format!("%{literal}"),
            };
            compare(
                if ignore_case { "~~*" } else { "~~" },
                bind(TEXT, pattern.into()),
            )
        }
        Operator::In | Operator::NotIn => {
            let params: Vec<String> = values
                .iter()
                .map(|value| bind(column.base_oid, value.0.clone()))
                .collect();
            // An array column's values are arrays: `ARRAY[$1, $2]` of them
            // would be one multidimensional array, which `= ANY` walks
            // element by element (a type error, or an error for arrays of
            // unequal lengths). So each is compared whole, with the array
            // type's own equality. Scalars keep `= ANY`, which an index
            // can use.
            let any = if column.is_array() {
                params
                    .iter()
                    .map(|param| format!("{name} OPERATOR(pg_catalog.=) {param}"))
                    .collect::<Vec<_>>()
                    .join(" OR ")
            } else {
                format!(
                    "{name} OPERATOR(pg_catalog.=) ANY (ARRAY[{}])",
                    params.join(", ")
                )
            };
            if operator == Operator::In {
                any
            } else {
                format!("NOT ({any})")
            }
        }
        Operator::ContainsAll => compare("@>", bind(column.base_oid, one(values))),
    };
    out.sql.push('(');
    out.sql.push_str(&sql);
    out.sql.push(')');
    Ok(())
}

/// `text` as a LIKE pattern that matches exactly it: the escape character
/// (backslash, LIKE's default, which `~~` and `~~*` use) and the wildcards
/// `%` and `_` are escaped.
fn escape_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    for c in text.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const INT4: u32 = 23;
    const TEXT_OID: u32 = 25;
    const JSONB: u32 = 3802;
    const JSON: u32 = 114;
    const INT4_ARRAY: u32 = 1007;

    /// id int4 PK, name text, doc jsonb, raw json, tags int4[].
    fn meta() -> TableMeta {
        TableMeta::for_test(&[
            ("id", "int4", INT4, "N", Some(1), true, true),
            ("name", "text", TEXT_OID, "S", None, false, true),
            ("doc", "jsonb", JSONB, "U", None, false, true),
            ("raw", "json", JSON, "U", None, false, false),
            ("tags", "_int4", INT4_ARRAY, "A", None, false, true),
        ])
    }

    fn col(meta: &TableMeta, index: usize) -> ColumnRef {
        ColumnRef::of(meta, index)
    }

    fn cond(meta: &TableMeta, index: usize, operator: Operator, value: &str) -> Expr {
        Expr::Condition(Condition::value(col(meta, index), operator, value))
    }

    fn rendered(filter: Expr) -> FilterSql {
        let meta = meta();
        render(&Filter::new(filter).unwrap(), &meta).unwrap()
    }

    #[test]
    fn conditions_bind_values_with_the_columns_base_type() {
        let meta = meta();
        let sql = rendered(Expr::all([
            cond(&meta, 0, Operator::GreaterOrEqual, "10"),
            cond(&meta, 1, Operator::Equal, ""),
            Expr::Condition(Condition::unary(col(&meta, 3), Operator::IsNull)),
        ]));
        assert_eq!(
            sql.sql,
            "((source.\"id\" OPERATOR(pg_catalog.>=) $1) AND \
             (source.\"name\" OPERATOR(pg_catalog.=) $2) AND (source.\"raw\" IS NULL))"
        );
        assert_eq!(sql.param_texts(), [("10", INT4), ("", TEXT_OID)]);
    }

    #[test]
    fn grouping_is_explicit_and_never_collides() {
        let meta = meta();
        let a = || cond(&meta, 0, Operator::Equal, "1");
        let b = || cond(&meta, 1, Operator::Equal, "b");
        let c = || cond(&meta, 0, Operator::Equal, "3");
        let left = Filter::new(Expr::all([a(), Expr::any([b(), c()])])).unwrap();
        let right = Filter::new(Expr::any([Expr::all([a(), b()]), c()])).unwrap();
        assert_ne!(left, right, "a AND (b OR c) is not (a AND b) OR c");
        assert_eq!(
            render(&left, &meta).unwrap().sql,
            "((source.\"id\" OPERATOR(pg_catalog.=) $1) AND \
             ((source.\"name\" OPERATOR(pg_catalog.=) $2) OR (source.\"id\" OPERATOR(pg_catalog.=) $3)))"
        );
        assert_eq!(
            render(&right, &meta).unwrap().sql,
            "(((source.\"id\" OPERATOR(pg_catalog.=) $1) AND (source.\"name\" OPERATOR(pg_catalog.=) $2)) OR \
             (source.\"id\" OPERATOR(pg_catalog.=) $3))"
        );
        // Values are part of the identity, and so is their order in a list.
        let one = Filter::new(cond(&meta, 0, Operator::Equal, "1")).unwrap();
        let other = Filter::new(cond(&meta, 0, Operator::Equal, "01")).unwrap();
        assert_ne!(one, other);
        let ab = Filter::condition(Condition::list(col(&meta, 0), Operator::In, ["1", "2"]));
        let ba = Filter::condition(Condition::list(col(&meta, 0), Operator::In, ["2", "1"]));
        assert_ne!(ab, ba);
        // Equivalent spellings of one grouping are one view.
        let nested = Filter::new(Expr::all([Expr::all([a(), b()]), Expr::any([c()])])).unwrap();
        let flat = Filter::new(Expr::all([a(), b(), c()])).unwrap();
        assert_eq!(nested, flat);
        use std::hash::BuildHasher as _;
        let state = std::hash::RandomState::new();
        assert_eq!(state.hash_one(&nested), state.hash_one(&flat));
    }

    #[test]
    fn null_empty_and_the_text_null_stay_apart() {
        let meta = meta();
        let is_null = Filter::condition(Condition::unary(col(&meta, 1), Operator::IsNull)).unwrap();
        let empty = Filter::new(cond(&meta, 1, Operator::Equal, "")).unwrap();
        let word = Filter::new(cond(&meta, 1, Operator::Equal, "NULL")).unwrap();
        assert_ne!(is_null, empty);
        assert_ne!(empty, word);
        assert_eq!(
            render(&is_null, &meta).unwrap().len(),
            0,
            "NULL is never bound"
        );
        assert_eq!(
            render(&word, &meta).unwrap().param_texts(),
            [("NULL", TEXT_OID)]
        );
        // An operator that needs a value refuses none, and the reverse.
        assert_eq!(
            Filter::condition(Condition::unary(col(&meta, 1), Operator::Equal)),
            Err(FilterError::WrongValues {
                operator: Operator::Equal
            })
        );
        assert!(Filter::condition(Condition::value(col(&meta, 1), Operator::IsNull, "x")).is_err());
    }

    #[test]
    fn lists_bind_each_value_and_not_in_keeps_sql_semantics() {
        let meta = meta();
        let sql = rendered(Expr::Condition(Condition::list(
            col(&meta, 0),
            Operator::NotIn,
            ["1", "2", "3"],
        )));
        assert_eq!(
            sql.sql,
            "(NOT (source.\"id\" OPERATOR(pg_catalog.=) ANY (ARRAY[$1, $2, $3])))"
        );
        assert_eq!(sql.len(), 3);
        assert_eq!(
            Filter::condition(Condition::list(col(&meta, 0), Operator::In, [])),
            Err(FilterError::WrongValues {
                operator: Operator::In
            })
        );
        let long: Vec<String> = (0..=MAX_LIST_VALUES).map(|i| i.to_string()).collect();
        assert_eq!(
            Filter::condition(Condition::list(
                col(&meta, 0),
                Operator::In,
                long.iter().map(String::as_str)
            )),
            Err(FilterError::ListTooLong)
        );
    }

    #[test]
    fn literal_text_matches_escape_wildcards() {
        let meta = meta();
        for (operator, typed, pattern, op) in [
            (
                Operator::Contains { ignore_case: false },
                "50%_off\\",
                "%50\\%\\_off\\\\%",
                "~~",
            ),
            (
                Operator::StartsWith { ignore_case: true },
                "a_b",
                "a\\_b%",
                "~~*",
            ),
            (Operator::EndsWith { ignore_case: false }, "%", "%\\%", "~~"),
            (Operator::Like, "a%_", "a%_", "~~"),
            (Operator::ILike, "A%", "A%", "~~*"),
        ] {
            let sql = rendered(cond(&meta, 1, operator, typed));
            assert_eq!(sql.param_texts(), [(pattern, TEXT_OID)], "{operator:?}");
            assert!(
                sql.sql.contains(&format!("OPERATOR(pg_catalog.{op}) $1")),
                "{}",
                sql.sql
            );
        }
    }

    #[test]
    fn operators_are_checked_against_the_columns_type() {
        let meta = meta();
        let check = |index: usize, operator: Operator| {
            let operand = match operator.arity() {
                Arity::None => Operand::None,
                Arity::One => Operand::One(FilterValue::new("1")),
                Arity::List => Operand::List(vec![FilterValue::new("1")].into()),
            };
            render(
                &Filter::condition(Condition::new(col(&meta, index), operator, operand)).unwrap(),
                &meta,
            )
            .err()
        };
        let unsupported = |column, operator| Some(FilterError::Unsupported { column, operator });
        assert_eq!(check(0, Operator::Less), None);
        assert_eq!(check(0, Operator::Like), unsupported(0, Operator::Like));
        assert_eq!(
            check(0, Operator::ContainsAll),
            unsupported(0, Operator::ContainsAll)
        );
        assert_eq!(check(1, Operator::Contains { ignore_case: true }), None);
        assert_eq!(check(2, Operator::ContainsAll), None, "jsonb @>");
        assert_eq!(check(2, Operator::Equal), None, "jsonb has btree equality");
        assert_eq!(
            check(3, Operator::Equal),
            unsupported(3, Operator::Equal),
            "json has no ="
        );
        assert_eq!(
            check(3, Operator::ContainsAll),
            unsupported(3, Operator::ContainsAll)
        );
        assert_eq!(
            check(3, Operator::IsNotNull),
            None,
            "any column can be NULL-tested"
        );
        assert_eq!(check(4, Operator::ContainsAll), None, "arrays @>");
        assert_eq!(
            check(4, Operator::StartsWith { ignore_case: false }),
            unsupported(4, Operator::StartsWith { ignore_case: false })
        );
    }

    #[test]
    fn a_column_gone_or_retyped_is_refused_before_anything_is_sent() {
        let meta = meta();
        let gone = ColumnRef {
            attnum: 99,
            type_oid: INT4,
        };
        let retyped = ColumnRef {
            attnum: 1,
            type_oid: TEXT_OID,
        };
        for (column, error) in [
            (gone, FilterError::ColumnMissing { attnum: 99 }),
            (retyped, FilterError::ColumnRetyped { column: 0 }),
        ] {
            let filter = Filter::condition(Condition::value(column, Operator::Equal, "1")).unwrap();
            assert_eq!(render(&filter, &meta).err(), Some(error));
        }
        assert!(
            FilterError::ColumnRetyped { column: 0 }
                .message(&meta)
                .contains("\"id\"")
        );
    }

    #[test]
    fn empty_groups_are_refused_wherever_they_are_nested() {
        let meta = meta();
        let a = || cond(&meta, 0, Operator::Equal, "1");
        for (what, expr) in [
            ("AND of AND()", Expr::all([a(), Expr::all([])])),
            ("OR of OR()", Expr::any([a(), Expr::any([])])),
            (
                "AND of OR of AND()",
                Expr::all([a(), Expr::any([Expr::all([])])]),
            ),
            ("AND(AND())", Expr::all([Expr::all([])])),
            ("OR(OR(OR()))", Expr::any([Expr::any([Expr::any([])])])),
        ] {
            // Normalising alone would merge each of these away: `a AND ()`
            // becomes `a`.
            assert_eq!(
                Filter::new(expr).err(),
                Some(FilterError::EmptyGroup),
                "{what}"
            );
        }
    }

    #[test]
    fn nesting_is_bounded_as_written_before_normalising() {
        let meta = meta();
        let leaf = || cond(&meta, 0, Operator::Equal, "1");
        let wrapped = |levels: usize, all: bool| {
            let mut expr = leaf();
            for _ in 0..levels {
                expr = if all {
                    Expr::all([expr, leaf()])
                } else {
                    Expr::any([expr])
                };
            }
            expr
        };
        // Same-operator groups: normalised they are one group, but as
        // written they nest, and that is what is bounded.
        assert!(Filter::new(wrapped(MAX_DEPTH, true)).is_ok());
        assert_eq!(
            Filter::new(wrapped(MAX_DEPTH + 1, true)).err(),
            Some(FilterError::TooDeep)
        );
        assert_eq!(
            Filter::new(wrapped(MAX_DEPTH + 1, false)).err(),
            Some(FilterError::TooDeep),
            "single-member wrappers count too"
        );
        // Very deep input is refused, and then discarded, without recursing
        // into it, on this thread's ordinary stack.
        assert_eq!(
            Filter::new(deep_chain(&meta, 100_000)).err(),
            Some(FilterError::TooDeep)
        );
        // Too wide: refused before its members are visited.
        assert_eq!(
            Filter::new(Expr::any((0..=MAX_CONDITIONS).map(|_| leaf()))).err(),
            Some(FilterError::TooManyConditions)
        );
    }

    /// `levels` single-member groups around one condition, built without
    /// recursion.
    fn deep_chain(meta: &TableMeta, levels: usize) -> Expr {
        let mut expr = cond(meta, 0, Operator::Equal, "1");
        for level in 0..levels {
            expr = if level % 2 == 0 {
                Expr::all([expr])
            } else {
                Expr::any([expr])
            };
        }
        expr
    }

    #[test]
    fn rejected_trees_are_discarded_without_recursion() {
        let meta = meta();
        let leaf = || cond(&meta, 0, Operator::Equal, "1");
        let refused = |expr: Expr| {
            assert!(matches!(
                Filter::new(expr).err(),
                Some(
                    FilterError::TooDeep | FilterError::EmptyGroup | FilterError::TooManyConditions
                )
            ));
        };
        // An invalid shallow branch beside a deeply nested sibling, in
        // either order: whichever the check reaches first, the whole tree
        // is dropped afterwards.
        for empty in [Expr::all([]), Expr::any([Expr::all([])])] {
            refused(Expr::all([empty, deep_chain(&meta, 100_000)]));
        }
        refused(Expr::all([deep_chain(&meta, 100_000), Expr::any([])]));
        refused(Expr::any([
            deep_chain(&meta, 100_000),
            Expr::all((0..=MAX_CONDITIONS).map(|_| leaf())),
        ]));
        // Deep on both sides, and deep with a condition at every level.
        refused(Expr::all([
            deep_chain(&meta, 100_000),
            deep_chain(&meta, 100_000),
        ]));
        let mut comb = leaf();
        for level in 0..100_000 {
            comb = if level % 2 == 0 {
                Expr::all([comb, leaf()])
            } else {
                Expr::any([leaf(), comb])
            };
        }
        refused(comb);
    }

    /// The same shape with the compiler's recursive drop: a group of groups.
    #[allow(dead_code, reason = "only built and dropped")]
    enum Naive {
        Leaf,
        Group(Box<[Naive]>),
    }

    const NAIVE_CHILD: &str = "RUSTBASE_NAIVE_DROP_CHILD";

    /// Runs only as the child of [`naive_drop_of_the_same_depth_overflows`].
    #[test]
    fn naive_drop_child() {
        if std::env::var_os(NAIVE_CHILD).is_none() {
            return;
        }
        // An ordinary thread's stack, which is also the test harness's.
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(|| {
                let mut tree = Naive::Leaf;
                for _ in 0..100_000 {
                    tree = Naive::Group(Box::new([tree]));
                }
                drop(tree);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    /// Negative control for the tests above: without iterative disposal, a
    /// tree this deep does overflow an ordinary stack, so those tests would
    /// notice. It runs in a child process because the overflow aborts it.
    #[test]
    #[cfg(unix)]
    fn naive_drop_of_the_same_depth_overflows() {
        use std::os::unix::process::ExitStatusExt;
        let name = module_path!().split_once("::").unwrap().1;
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                &format!("{name}::naive_drop_child"),
                "--exact",
                "--nocapture",
            ])
            .env(NAIVE_CHILD, "1")
            .env_remove("RUST_MIN_STACK")
            .output()
            .unwrap();
        // SIGABRT (Rust's overflow handler), SIGSEGV or SIGBUS.
        assert!(
            matches!(output.status.signal(), Some(6 | 10 | 11)),
            "the control must overflow the stack, not {:?}",
            output.status
        );
    }

    #[test]
    fn valid_equivalent_expressions_still_canonicalise() {
        let meta = meta();
        let a = || cond(&meta, 0, Operator::Equal, "1");
        let b = || cond(&meta, 1, Operator::Equal, "b");
        let plain = Filter::new(a()).unwrap();
        for wrapped in [
            Expr::all([a()]),
            Expr::any([Expr::all([a()])]),
            Expr::all([Expr::any([Expr::all([a()])])]),
            Expr::any([Expr::all([Expr::any([Expr::all([a()])])])]),
        ] {
            assert_eq!(Filter::new(wrapped).unwrap(), plain);
        }
        assert_eq!(
            Filter::new(Expr::all([Expr::all([a(), b()]), Expr::any([a()])])).unwrap(),
            Filter::new(Expr::all([a(), b(), a()])).unwrap()
        );
    }

    #[test]
    fn filters_at_every_bound_are_accepted() {
        let meta = meta();
        let leaf = || cond(&meta, 0, Operator::Equal, "1");
        // Exactly the most conditions, in groups exactly the deepest.
        let mut deep = leaf();
        for level in 1..MAX_DEPTH {
            deep = if level % 2 == 0 {
                Expr::all([deep, leaf()])
            } else {
                Expr::any([deep, leaf()])
            };
        }
        let conditions = 1 + (MAX_DEPTH - 1);
        let filler = (0..MAX_CONDITIONS - conditions).map(|_| leaf());
        let full = Expr::all(std::iter::once(deep).chain(filler));
        assert!(
            Filter::new(full).is_ok(),
            "{MAX_CONDITIONS} conditions, {MAX_DEPTH} deep"
        );
        // Exactly the most values, lists exactly the longest.
        let list = |n: usize| {
            Expr::Condition(Condition::list(
                col(&meta, 0),
                Operator::In,
                std::iter::repeat_n("7", n),
            ))
        };
        let lists = Expr::all([
            list(MAX_LIST_VALUES),
            list(MAX_LIST_VALUES),
            list(MAX_VALUES - 2 * MAX_LIST_VALUES),
        ]);
        assert!(Filter::new(lists).is_ok(), "{MAX_VALUES} values");
        // Exactly the most bytes.
        let half = "x".repeat(MAX_VALUE_BYTES / 2);
        let bytes = Expr::all([
            cond(&meta, 1, Operator::Equal, &half),
            cond(&meta, 1, Operator::Equal, &half),
        ]);
        assert!(Filter::new(bytes).is_ok(), "{MAX_VALUE_BYTES} bytes");
    }

    #[test]
    fn array_membership_compares_whole_arrays() {
        let meta = meta();
        let sql = rendered(Expr::Condition(Condition::list(
            col(&meta, 4),
            Operator::NotIn,
            ["{1,2}", "{3}"],
        )));
        assert_eq!(
            sql.sql,
            "(NOT (source.\"tags\" OPERATOR(pg_catalog.=) $1 OR source.\"tags\" OPERATOR(pg_catalog.=) $2))"
        );
        assert_eq!(
            sql.param_texts(),
            [("{1,2}", INT4_ARRAY), ("{3}", INT4_ARRAY)]
        );
        // Scalars keep `= ANY`.
        let sql = rendered(Expr::Condition(Condition::list(
            col(&meta, 0),
            Operator::In,
            ["1", "2"],
        )));
        assert!(
            sql.sql
                .contains("OPERATOR(pg_catalog.=) ANY (ARRAY[$1, $2])"),
            "{}",
            sql.sql
        );
    }

    #[test]
    fn bounds_hold() {
        let meta = meta();
        let leaf = || cond(&meta, 0, Operator::Equal, "1");
        // Alternating groups do not flatten: depth counts them.
        let mut deep = leaf();
        for level in 0..MAX_DEPTH {
            deep = if level % 2 == 0 {
                Expr::all([deep, leaf()])
            } else {
                Expr::any([deep, leaf()])
            };
        }
        assert!(Filter::new(deep.clone()).is_ok());
        assert_eq!(
            Filter::new(Expr::all([Expr::any([deep, leaf()]), leaf()])).err(),
            Some(FilterError::TooDeep)
        );
        assert_eq!(
            Filter::new(Expr::all((0..=MAX_CONDITIONS).map(|_| leaf()))).err(),
            Some(FilterError::TooManyConditions)
        );
        assert_eq!(
            Filter::new(Expr::all([leaf(), Expr::any([])])).err(),
            Some(FilterError::EmptyGroup)
        );
        let list = |n: usize| {
            Expr::Condition(Condition::list(
                col(&meta, 0),
                Operator::In,
                std::iter::repeat_n("7", n),
            ))
        };
        assert_eq!(
            Filter::new(Expr::all([list(100), list(100), list(57)])).err(),
            Some(FilterError::TooManyValues)
        );
        let big = "x".repeat(MAX_VALUE_BYTES / 2 + 1);
        assert_eq!(
            Filter::new(Expr::all([
                cond(&meta, 1, Operator::Equal, &big),
                cond(&meta, 1, Operator::Equal, &big)
            ]))
            .err(),
            Some(FilterError::ValuesTooLarge)
        );
        assert_eq!(
            Filter::new(cond(&meta, 1, Operator::Equal, "a\0b")).err(),
            Some(FilterError::NulCharacter)
        );
    }

    #[test]
    fn values_never_enter_the_sql_text_or_debug_output() {
        let meta = meta();
        let hostile = "x'); DROP TABLE t; --";
        let filter = Filter::new(Expr::any([
            cond(&meta, 1, Operator::Equal, hostile),
            cond(&meta, 1, Operator::Contains { ignore_case: true }, hostile),
            Expr::Condition(Condition::list(col(&meta, 1), Operator::In, [hostile])),
        ]))
        .unwrap();
        let sql = render(&filter, &meta).unwrap();
        assert!(
            !sql.sql.contains("DROP") && !sql.sql.contains('\''),
            "{}",
            sql.sql
        );
        assert_eq!(sql.len(), 3);
        let debug = format!("{filter:?} {sql:?}");
        assert!(!debug.contains("DROP"), "{debug}");
    }
}
