//! The filter popover (P2.1c.2): conditions and nested AND/OR groups, to
//! change together and apply once.
//!
//! The editor keeps a [`Draft`]. Editing it sends nothing: the pane's applied
//! view, the grid and the connection are not touched until Apply. Cancel and
//! Escape drop the draft. Opening it again starts from the applied filter.
//! What was typed stays in the draft while a column, an operator or the
//! structure changes; the widgets are rebuilt from it.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::assets::IconName;
#[cfg(feature = "trace")]
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IndexPath, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{size, space, text};
use crate::ui::icon;

use super::super::filter::{Arity, Filter, Operator};
use super::super::metadata::{Column, TableMeta};
use super::filter_chips::quoted;
use super::filter_draft::{
    Draft, Group, Logic, Node, Outcome, Problem, Row, full_rows, is_text, operator_label,
};

/// A column in the selector.
#[derive(Clone)]
struct ColumnItem {
    attnum: i16,
    title: SharedString,
    /// Whether any operator takes this column.
    filterable: bool,
}

impl gpui_kit::component::select::SelectItem for ColumnItem {
    type Value = i16;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &i16 {
        &self.attnum
    }

    fn disabled(&self) -> bool {
        !self.filterable
    }
}

/// An operator in the selector.
#[derive(Clone)]
struct OperatorItem(Operator);

impl gpui_kit::component::select::SelectItem for OperatorItem {
    type Value = Operator;

    fn title(&self) -> SharedString {
        operator_label(self.0).into()
    }

    fn value(&self) -> &Operator {
        &self.0
    }
}

type Columns = SearchableVec<ColumnItem>;
type Operators = SearchableVec<OperatorItem>;

/// The drafts the native gallery builds.
#[cfg(feature = "trace")]
#[derive(Clone, Copy)]
pub enum FixtureDraft {
    Nested,
    Zero,
    Rejected,
    Unfinished,
    Maximum,
    /// `total >= n`: a view of its own for each n.
    Threshold(u32),
}

pub(in crate::postgres) enum FilterEditorEvent {
    /// Apply this filter (none: no filter) to the view.
    Apply(Option<Filter>, Arc<TableMeta>),
    /// Leave without applying.
    Close,
}

impl EventEmitter<FilterEditorEvent> for FilterEditor {}

/// The widgets of one condition.
struct RowWidgets {
    column: Entity<SelectState<Columns>>,
    operator: Entity<SelectState<Operators>>,
    /// The value, or for a list the next item.
    input: Entity<InputState>,
}

pub(in crate::postgres) struct FilterEditor {
    meta: Arc<TableMeta>,
    draft: Draft,
    widgets: HashMap<u32, RowWidgets>,
    /// A list's next item as typed and not yet added, by row id.
    pending: HashMap<u32, String>,
    subscriptions: Vec<Subscription>,
    problems: Vec<Problem>,
    note: Option<String>,
    /// The condition last added or edited: drawn in full in a long draft.
    active: Option<u32>,
    focus: FocusHandle,
}

impl FilterEditor {
    pub(in crate::postgres) fn new(
        meta: Arc<TableMeta>,
        applied: Option<&Filter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut draft = Draft::of(applied, &meta);
        if draft.is_empty() {
            let _ = draft.add_condition(&[], &meta);
        }
        let mut editor = Self {
            meta,
            draft,
            widgets: HashMap::new(),
            pending: HashMap::new(),
            subscriptions: Vec::new(),
            problems: Vec::new(),
            note: None,
            active: None,
            focus: cx.focus_handle(),
        };
        editor.rebuild(window, cx);
        editor
    }

    pub(in crate::postgres) fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub(in crate::postgres) fn meta(&self) -> &Arc<TableMeta> {
        &self.meta
    }

