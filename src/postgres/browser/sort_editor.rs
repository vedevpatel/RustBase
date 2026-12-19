//! The sort popover (P2.1c.2): the keys of the view, in priority order, to
//! change together and apply once.
//!
//! The editor keeps a draft. Editing it sends nothing: the pane's applied
//! view, the grid and the connection are not touched until Apply. Cancel and
//! Escape drop the draft. Opening it again starts from the applied sort.

use std::sync::Arc;

use gpui_kit::assets::IconName;
#[cfg(feature = "trace")]
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IndexPath, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{size, space, text};
use crate::ui::icon;

use super::super::keyset::{MAX_SORT_KEYS, SortKey};
use super::super::metadata::TableMeta;
use super::sorting;

/// A column in the selector.
#[derive(Clone)]
struct ColumnItem {
    attnum: i16,
    title: SharedString,
    taken: bool,
    orderable: bool,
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
        self.taken || !self.orderable
    }
}

type Columns = SearchableVec<ColumnItem>;

pub(in crate::postgres) enum SortEditorEvent {
    /// Apply this ordering to the view.
    Apply(Vec<SortKey>, Arc<TableMeta>),
    /// Leave without applying.
    Close,
}

impl EventEmitter<SortEditorEvent> for SortEditor {}

pub(in crate::postgres) struct SortEditor {
    meta: Arc<TableMeta>,
    draft: Vec<SortKey>,
    selects: Vec<Entity<SelectState<Columns>>>,
    subscriptions: Vec<Subscription>,
    note: Option<String>,
    focus: FocusHandle,
}

impl SortEditor {
    pub(in crate::postgres) fn new(
        meta: Arc<TableMeta>,
        applied: Vec<SortKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut editor = Self {
            meta,
            draft: applied,
            selects: Vec::new(),
            subscriptions: Vec::new(),
            note: None,
            focus: cx.focus_handle(),
        };
        editor.rebuild(window, cx);
        editor
    }

    pub(in crate::postgres) fn meta(&self) -> &TableMeta {
        &self.meta
    }

    pub(in crate::postgres) fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The draft, for the fixture's checks.
    #[cfg(feature = "trace")]
    pub(in crate::postgres) fn draft(&self) -> &[SortKey] {
        &self.draft
    }

    /// Tells the person why Apply did nothing.
    pub(in crate::postgres) fn say(&mut self, note: &str, cx: &mut Context<Self>) {
        self.note = Some(note.to_owned());
        cx.notify();
    }

    fn items(&self, own: i16) -> Vec<ColumnItem> {
        self.meta
            .columns
            .iter()
            .map(|column| ColumnItem {
                attnum: column.attnum,
                title: format!("{}  {}", column.name, column.type_name).into(),
                taken: column.attnum != own
                    && self.draft.iter().any(|key| key.attnum == column.attnum),
                orderable: column.orderable,
            })
            .collect()
    }

