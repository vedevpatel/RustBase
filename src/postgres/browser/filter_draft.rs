//! The filter popover's draft (P2.1c.2): a tree of groups and conditions to
//! change together and apply once. No rendering and no connection.
//!
//! The draft is plain text and choices. [`Draft::check`] turns it into the
//! engine's checked [`Filter`], or says which node is unfinished and why, so
//! editing never reads and a bad draft never reaches PostgreSQL. The engine
//! stays the one place that knows what a filter may be: this module adds only
//! what a person can leave half-done (no column yet, no value yet).
//!
//! **Values.** A value is exactly the text typed: nothing is trimmed, split
//! or parsed. SQL NULL is never a value; `is null` and `is not null` ask for
//! it. An empty value is chosen explicitly (`empty`), so a field left blank
//! is "not finished" and never silently the empty string, and the text
//! `NULL` is those four characters. A list holds one whole value per item, so
//! commas, quotes and braces inside an item are part of it.

use std::fmt;

use super::super::filter::{
    Arity, ColumnRef, Condition, Expr, Filter, MAX_CONDITIONS, MAX_DEPTH, MAX_LIST_VALUES, Operand,
    Operator,
};
use std::collections::HashSet;

use super::super::metadata::{Column, TableMeta};

/// How a group's members combine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::postgres) enum Logic {
    /// Every member holds (AND).
    All,
    /// At least one member holds (OR).
    Any,
}

/// One condition being written. Its `Debug` never shows what was typed.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::postgres) struct Row {
    pub id: u32,
    /// The column's `attnum`; none until chosen.
    pub column: Option<i16>,
    pub operator: Operator,
    /// A single value's text.
    pub text: String,
    /// A single value is the empty string, chosen on purpose.
    pub empty: bool,
    /// A list operator's values, one whole value each.
    pub items: Vec<String>,
}

impl fmt::Debug for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Row {{ id: {}, column: {:?}, operator: {:?}, <{} bytes> }}",
            self.id,
            self.column,
            self.operator,
            self.text.len() + self.items.iter().map(String::len).sum::<usize>()
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::postgres) enum Node {
    Condition(Row),
    Group(Group),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::postgres) struct Group {
    pub id: u32,
    pub logic: Logic,
    pub nodes: Vec<Node>,
}

/// Why a node cannot be applied yet. `node` is a row or group id; none is
/// about the filter as a whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::postgres) struct Problem {
    pub node: Option<u32>,
    pub message: String,
}

/// What a draft asks for.
#[derive(Debug)]
pub(in crate::postgres) enum Outcome {
    /// No conditions: no filter.
    Unfiltered,
    Filter(Filter),
    Invalid(Vec<Problem>),
}

/// Why a node could not be added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::postgres) enum Limit {
    Conditions,
    Depth,
}

impl Limit {
    pub fn message(self) -> String {
        match self {
            Self::Conditions => format!("A filter can have at most {MAX_CONDITIONS} conditions."),
            Self::Depth => format!("Filters can nest groups at most {MAX_DEPTH} deep."),
        }
    }
}

/// The groups and conditions of one filter being edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::postgres) struct Draft {
    root: Group,
    next_id: u32,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            root: Group {
                id: 0,
                logic: Logic::All,
                nodes: Vec::new(),
            },
            next_id: 1,
        }
    }
}

impl Draft {
    /// The draft of the applied filter, to change it from where it is.
    pub fn of(filter: Option<&Filter>, meta: &TableMeta) -> Self {
        let mut draft = Self::default();
        let Some(filter) = filter else {
            return draft;
        };
        let root = match filter.expr() {
            Expr::Condition(_) => {
                let node = draft.node_of(filter.expr(), meta);
                draft.root.nodes.push(node);
                return draft;
            }
            expr => draft.group_of(expr, meta),
        };
        draft.root = root;
        draft.root.id = 0;
        draft
    }

    fn group_of(&mut self, expr: &Expr, meta: &TableMeta) -> Group {
        let (logic, members) = match expr {
            Expr::All(members) => (Logic::All, members),
            Expr::Any(members) => (Logic::Any, members),
            Expr::Condition(_) => unreachable!("a group is built from a group"),
        };
        let id = self.take_id();
        Group {
            id,
            logic,
            nodes: members.iter().map(|m| self.node_of(m, meta)).collect(),
        }
    }