    /// Builds one of the gallery's drafts over `app.orders` (trace builds).
    #[cfg(feature = "trace")]
    pub(in crate::postgres) fn fixture_fill(
        &mut self,
        kind: FixtureDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use super::filter_draft::Logic;
        let meta = self.meta.clone();
        let attnum = |name: &str| {
            meta.columns
                .iter()
                .find(|column| column.name == name)
                .map(|column| column.attnum)
                .expect("orders column")
        };
        self.draft.clear();
        self.pending.clear();
        // Sets the column, operator and text of the row at `path`.
        let set = |draft: &mut Draft, path: &[usize], name: &str, op: Operator, text: &str| {
            draft.set_column(path, attnum(name), &meta);
            draft.set_operator(path, op);
            if let Some(row) = draft.row_mut(path) {
                row.text = text.to_owned();
            }
        };
        // A new condition at the end of `group`.
        let put = |draft: &mut Draft, group: &[usize], name: &str, op: Operator, text: &str| {
            draft.add_condition(group, &meta).expect("room");
            let mut path = group.to_vec();
            path.push(draft.group_mut(group).expect("group").nodes.len() - 1);
            set(draft, &path, name, op, text);
        };
        // A new group in `parent`; its starter condition is the group's first.
        let nest = |draft: &mut Draft, parent: &[usize], logic: Logic| -> Vec<usize> {
            draft.add_group(parent, &meta).expect("room");
            let mut path = parent.to_vec();
            path.push(draft.group_mut(parent).expect("group").nodes.len() - 1);
            draft.set_logic(&path, logic);
            path
        };
        let first = |group: &[usize]| [group, &[0]].concat();
        match kind {
            FixtureDraft::Nested => {
                put(&mut self.draft, &[], "status", Operator::Equal, "paid");
                let inner = nest(&mut self.draft, &[], Logic::Any);
                set(
                    &mut self.draft,
                    &first(&inner),
                    "customer",
                    Operator::Contains { ignore_case: true },
                    "wind",
                );
                put(
                    &mut self.draft,
                    &inner,
                    "total",
                    Operator::GreaterOrEqual,
                    "100",
                );
                let deep = nest(&mut self.draft, &inner, Logic::All);
                set(
                    &mut self.draft,
                    &first(&deep),
                    "fulfilled",
                    Operator::IsNull,
                    "",
                );
                put(
                    &mut self.draft,
                    &deep,
                    "created_at",
                    Operator::Less,
                    "2026-01-02",
                );
            }
            FixtureDraft::Threshold(n) => {
                put(
                    &mut self.draft,
                    &[],
                    "total",
                    Operator::GreaterOrEqual,
                    &n.to_string(),
                );
            }
            FixtureDraft::Zero => {
                put(
                    &mut self.draft,
                    &[],
                    "customer",
                    Operator::Equal,
                    "Nobody Inc.",
                );
            }
            FixtureDraft::Rejected => {
                put(
                    &mut self.draft,
                    &[],
                    "total",
                    Operator::Equal,
                    "not a number",
                );
            }
            FixtureDraft::Unfinished => {
                put(&mut self.draft, &[], "status", Operator::Equal, "paid");
                let _ = self.draft.add_condition(&[], &meta);
            }
            FixtureDraft::Maximum => {
                // 32 conditions over four levels, 8 at each: two, then the
                // next level (so the nesting is the first thing seen), then
                // the other six.
                let mut group: Vec<usize> = Vec::new();
                let mut levels: Vec<Vec<usize>> = Vec::new();
                for level in 0..4_usize {
                    let name = |item: usize| if item.is_multiple_of(2) { "total" } else { "id" };
                    let text = |item: usize| (level * 8 + item).to_string();
                    if level == 0 {
                        for item in 0..2 {
                            put(
                                &mut self.draft,
                                &group,
                                name(item),
                                Operator::GreaterOrEqual,
                                &text(item),
                            );
                        }
                    } else {
                        set(
                            &mut self.draft,
                            &first(&group),
                            name(0),
                            Operator::GreaterOrEqual,
                            &text(0),
                        );
                        put(
                            &mut self.draft,
                            &group,
                            name(1),
                            Operator::GreaterOrEqual,
                            &text(1),
                        );
                    }
                    levels.push(group.clone());
                    if level < 3 {
                        let logic = if level % 2 == 0 {
                            Logic::Any
                        } else {
                            Logic::All
                        };
                        group = nest(&mut self.draft, &group, logic);
                    }
                }
                // The rest of each level, after its nested group.
                for (level, group) in levels.iter().enumerate() {
                    for item in 2..8_usize {
                        let name = if item % 2 == 0 { "total" } else { "id" };
                        put(
                            &mut self.draft,
                            group,
                            name,
                            Operator::GreaterOrEqual,
                            &(level * 8 + item).to_string(),
                        );
                    }
                }
            }
        }
        self.changed(window, cx);
    }