    /// One selector per draft key, after any structural change.
    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.subscriptions.clear();
        self.selects.clear();
        for (row, key) in self.draft.clone().into_iter().enumerate() {
            let items = self.items(key.attnum);
            let selected = items.iter().position(|item| item.attnum == key.attnum);
            let select = cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(items),
                    selected.map(IndexPath::new),
                    window,
                    cx,
                )
                .searchable(true)
            });
            self.subscriptions.push(cx.subscribe_in(
                &select,
                window,
                move |this, _, event: &SelectEvent<Columns>, window, cx| {
                    let SelectEvent::Confirm(Some(attnum)) = event else {
                        return;
                    };
                    if let Some(key) = this.draft.get_mut(row)
                        && key.attnum != *attnum
                    {
                        key.attnum = *attnum;
                        this.rebuild(window, cx);
                        cx.notify();
                    }
                },
            ));
            self.selects.push(select);
        }
    }

    pub(in crate::postgres) fn toggle_direction(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(key) = self.draft.get_mut(row) {
            *key = sorting::turned(*key, !key.descending);
            self.rebuild(window, cx);
            cx.notify();
        }
    }

    pub(in crate::postgres) fn toggle_nulls(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(key) = self.draft.get_mut(row) {
            key.nulls_first = !key.nulls_first;
            cx.notify();
        }
    }

    pub(in crate::postgres) fn move_up(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if row > 0 && row < self.draft.len() {
            self.draft.swap(row - 1, row);
            self.rebuild(window, cx);
            cx.notify();
        }
    }

    pub(in crate::postgres) fn remove(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if row < self.draft.len() {
            self.draft.remove(row);
            self.note = None;
            self.rebuild(window, cx);
            cx.notify();
        }
    }

    pub(in crate::postgres) fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.clear();
        self.note = None;
        self.rebuild(window, cx);
        cx.notify();
    }

    pub(in crate::postgres) fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.len() >= MAX_SORT_KEYS {
            self.note = Some(sorting::SortNote::TooMany.message());
        } else if let Some(column) = sorting::next_free(&self.draft, &self.meta) {
            let attnum = self.meta.columns[column].attnum;
            self.draft.push(SortKey::ascending(attnum));
            self.note = None;
            self.rebuild(window, cx);
        } else {
            self.note = Some("Every sortable column is already in the sort.".into());
        }
        cx.notify();
    }

    pub(in crate::postgres) fn apply(&mut self, cx: &mut Context<Self>) {
        cx.emit(SortEditorEvent::Apply(
            self.draft.clone(),
            self.meta.clone(),
        ));
    }

    pub(in crate::postgres) fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(SortEditorEvent::Close);
    }

    fn row(&self, row: usize, key: SortKey, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let column = self
            .meta
            .columns
            .iter()
            .find(|column| column.attnum == key.attnum);
        let name = column.map_or("column", |column| column.name.as_str());
        let label = column.map_or_else(
            || name.to_owned(),
            |column| format!("{name} ({})", column.type_name),
        );
        let direction = if key.descending {
            "Descending"
        } else {
            "Ascending"
        };
        let nulls = if key.nulls_first {
            "Nulls first"
        } else {
            "Nulls last"
        };
        let select = self.selects.get(row).cloned();
        let line = h_flex();
        #[cfg(feature = "trace")]
        let line = line.when_some(crate::app::sort_probe("row", row), |line, probe| {
            line.on_prepaint(probe)
        });
        line.flex_shrink_0()
            .gap(px(space::S))
            .items_center()
            .child(
                div()
                    .w(px(16.))
                    .text_size(px(text::META))
                    .text_color(theme.muted_foreground)
                    .child((row + 1).to_string()),
            )
            .when_some(select, |line, select| {
                line.child(
                    {
                        let picker = div()
                            .id(("sort-picker", row))
                            .relative()
                            .min_w_0()
                            .flex_1()
                            .tooltip({
                                let label = label.clone();
                                move |window, cx| Tooltip::new(label.clone()).build(window, cx)
                            });
                        #[cfg(feature = "trace")]
                        let picker = picker
                            .when_some(crate::app::sort_probe("picker", row), |picker, probe| {
                                picker.on_prepaint(probe)
                            });
                        picker
                    }
                    .child(
                        Select::new(&select)
                            .id(("sort-column", row))
                            .accessibility_label(format!("Sort column {}: {label}", row + 1))
                            .search_placeholder("Find a column")
                            .w_full()
                            .menu_width(px(300.)),
                    ),
                )
            })
            .child(
                div().w(px(136.)).child(
                    Button::new(("sort-direction", row))
                        .outline()
                        .w_full()
                        .icon(if key.descending {
                            IconName::ArrowDown
                        } else {
                            IconName::ArrowUp
                        })
                        .label(direction)
                        .accessibility_label(format!("{name}: {direction}. Change direction"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_direction(row, window, cx)
                        })),
                ),
            )
            .child(
                div().w(px(112.)).child(
                    Button::new(("sort-nulls", row))
                        .outline()
                        .w_full()
                        .label(nulls)
                        .accessibility_label(format!("{name}: {nulls}. Change NULL placement"))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_nulls(row, cx))),
                ),
            )
            .child(
                Button::new(("sort-up", row))
                    .ghost()
                    .icon(IconName::ArrowUp)
                    .disabled(row == 0)
                    .accessibility_label(format!("Move {name} up in priority"))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.move_up(row, window, cx)),
                    ),
            )
            .child(
                Button::new(("sort-remove", row))
                    .ghost()
                    .icon(IconName::Close)
                    .accessibility_label(format!("Remove {name} from the sort"))
                    .on_click(cx.listener(move |this, _, window, cx| this.remove(row, window, cx))),
            )
    }
}

impl Render for SortEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let rows: Vec<_> = self
            .draft
            .clone()
            .into_iter()
            .enumerate()
            .map(|(row, key)| self.row(row, key, cx).into_any_element())
            .collect();
        #[cfg(feature = "trace")]
        crate::metrics::drawn(|| format!("sort-editor|{}", rows.len()));
        let empty = rows.is_empty();
        let panel = v_flex().relative();
        let body = v_flex().relative();
        let footer = h_flex().relative();
        #[cfg(feature = "trace")]
        let (panel, body, footer) = (
            panel.when_some(crate::app::sort_probe("popover", 0), |element, probe| {
                element.on_prepaint(probe)
            }),
            body.when_some(crate::app::sort_probe("body", 0), |element, probe| {
                element.on_prepaint(probe)
            }),
            footer.when_some(crate::app::sort_probe("footer", 0), |element, probe| {
                element.on_prepaint(probe)
            }),
        );
        panel
            .id("sort-editor")
            .track_focus(&self.focus)
            .key_context("SortEditor")
            .gap(px(space::S))
            .w(px(570.))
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
                    // is the button's click, and in a column menu it picks.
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
                            .child("Sort"),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("sort-clear")
                            .ghost()
                            .label("Clear all")
                            .disabled(empty)
                            .accessibility_label("Clear all sorting")
                            .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))),
                    ),
            )
            .child(
                body.id("sort-rows")
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(px(space::S))
                    .children(rows)
                    .when(empty, |body| {
                        body.child(
                            div()
                                .text_size(px(text::META))
                                .text_color(theme.muted_foreground)
                                .child(sorting::default_order(self.meta.ordered)),
                        )
                    })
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
                footer
                    .flex_shrink_0()
                    .gap(px(space::S))
                    .items_center()
                    .pt(px(space::S))
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        Button::new("sort-add")
                            .ghost()
                            .icon(icon(IconName::Plus))
                            .label("Sort column")
                            .accessibility_label("Add a sort column")
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("sort-cancel")
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    )
                    .child(
                        Button::new("sort-apply")
                            .primary()
                            .label("Apply sort")
                            .on_click(cx.listener(|this, _, _, cx| this.apply(cx))),
                    ),
            )
    }
}