    fn node_of(&mut self, expr: &Expr, meta: &TableMeta) -> Node {
        match expr {
            Expr::Condition(condition) => {
                let id = self.take_id();
                let mut row = Row {
                    id,
                    column: meta
                        .columns
                        .iter()
                        .any(|c| c.attnum == condition.column.attnum)
                        .then_some(condition.column.attnum),
                    operator: condition.operator,
                    text: String::new(),
                    empty: false,
                    items: Vec::new(),
                };
                match &condition.operand {
                    Operand::None => {}
                    Operand::One(value) => {
                        row.text = value.as_str().to_owned();
                        row.empty = row.text.is_empty();
                    }
                    Operand::List(values) => {
                        row.items = values.iter().map(|v| v.as_str().to_owned()).collect();
                    }
                }
                Node::Condition(row)
            }
            group => Node::Group(self.group_of(group, meta)),
        }
    }

    fn take_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn root(&self) -> &Group {
        &self.root
    }

    /// Conditions anywhere in the draft.
    pub fn conditions(&self) -> usize {
        fn count(group: &Group) -> usize {
            group
                .nodes
                .iter()
                .map(|node| match node {
                    Node::Condition(_) => 1,
                    Node::Group(group) => count(group),
                })
                .sum()
        }
        count(&self.root)
    }

    pub fn is_empty(&self) -> bool {
        self.root.nodes.is_empty()
    }

    /// Whether a group at `path` can take another group. The root is group
    /// depth 1, as the engine counts it.
    pub fn can_nest(&self, path: &[usize]) -> bool {
        path.len() + 2 <= MAX_DEPTH
    }

    pub fn clear(&mut self) {
        self.root.nodes.clear();
        self.root.logic = Logic::All;
    }

    /// Where the row or group with `id` is: the index in each group from the
    /// root down. Empty for the root.
    pub fn path_of(&self, id: u32) -> Option<Vec<usize>> {
        fn find(group: &Group, id: u32, path: &mut Vec<usize>) -> bool {
            if group.id == id {
                return true;
            }
            for (index, node) in group.nodes.iter().enumerate() {
                path.push(index);
                let found = match node {
                    Node::Condition(row) => row.id == id,
                    Node::Group(inner) => find(inner, id, path),
                };
                if found {
                    return true;
                }
                path.pop();
            }
            false
        }
        let mut path = Vec::new();
        find(&self.root, id, &mut path).then_some(path)
    }

    pub fn group_mut(&mut self, path: &[usize]) -> Option<&mut Group> {
        let mut group = &mut self.root;
        for &index in path {
            match group.nodes.get_mut(index)? {
                Node::Group(inner) => group = inner,
                Node::Condition(_) => return None,
            }
        }
        Some(group)
    }

    pub fn row_mut(&mut self, path: &[usize]) -> Option<&mut Row> {
        let (last, parent) = path.split_last()?;
        match self.group_mut(parent)?.nodes.get_mut(*last)? {
            Node::Condition(row) => Some(row),
            Node::Group(_) => None,
        }
    }

    /// A row for the first column that takes `=`, else the first column
    /// (which takes `is null`).
    fn new_row(&mut self, meta: &TableMeta) -> Row {
        let column = meta
            .columns
            .iter()
            .find(|column| Operator::Equal.supports(column))
            .or_else(|| meta.columns.first());
        let operator = if column.is_some_and(|c| Operator::Equal.supports(c)) {
            Operator::Equal
        } else {
            Operator::IsNull
        };
        Row {
            id: self.take_id(),
            column: column.map(|c| c.attnum),
            operator,
            text: String::new(),
            empty: false,
            items: Vec::new(),
        }
    }

    /// A condition at the end of the group at `path`; its id.
    pub fn add_condition(&mut self, path: &[usize], meta: &TableMeta) -> Result<u32, Limit> {
        if self.conditions() >= MAX_CONDITIONS {
            return Err(Limit::Conditions);
        }
        let row = self.new_row(meta);
        let id = row.id;
        self.group_mut(path)
            .expect("a group the editor showed")
            .nodes
            .push(Node::Condition(row));
        Ok(id)
    }