    pub(in crate::postgres) fn say(&mut self, note: &str, cx: &mut Context<Self>) {
        self.note = Some(note.to_owned());
        cx.notify();
    }

    fn column_items(&self) -> Vec<ColumnItem> {
        self.meta
            .columns
            .iter()
            .map(|column| ColumnItem {
                attnum: column.attnum,
                title: format!("{}  {}", column.name, column.type_name).into(),
                filterable: Operator::ALL.iter().any(|op| op.supports(column)),
            })
            .collect()
    }

    fn column_of(&self, row: &Row) -> Option<&Column> {
        let attnum = row.column?;
        self.meta.columns.iter().find(|c| c.attnum == attnum)
    }

    /// Every row of the draft, in order.
    fn rows(&self) -> Vec<Row> {
        fn walk(group: &Group, out: &mut Vec<Row>) {
            for node in &group.nodes {
                match node {
                    Node::Condition(row) => out.push(row.clone()),
                    Node::Group(inner) => walk(inner, out),
                }
            }
        }
        let mut out = Vec::new();
        walk(self.draft.root(), &mut out);
        out
    }

    /// Widgets for every row, after any structural change. What was typed
    /// comes back from the draft and from `pending`.
    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.subscriptions.clear();
        self.widgets.clear();
        let live: Vec<u32> = self.rows().iter().map(|row| row.id).collect();
        self.pending.retain(|id, _| live.contains(id));
        let rows = self.rows();
        let flagged: Vec<u32> = self.problems.iter().filter_map(|p| p.node).collect();
        let full = full_rows(&rows, self.active, &flagged);
        for row in rows {
            if !full.contains(&row.id) {
                continue;
            }
            let id = row.id;
            let items = self.column_items();
            let selected = row
                .column
                .and_then(|attnum| items.iter().position(|item| item.attnum == attnum));
            let column = cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(items),
                    selected.map(IndexPath::new),
                    window,
                    cx,
                )
                .searchable(true)
            });
            self.subscriptions.push(cx.subscribe_in(
                &column,
                window,
                move |this, _, event: &SelectEvent<Columns>, window, cx| {
                    let SelectEvent::Confirm(Some(attnum)) = event else {
                        return;
                    };
                    if let Some(path) = this.draft.path_of(id) {
                        this.active = Some(id);
                        this.draft.set_column(&path, *attnum, &this.meta);
                        this.changed(window, cx);
                    }
                },
            ));
            let operators: Vec<OperatorItem> = match self.column_of(&row) {
                Some(column) => Operator::ALL
                    .into_iter()
                    .filter(|op| op.supports(column))
                    .map(OperatorItem)
                    .collect(),
                None => vec![OperatorItem(row.operator)],
            };
            let at = operators.iter().position(|item| item.0 == row.operator);
            let operator = cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(operators),
                    at.map(IndexPath::new),
                    window,
                    cx,
                )
            });
            self.subscriptions.push(cx.subscribe_in(
                &operator,
                window,
                move |this, _, event: &SelectEvent<Operators>, window, cx| {
                    let SelectEvent::Confirm(Some(operator)) = event else {
                        return;
                    };
                    if let Some(path) = this.draft.path_of(id) {
                        this.active = Some(id);
                        this.draft.set_operator(&path, *operator);
                        this.changed(window, cx);
                    }
                },
            ));
            let shown = if row.operator.arity() == Arity::List {
                self.pending.get(&id).cloned().unwrap_or_default()
            } else {
                row.text.clone()
            };
            let list = row.operator.arity() == Arity::List;
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder(if list {
                    "Type a value, press Enter to add"
                } else {
                    "Value"
                })
            });
            if !shown.is_empty() {
                input.update(cx, |input, cx| input.set_value(shown, window, cx));
            }
            self.subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let value = input.read(cx).value().to_string();
                        this.typed(id, value, cx);
                    }
                    InputEvent::PressEnter { .. } => this.enter(id, window, cx),
                    _ => {}
                },
            ));
            self.widgets.insert(
                id,
                RowWidgets {
                    column,
                    operator,
                    input,
                },
            );
        }
    }

    /// After a choice that reshapes the row: widgets again, and any problems
    /// shown are stale.
    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.problems.clear();
        self.note = None;
        self.rebuild(window, cx);
        cx.notify();
    }

    /// Text typed into a row's input. A single value is the draft's; a list's
    /// next item waits to be added.
    fn typed(&mut self, id: u32, value: String, cx: &mut Context<Self>) {
        let Some(path) = self.draft.path_of(id) else {
            return;
        };
        let Some(row) = self.draft.row_mut(&path) else {
            return;
        };
        if row.operator.arity() == Arity::List {
            self.pending.insert(id, value);
        } else if row.text != value || row.empty {
            row.text = value;
            row.empty = false;
        } else {
            return;
        }
        self.active = Some(id);
        self.problems.retain(|problem| problem.node != Some(id));
        cx.notify();
    }

    /// Enter in a row's input: add the item to a list, or apply.
    fn enter(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        let list = self
            .draft
            .path_of(id)
            .and_then(|path| self.draft.row_mut(&path).map(|row| row.operator.arity()))
            == Some(Arity::List);
        if list && self.pending.get(&id).is_some_and(|text| !text.is_empty()) {
            self.add_item(id, window, cx);
        } else {
            self.apply(cx);
        }
    }

    /// Adds the typed text to the row's list as one whole value.
    fn add_item(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.pending.remove(&id).unwrap_or_default();
        self.push(id, value, window, cx);
    }

    fn push(&mut self, id: u32, value: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.draft.path_of(id) else {
            return;
        };
        if self.draft.push_item(&path, value) {
            self.problems.retain(|problem| problem.node != Some(id));
            self.note = None;
        } else {
            self.note = Some(format!(
                "A list can have at most {} values.",
                super::super::filter::MAX_LIST_VALUES
            ));
        }
        if let Some(widgets) = self.widgets.get(&id) {
            widgets
                .input
                .update(cx, |input, cx| input.set_value("", window, cx));
            let handle = widgets.input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    fn remove_item(&mut self, id: u32, item: usize, cx: &mut Context<Self>) {
        if let Some(path) = self.draft.path_of(id)
            && let Some(row) = self.draft.row_mut(&path)
            && item < row.items.len()
        {
            row.items.remove(item);
            cx.notify();
        }
    }

    /// Chooses the empty string as the single value, or goes back to typing.
    fn toggle_empty(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.draft.path_of(id) else {
            return;
        };
        if let Some(row) = self.draft.row_mut(&path) {
            row.empty = !row.empty;
            row.text.clear();
        }
        self.problems.retain(|problem| problem.node != Some(id));
        self.rebuild(window, cx);
        cx.notify();
    }

    pub(in crate::postgres) fn add_condition(
        &mut self,
        path: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.draft.add_condition(path, &self.meta) {
            Ok(id) => {
                self.active = Some(id);
                self.changed(window, cx)
            }
            Err(limit) => self.say(&limit.message(), cx),
        }
    }

    pub(in crate::postgres) fn add_group(
        &mut self,
        path: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.draft.add_group(path, &self.meta) {
            Ok(_) => self.changed(window, cx),
            Err(limit) => self.say(&limit.message(), cx),
        }
    }

    pub(in crate::postgres) fn remove(
        &mut self,
        id: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.draft.path_of(id) {
            self.draft.remove(&path);
            self.changed(window, cx);
        }
    }

    pub(in crate::postgres) fn toggle_logic(
        &mut self,
        id: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.draft.path_of(id) {
            let logic = match self.draft.group_mut(&path).map(|group| group.logic) {
                Some(Logic::All) => Logic::Any,
                _ => Logic::All,
            };
            self.draft.set_logic(&path, logic);
            self.problems.clear();
            let _ = window;
            cx.notify();
        }
    }

    pub(in crate::postgres) fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.clear();
        self.pending.clear();
        self.changed(window, cx);
    }

    /// Applies the draft: refused, with the reasons shown beside the rows,
    /// while any row is unfinished. Nothing is read until the pane applies.
    pub(in crate::postgres) fn apply(&mut self, cx: &mut Context<Self>) {
        let mut problems = Vec::new();
        for (id, text) in &self.pending {
            if !text.is_empty() {
                problems.push(Problem {
                    node: Some(*id),
                    message: "Press Add to put this value in the list, or clear it.".into(),
                });
            }
        }
        if problems.is_empty() {
            match self.draft.check(&self.meta) {
                Outcome::Unfiltered => {
                    cx.emit(FilterEditorEvent::Apply(None, self.meta.clone()));
                    return;
                }
                Outcome::Filter(filter) => {
                    cx.emit(FilterEditorEvent::Apply(Some(filter), self.meta.clone()));
                    return;
                }
                Outcome::Invalid(found) => problems = found,
            }
        }
        self.problems = problems;
        self.note = None;
        cx.notify();
    }

    pub(in crate::postgres) fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(FilterEditorEvent::Close);
    }

    fn problem_of(&self, id: u32) -> Option<SharedString> {
        self.problems
            .iter()
            .find(|problem| problem.node == Some(id))
            .map(|problem| problem.message.clone().into())
    }

    /// A condition of a long draft that is not being edited: one line, drawn
    /// cheaply. Choosing it builds its pickers and field and moves focus there.
    fn summary(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let id = row.id;
        let index = id as usize;
        let name = self
            .column_of(row)
            .map_or("column", |column| column.name.as_str());
        let value = match row.operator.arity() {
            Arity::None => String::new(),
            Arity::One => format!(" {}", quoted(&row.text)),
            Arity::List => {
                let shown: Vec<_> = row.items.iter().take(3).map(|v| quoted(v)).collect();
                let more = row.items.len().saturating_sub(3);
                format!(
                    " {}{}",
                    shown.join(", "),
                    if more > 0 {
                        format!(", +{more}")
                    } else {
                        String::new()
                    }
                )
            }
        };
        let text = format!("{name} {}{value}", operator_label(row.operator));
        v_flex()
            .id(("filter-row", index))
            .gap(px(2.))
            .child(
                h_flex().gap(px(space::S)).items_center().child(
                    div().flex_1().min_w_0().child(
                        Button::new(("filter-expand", index))
                            .ghost()
                            .w_full()
                            .justify_start()
                            .label(text.clone())
                            .accessibility_label(format!("Edit the condition {text}"))
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.expand(id, window, cx)),
                            ),
                    ),
                ),
            )
            .when_some(self.problem_of(id), |line, message| {
                line.child(
                    div()
                        .text_size(px(text::META))
                        .text_color(cx.theme().danger)
                        .child(message),
                )
            })
            .into_any_element()
    }

    /// Draws row `id` in full and puts focus in its column picker.
    fn expand(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.active = Some(id);
        self.rebuild(window, cx);
        if let Some(widgets) = self.widgets.get(&id) {
            window.focus(&widgets.column.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn row(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let id = row.id;
        let index = id as usize;
        let Some(widgets) = self.widgets.get(&id) else {
            return self.summary(row, cx);
        };
        let column = self.column_of(row);
        let name = column
            .map_or("column", |column| column.name.as_str())
            .to_owned();
        let text_column = column.is_some_and(is_text);
        let arity = row.operator.arity();
        let value: AnyElement = match arity {
            Arity::None => div()
                .text_size(px(text::META))
                .text_color(theme.muted_foreground)
                .child("No value needed")
                .into_any_element(),
            Arity::One if row.empty => h_flex()
                .gap(px(space::S))
                .items_center()
                .child(div().text_size(px(text::BODY)).child("\"\" (empty text)"))
                .child(
                    Button::new(("filter-type", index))
                        .ghost()
                        .label("Type a value")
                        .accessibility_label(format!("{name}: type a value instead"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_empty(id, window, cx)
                        })),
                )
                .into_any_element(),
            Arity::One => h_flex()
                .gap(px(space::S))
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(80.))
                        .child(Input::new(&widgets.input)),
                )
                .when(text_column, |line| {
                    line.child(
                        Button::new(("filter-empty", index))
                            .outline()
                            .label("Empty text")
                            .accessibility_label(format!("{name}: match the empty string"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.toggle_empty(id, window, cx)
                            })),
                    )
                })
                .into_any_element(),
            Arity::List => {
                let pills: Vec<_> = row
                    .items
                    .iter()
                    .enumerate()
                    .map(|(item, value)| {
                        h_flex()
                            .gap(px(2.))
                            .items_center()
                            .px(px(space::S))
                            .rounded(px(size::RADIUS))
                            .border_1()
                            .border_color(theme.border)
                            .text_size(px(text::META))
                            .child(quoted(value))
                            .child(
                                Button::new(("filter-item", index * 1000 + item))
                                    .ghost()
                                    .icon(IconName::Close)
                                    .accessibility_label(format!(
                                        "Remove value {} from {name}",
                                        item + 1
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_item(id, item, cx)
                                    })),
                            )
                    })
                    .collect();
                v_flex()
                    .gap(px(space::XS))
                    .child(h_flex().flex_wrap().gap(px(space::XS)).children(pills))
                    .child(
                        h_flex()
                            .gap(px(space::S))
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(120.))
                                    .child(Input::new(&widgets.input)),
                            )
                            .child(
                                Button::new(("filter-add-item", index))
                                    .outline()
                                    .label("Add")
                                    .accessibility_label(format!("Add the typed value to {name}"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.add_item(id, window, cx)
                                    })),
                            )
                            .when(text_column, |line| {
                                line.child(
                                    Button::new(("filter-add-empty", index))
                                        .outline()
                                        .label("Add empty text")
                                        .accessibility_label(format!(
                                            "Add the empty string to {name}"
                                        ))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.push(id, String::new(), window, cx)
                                        })),
                                )
                            }),
                    )
                    .into_any_element()
            }
        };
        let problem = self.problem_of(id);
        v_flex()
            .id(("filter-row", index))
            .gap(px(2.))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(space::S))
                    .items_start()
                    .child(
                        {
                            let slot = div().w(px(190.));
                            #[cfg(feature = "trace")]
                            let slot = slot.when_some(
                                crate::app::sort_probe("filter-picker", index),
                                |slot, probe| slot.on_prepaint(probe),
                            );
                            slot
                        }
                        .child(
                            Select::new(&widgets.column)
                                .id(("filter-column", index))
                                .accessibility_label(format!("Filter column: {name}"))
                                .search_placeholder("Find a column")
                                .w_full()
                                .menu_width(px(300.)),
                        ),
                    )
                    .child(
                        div().w(px(170.)).child(
                            Select::new(&widgets.operator)
                                .id(("filter-operator", index))
                                .accessibility_label(format!(
                                    "Filter operator: {}",
                                    operator_label(row.operator)
                                ))
                                .w_full()
                                .menu_width(px(220.)),
                        ),
                    )
                    .child(div().flex_1().min_w(px(190.)).child(value))
                    .child(
                        Button::new(("filter-remove", index))
                            .ghost()
                            .icon(IconName::Close)
                            .accessibility_label(format!("Remove the condition on {name}"))
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.remove(id, window, cx)),
                            ),
                    ),
            )
            .when_some(problem, |line, message| {
                line.child(
                    div()
                        .text_size(px(text::META))
                        .text_color(theme.danger)
                        .child(message),
                )
            })
            .into_any_element()
    }

    /// A group: a header saying how its members combine, the members with
    /// that word between them, and what can be added. Nested groups are
    /// indented with a rule, so what binds to what is never a guess.
    fn group(&self, group: &Group, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let id = group.id;
        let index = id as usize;
        let word = match group.logic {
            Logic::All => "AND",
            Logic::Any => "OR",
        };
        let mut members = Vec::new();
        let path = self.draft.path_of(id).unwrap_or_default();
        for (at, node) in group.nodes.iter().enumerate() {
            if at > 0 {
                members.push(
                    div()
                        .text_size(px(text::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(word)
                        .into_any_element(),
                );
            }
            members.push(match node {
                Node::Condition(row) => self.row(row, cx),
                Node::Group(inner) => self.group(inner, depth + 1, cx),
            });
        }
        let nested = depth > 0;
        let can_nest = self.draft.can_nest(&path);
        let problem = self.problem_of(id);
        v_flex()
            .id(("filter-group", index))
            .gap(px(space::S))
            .when(nested, |group| {
                group
                    .p(px(space::S))
                    .rounded(px(size::RADIUS))
                    .border_l_2()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.muted.opacity(0.35))
            })
            .child(
                h_flex()
                    .gap(px(space::S))
                    .items_center()
                    .child(
                        div()
                            .text_size(px(text::META))
                            .text_color(theme.muted_foreground)
                            .child("Match"),
                    )
                    .child(
                        Button::new(("filter-logic", index))
                            .outline()
                            .label(match group.logic {
                                Logic::All => "all (AND)",
                                Logic::Any => "any (OR)",
                            })
                            .accessibility_label(format!(
                                "Match {} of these conditions. Press to switch",
                                match group.logic {
                                    Logic::All => "all",
                                    Logic::Any => "any",
                                }
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.toggle_logic(id, window, cx)
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(text::META))
                            .text_color(theme.muted_foreground)
                            .child("of these"),
                    )
                    .child(div().flex_1())
                    .when(nested, |header| {
                        header.child(
                            Button::new(("filter-remove-group", index))
                                .ghost()
                                .icon(IconName::Close)
                                .accessibility_label("Remove this group")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.remove(id, window, cx)
                                })),
                        )
                    }),
            )
            .children(members)
            .when_some(problem, |group, message| {
                group.child(
                    div()
                        .text_size(px(text::META))
                        .text_color(theme.danger)
                        .child(message),
                )
            })
            .child(
                h_flex()
                    .gap(px(space::S))
                    .child({
                        let path = path.clone();
                        Button::new(("filter-add", index))
                            .ghost()
                            .icon(icon(IconName::Plus))
                            .label("Condition")
                            .accessibility_label("Add a condition to this group")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.add_condition(&path, window, cx)
                            }))
                    })
                    .child({
                        let path = path.clone();
                        Button::new(("filter-add-group", index))
                            .ghost()
                            .icon(icon(IconName::Plus))
                            .label("Group")
                            .disabled(!can_nest)
                            .accessibility_label("Add a nested group")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.add_group(&path, window, cx)
                            }))
                    }),
            )
            .into_any_element()
    }
}