    /// A group with one new condition at the end of the group at `path`; the
    /// group's id (an empty group would not be a filter).
    pub fn add_group(&mut self, path: &[usize], meta: &TableMeta) -> Result<u32, Limit> {
        if !self.can_nest(path) {
            return Err(Limit::Depth);
        }
        if self.conditions() >= MAX_CONDITIONS {
            return Err(Limit::Conditions);
        }
        let row = self.new_row(meta);
        let group = Group {
            id: self.take_id(),
            logic: Logic::Any,
            nodes: vec![Node::Condition(row)],
        };
        let id = group.id;
        self.group_mut(path)
            .expect("a group the editor showed")
            .nodes
            .push(Node::Group(group));
        Ok(id)
    }

    /// Removes the node at `path`, and any group it leaves empty.
    pub fn remove(&mut self, path: &[usize]) {
        let Some((last, parent)) = path.split_last() else {
            return;
        };
        if let Some(group) = self.group_mut(parent)
            && *last < group.nodes.len()
        {
            group.nodes.remove(*last);
            if group.nodes.is_empty() && !parent.is_empty() {
                self.remove(parent);
            }
        }
    }

    pub fn set_logic(&mut self, path: &[usize], logic: Logic) {
        if let Some(group) = self.group_mut(path) {
            group.logic = logic;
        }
    }

    /// Another column; keeps the operator when the new column takes it.
    pub fn set_column(&mut self, path: &[usize], attnum: i16, meta: &TableMeta) {
        let Some(column) = meta.columns.iter().find(|c| c.attnum == attnum) else {
            return;
        };
        if let Some(row) = self.row_mut(path) {
            row.column = Some(attnum);
            if !row.operator.supports(column) {
                row.operator = Operator::ALL
                    .into_iter()
                    .find(|operator| operator.supports(column))
                    .unwrap_or(Operator::IsNull);
            }
            reshape(row);
        }
    }

    /// Another operator; what was typed carries over where it still fits.
    pub fn set_operator(&mut self, path: &[usize], operator: Operator) {
        if let Some(row) = self.row_mut(path) {
            row.operator = operator;
            reshape(row);
        }
    }

    /// Adds `value` to a list condition; refused past the list limit.
    pub fn push_item(&mut self, path: &[usize], value: String) -> bool {
        match self.row_mut(path) {
            Some(row) if row.items.len() < MAX_LIST_VALUES => {
                row.items.push(value);
                true
            }
            _ => false,
        }
    }

    /// The filter the draft asks for, or what is unfinished.
    pub fn check(&self, meta: &TableMeta) -> Outcome {
        if self.root.nodes.is_empty() {
            return Outcome::Unfiltered;
        }
        let mut problems = Vec::new();
        let expr = expr_of(&self.root, meta, &mut problems);
        if !problems.is_empty() {
            return Outcome::Invalid(problems);
        }
        match Filter::new(expr) {
            Ok(filter) => Outcome::Filter(filter),
            Err(error) => Outcome::Invalid(vec![Problem {
                node: None,
                message: error.message(meta),
            }]),
        }
    }
}

/// Keeps what was typed in the shape the operator takes.
fn reshape(row: &mut Row) {
    match row.operator.arity() {
        Arity::None => {
            row.text.clear();
            row.empty = false;
            row.items.clear();
        }
        Arity::One => {
            if row.text.is_empty()
                && !row.empty
                && let Some(first) = row.items.first()
            {
                row.text = first.clone();
                row.empty = first.is_empty();
            }
            row.items.clear();
        }
        Arity::List => {
            if row.items.is_empty() && (!row.text.is_empty() || row.empty) {
                row.items.push(std::mem::take(&mut row.text));
            }
            row.text.clear();
            row.empty = false;
        }
    }
}

fn expr_of(group: &Group, meta: &TableMeta, problems: &mut Vec<Problem>) -> Expr {
    if group.nodes.is_empty() {
        problems.push(Problem {
            node: Some(group.id),
            message: "This group has no conditions. Add one or remove the group.".into(),
        });
    }
    let members = group.nodes.iter().filter_map(|node| match node {
        Node::Condition(row) => condition_of(row, meta, problems).map(Expr::Condition),
        Node::Group(inner) => Some(expr_of(inner, meta, problems)),
    });
    let members: Vec<Expr> = members.collect();
    match group.logic {
        Logic::All => Expr::all(members),
        Logic::Any => Expr::any(members),
    }
}

/// Conditions drawn in full while a draft is long. Each full row is two
/// pickers and a field, and a draft can hold 32: past this many, the rest read
/// as one line until chosen, so the popover stays inside the frame budget.
pub const FULL_ROWS: usize = 6;

/// The ids of the rows to draw in full. All of them up to [`FULL_ROWS`];
/// beyond that the first [`FULL_ROWS`], the one being edited (`active`), any
/// `flagged` with a problem, and any left unfinished (a person must be able to
/// finish it where it is).
pub fn full_rows(rows: &[Row], active: Option<u32>, flagged: &[u32]) -> HashSet<u32> {
    let unfinished = |row: &Row| {
        row.column.is_none()
            || (row.operator.arity() != Arity::None
                && row.text.is_empty()
                && !row.empty
                && row.items.is_empty())
    };
    rows.iter()
        .enumerate()
        .filter(|(at, row)| {
            rows.len() <= FULL_ROWS
                || *at < FULL_ROWS
                || Some(row.id) == active
                || flagged.contains(&row.id)
                || unfinished(row)
        })
        .map(|(_, row)| row.id)
        .collect()
}

fn condition_of(row: &Row, meta: &TableMeta, problems: &mut Vec<Problem>) -> Option<Condition> {
    let mut problem = |message: String| {
        problems.push(Problem {
            node: Some(row.id),
            message,
        });
        None
    };
    let Some(attnum) = row.column else {
        return problem("Choose a column.".into());
    };
    let Some(index) = meta.columns.iter().position(|c| c.attnum == attnum) else {
        return problem("This column no longer exists. Remove the condition.".into());
    };
    let column: &Column = &meta.columns[index];
    if !row.operator.supports(column) {
        return problem(format!(
            "Column \"{}\" ({}) cannot be filtered with \"{}\".",
            column.name,
            column.type_name,
            operator_label(row.operator)
        ));
    }
    let reference = ColumnRef::of(meta, index);
    let nul = || "A value contains a NUL character, which PostgreSQL text cannot hold.".to_owned();
    match row.operator.arity() {
        Arity::None => Some(Condition::unary(reference, row.operator)),
        Arity::One => {
            if row.text.contains('\0') {
                return problem(nul());
            }
            if row.text.is_empty() && !row.empty {
                return problem(if is_text(column) {
                    "Enter a value, or choose Empty text to match an empty string.".into()
                } else {
                    "Enter a value.".into()
                });
            }
            Some(Condition::value(reference, row.operator, &row.text))
        }
        Arity::List => {
            if row.items.is_empty() {
                return problem("Add at least one value.".into());
            }
            if row.items.len() > MAX_LIST_VALUES {
                return problem(format!("A list can have at most {MAX_LIST_VALUES} values."));
            }
            if row.items.iter().any(|item| item.contains('\0')) {
                return problem(nul());
            }
            Some(Condition::list(
                reference,
                row.operator,
                row.items.iter().map(String::as_str),
            ))
        }
    }
}

/// Whether the column holds text, where the empty string is a sensible value.
pub(in crate::postgres) fn is_text(column: &Column) -> bool {
    matches!(
        column.base_type(),
        Some("text" | "varchar" | "bpchar" | "name")
    )
}