impl Focusable for FilterEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FilterEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let conditions = self.draft.conditions();
        let tree = self.group(&self.draft.root().clone(), 0, cx);
        #[cfg(feature = "trace")]
        crate::metrics::drawn(|| format!("filter-editor|{conditions}"));
        let general: Vec<_> = self
            .problems
            .iter()
            .filter(|problem| problem.node.is_none())
            .map(|problem| problem.message.clone())
            .collect();
        v_flex()
            .relative()
            .id("filter-editor")
            .track_focus(&self.focus)
            .key_context("FilterEditor")
            .gap(px(space::S))
            .w(px(660.))
            .max_w_full()
            .max_h_full()
            .occlude()
            .p(px(space::M))
            .rounded(px(size::RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_md()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        this.cancel(cx);
                    }
                    // Enter applies from the popover itself. On a button it
                    // is the button's click, in a menu it picks, and in a
                    // value it is that value's own.
                    "enter" if !event.is_held && this.focus.is_focused(window) => {
                        cx.stop_propagation();
                        this.apply(cx);
                    }
                    _ => {}
                }
            }))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(text::BODY))
                            .child("Filter"),
                    )
                    .child(
                        div()
                            .ml(px(space::S))
                            .text_size(px(text::META))
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{conditions} of {} conditions",
                                super::super::filter::MAX_CONDITIONS
                            )),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("filter-clear")
                            .ghost()
                            .label("Clear all")
                            .disabled(self.draft.is_empty())
                            .accessibility_label("Remove every condition")
                            .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))),
                    ),
            )
            .child(
                v_flex()
                    .id("filter-rows")
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(px(space::S))
                    .child(tree)
                    .children(general.into_iter().map(|message| {
                        div()
                            .text_size(px(text::META))
                            .text_color(theme.danger)
                            .child(message)
                    }))
                    .when_some(self.note.clone(), |body, note| {
                        body.child(
                            div()
                                .text_size(px(text::META))
                                .text_color(theme.danger)
                                .child(note),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(px(space::S))
                    .justify_end()
                    .child(
                        Button::new("filter-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    )
                    .child(
                        Button::new("filter-apply")
                            .primary()
                            .label("Apply filter")
                            .on_click(cx.listener(|this, _, _, cx| this.apply(cx))),
                    ),
            )
    }
}