/// An operator as the picker and the chips name it. Case-insensitive
/// variants say so, as the engine's own labels do not.
pub(in crate::postgres) fn operator_label(operator: Operator) -> &'static str {
    match operator {
        Operator::Contains { ignore_case: true } => "contains (any case)",
        Operator::StartsWith { ignore_case: true } => "starts with (any case)",
        Operator::EndsWith { ignore_case: true } => "ends with (any case)",
        other => other.label(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: i16 = 1;
    const NAME: i16 = 2;
    const DOC: i16 = 3;
    const TAGS: i16 = 4;

    fn meta() -> TableMeta {
        TableMeta::for_test(&[
            ("id", "int4", 23, "N", Some(1), true, true),
            ("name", "text", 25, "S", None, false, true),
            ("doc", "json", 114, "U", None, false, false),
            ("tags", "_text", 1009, "A", None, false, true),
        ])
    }

    fn filter(draft: &Draft, meta: &TableMeta) -> Filter {
        match draft.check(meta) {
            Outcome::Filter(filter) => filter,
            other => panic!("expected a filter, got {other:?}"),
        }
    }

    /// The values of the draft's one condition.
    fn values(draft: &Draft, meta: &TableMeta) -> Vec<String> {
        let filter = filter(draft, meta);
        let Expr::Condition(condition) = filter.expr() else {
            panic!("one condition");
        };
        condition
            .values()
            .iter()
            .map(|value| value.as_str().to_owned())
            .collect()
    }

    /// Whether the filter's root is an AND, and what its second member is.
    fn shape(draft: &Draft, meta: &TableMeta) -> (bool, bool) {
        let filter = filter(draft, meta);
        match filter.expr() {
            Expr::All(members) => (true, matches!(members[1], Expr::Any(_))),
            Expr::Any(members) => (false, matches!(members[1], Expr::All(_))),
            Expr::Condition(_) => panic!("a group"),
        }
    }

    fn problems(draft: &Draft, meta: &TableMeta) -> Vec<Problem> {
        match draft.check(meta) {
            Outcome::Invalid(problems) => problems,
            other => panic!("expected problems, got {other:?}"),
        }
    }

    fn type_in(draft: &mut Draft, path: &[usize], text: &str) {
        draft.row_mut(path).unwrap().text = text.into();
    }

    #[test]
    fn no_conditions_is_no_filter() {
        let meta = meta();
        assert!(matches!(Draft::default().check(&meta), Outcome::Unfiltered));
    }

    #[test]
    fn a_blank_value_is_unfinished_not_empty_text() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_condition(&[], &meta).unwrap();
        draft.set_column(&[0], NAME, &meta);
        let found = problems(&draft, &meta);
        assert_eq!(found.len(), 1);
        assert!(found[0].message.contains("Empty text"), "{found:?}");
        // Chosen on purpose, it is the empty string.
        draft.row_mut(&[0]).unwrap().empty = true;
        assert_eq!(values(&draft, &meta), [""]);
    }

    #[test]
    fn null_empty_and_the_word_null_are_three_things() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_condition(&[], &meta).unwrap();
        draft.set_column(&[0], NAME, &meta);
        draft.set_operator(&[0], Operator::IsNull);
        let null = filter(&draft, &meta);
        draft.set_operator(&[0], Operator::Equal);
        draft.row_mut(&[0]).unwrap().empty = true;
        let empty = filter(&draft, &meta);
        type_in(&mut draft, &[0], "NULL");
        draft.row_mut(&[0]).unwrap().empty = false;
        let word = filter(&draft, &meta);
        assert!(null != empty && empty != word && null != word);
        assert_eq!(values(&draft, &meta), ["NULL"]);
    }

    #[test]
    fn values_keep_their_spaces_quotes_commas_and_unicode() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_condition(&[], &meta).unwrap();
        draft.set_column(&[0], NAME, &meta);
        for text in [
            " padded ",
            "it's \"quoted\"",
            "a,b, c",
            "naïve 日本 🎉",
            "{a,\"b c\"}",
        ] {
            type_in(&mut draft, &[0], text);
            assert_eq!(values(&draft, &meta), [text]);
        }
    }

    #[test]
    fn a_list_item_is_never_split() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_condition(&[], &meta).unwrap();
        draft.set_column(&[0], NAME, &meta);
        draft.set_operator(&[0], Operator::In);
        assert!(problems(&draft, &meta)[0].message.contains("at least one"));
        for item in ["a,b", "\"x, y\"", "{1,2}", ""] {
            assert!(draft.push_item(&[0], item.into()));
        }
        assert_eq!(values(&draft, &meta), ["a,b", "\"x, y\"", "{1,2}", ""]);
    }

    #[test]
    fn an_array_column_compares_whole_arrays() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_condition(&[], &meta).unwrap();
        draft.set_column(&[0], TAGS, &meta);
        draft.set_operator(&[0], Operator::In);
        draft.push_item(&[0], "{a,b}".into());
        draft.push_item(&[0], "{\"c, d\"}".into());
        assert_eq!(values(&draft, &meta), ["{a,b}", "{\"c, d\"}"]);
    }

    #[test]
    fn the_list_limit_is_enforced() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_condition(&[], &meta).unwrap();
        draft.set_operator(&[0], Operator::In);
        for i in 0..MAX_LIST_VALUES {
            assert!(draft.push_item(&[0], i.to_string()));
        }
        assert!(!draft.push_item(&[0], "one too many".into()));
        assert!(matches!(draft.check(&meta), Outcome::Filter(_)));
    }

    #[test]
    fn conditions_stop_at_the_limit() {
        let meta = meta();
        let mut draft = Draft::default();
        for _ in 0..MAX_CONDITIONS {
            draft.add_condition(&[], &meta).unwrap();
            let last = draft.root().nodes.len() - 1;
            draft.set_operator(&[last], Operator::IsNull);
        }
        assert_eq!(draft.add_condition(&[], &meta), Err(Limit::Conditions));
        assert_eq!(draft.add_group(&[], &meta), Err(Limit::Conditions));
        assert!(matches!(draft.check(&meta), Outcome::Filter(_)));
    }

    /// Makes every condition a null test, so the draft is finished.
    fn finish(draft: &mut Draft) {
        fn walk(group: &mut Group) {
            for node in &mut group.nodes {
                match node {
                    Node::Condition(row) => row.operator = Operator::IsNull,
                    Node::Group(inner) => walk(inner),
                }
            }
        }
        walk(&mut draft.root);
    }

    #[test]
    fn a_long_draft_draws_few_rows_in_full() {
        let meta = meta();
        let mut draft = Draft::default();
        for _ in 0..20 {
            let id = draft.add_condition(&[], &meta).unwrap();
            let path = draft.path_of(id).unwrap();
            draft.row_mut(&path).unwrap().text = "x".into();
        }
        let rows: Vec<Row> = (1..=20)
            .map(|id| draft.row_mut(&draft.path_of(id).unwrap()).unwrap().clone())
            .collect();
        // Few rows: all in full.
        assert_eq!(full_rows(&rows[..FULL_ROWS], None, &[]).len(), FULL_ROWS);
        // Many: the first few, and only those.
        let full = full_rows(&rows, None, &[]);
        assert_eq!(full.len(), FULL_ROWS);
        assert!((1..=FULL_ROWS as u32).all(|id| full.contains(&id)));
        // The one being edited and one with a problem are drawn in full too.
        let full = full_rows(&rows, Some(15), &[19]);
        assert_eq!(full.len(), FULL_ROWS + 2);
        assert!(full.contains(&15) && full.contains(&19));
        // A row with nothing typed yet is unfinished, so stays in full.
        let mut rows = rows;
        rows[17].text.clear();
        assert!(full_rows(&rows, None, &[]).contains(&18));
    }

    #[test]
    fn a_node_is_found_by_its_id() {
        let meta = meta();
        let mut draft = Draft::default();
        let first = draft.add_condition(&[], &meta).unwrap();
        let group = draft.add_group(&[], &meta).unwrap();
        let inner = draft.add_condition(&[1], &meta).unwrap();
        assert_eq!(draft.path_of(first), Some(vec![0]));
        assert_eq!(draft.path_of(group), Some(vec![1]));
        assert_eq!(draft.path_of(inner), Some(vec![1, 1]));
        assert_eq!(draft.path_of(0), Some(vec![]));
        assert_eq!(draft.path_of(999), None);
    }

    #[test]
    fn nesting_stops_at_the_engines_depth() {
        let meta = meta();
        let mut draft = Draft::default();
        let mut path = Vec::new();
        // The root is depth 1, so three more groups reach the limit of 4.
        for _ in 0..MAX_DEPTH - 1 {
            draft.add_group(&path, &meta).unwrap();
            let added = draft.group_mut(&path).unwrap().nodes.len() - 1;
            path.push(added);
        }
        assert!(!draft.can_nest(&path));
        assert_eq!(draft.add_group(&path, &meta), Err(Limit::Depth));
        finish(&mut draft);
        assert!(matches!(draft.check(&meta), Outcome::Filter(_)));
    }

    #[test]
    fn logic_follows_the_groups_not_the_order() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_condition(&[], &meta).unwrap();
        draft.set_operator(&[0], Operator::IsNull);
        draft.add_group(&[], &meta).unwrap();
        draft.set_operator(&[1, 0], Operator::IsNotNull);
        draft.add_condition(&[1], &meta).unwrap();
        draft.set_operator(&[1, 1], Operator::IsNull);
        // a AND (b OR c)
        assert_eq!(shape(&draft, &meta), (true, true));
        draft.set_logic(&[], Logic::Any);
        draft.set_logic(&[1], Logic::All);
        // a OR (b AND c)
        assert_eq!(shape(&draft, &meta), (false, true));
    }

    #[test]
    fn removing_the_last_member_removes_its_group() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_group(&[], &meta).unwrap();
        draft.remove(&[0, 0]);
        assert!(draft.is_empty());
    }

    #[test]
    fn a_column_change_keeps_the_operator_the_new_column_takes() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_condition(&[], &meta).unwrap();
        draft.set_operator(&[0], Operator::GreaterOrEqual);
        draft.set_column(&[0], NAME, &meta);
        assert_eq!(
            draft.row_mut(&[0]).unwrap().operator,
            Operator::GreaterOrEqual
        );
        draft.set_column(&[0], DOC, &meta);
        // json takes only the null tests.
        assert_eq!(draft.row_mut(&[0]).unwrap().operator, Operator::IsNull);
        // And it stays what it was when the next column takes it too.
        draft.set_column(&[0], ID, &meta);
        assert_eq!(draft.row_mut(&[0]).unwrap().operator, Operator::IsNull);
        assert!(matches!(draft.check(&meta), Outcome::Filter(_)));
    }

    #[test]
    fn an_operator_change_carries_the_value_where_it_fits() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_condition(&[], &meta).unwrap();
        draft.set_column(&[0], NAME, &meta);
        type_in(&mut draft, &[0], "a,b");
        draft.set_operator(&[0], Operator::In);
        assert_eq!(draft.row_mut(&[0]).unwrap().items, ["a,b"]);
        draft.set_operator(&[0], Operator::NotEqual);
        assert_eq!(draft.row_mut(&[0]).unwrap().text, "a,b");
        draft.set_operator(&[0], Operator::IsNull);
        assert!(draft.row_mut(&[0]).unwrap().text.is_empty());
    }

    #[test]
    fn a_nul_character_is_refused_in_the_row_that_has_it() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_condition(&[], &meta).unwrap();
        draft.set_column(&[0], NAME, &meta);
        type_in(&mut draft, &[0], "a\0b");
        let found = problems(&draft, &meta);
        assert_eq!(found[0].node, Some(draft.row_mut(&[0]).unwrap().id));
        assert!(found[0].message.contains("NUL"));
    }

    #[test]
    fn an_unfinished_row_names_itself_and_nothing_is_built() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_condition(&[], &meta).unwrap();
        draft.add_condition(&[], &meta).unwrap();
        type_in(&mut draft, &[0], "1");
        let found = problems(&draft, &meta);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].node, Some(draft.row_mut(&[1]).unwrap().id));
    }

    #[test]
    fn the_applied_filter_comes_back_as_a_draft_and_checks_as_itself() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_condition(&[], &meta).unwrap();
        type_in(&mut draft, &[0], "7");
        draft.add_group(&[], &meta).unwrap();
        draft.set_column(&[1, 0], NAME, &meta);
        draft.set_operator(&[1, 0], Operator::In);
        draft.push_item(&[1, 0], "x,y".into());
        draft.push_item(&[1, 0], String::new());
        let applied = filter(&draft, &meta);
        let again = Draft::of(Some(&applied), &meta);
        assert!(matches!(again.check(&meta), Outcome::Filter(f) if f == applied));
        assert!(matches!(Draft::default().check(&meta), Outcome::Unfiltered));
    }

    #[test]
    fn a_draft_never_shows_its_values_in_debug_output() {
        let meta = meta();
        let mut draft = Draft::default();
        draft.add_condition(&[], &meta).unwrap();
        type_in(&mut draft, &[0], "hunter2-secret");
        assert!(!format!("{draft:?}").contains("hunter2"));
    }
}
