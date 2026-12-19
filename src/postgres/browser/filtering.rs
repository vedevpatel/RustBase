//! The pane's filter (P2.1c.2): opening the builder, applying its draft, and
//! the chips of the filter in force.
//!
//! Apply is the only thing that reads. The builder stays open while the read
//! runs, so a refused or failed read leaves the draft in front of the person
//! to correct; it closes, and focus goes back, when the filtered page lands.
//! The ordering in force is kept, and the first page is read again.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::*;

use crate::theme::{size, space, text};
use crate::ui::icon;

use super::super::filter::Filter;
use super::super::keyset::ViewRequest;
use super::super::metadata::TableMeta;
use super::filter_chips;
use super::filter_editor::{FilterEditor, FilterEditorEvent};
use super::{PostgresPane, filter_draft::Logic};

impl PostgresPane {
    pub fn filter_open(&self) -> bool {
        self.filter_editor.is_some()
    }

    /// Each opening has its own editor and subscription, so a late event from
    /// one discarded by navigation cannot apply to a later opening.
    pub fn open_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter_open() || self.busy() || self.session.is_none() {
            return;
        }
        if self.sort_open() {
            self.close_sort(window, cx);
        }
        let Some(page) = &self.page else {
            return;
        };
        let meta = page.shown.meta().clone();
        let applied = page.shown.view.filter.clone();
        let editor = cx.new(|cx| FilterEditor::new(meta, applied.as_deref(), window, cx));
        self.filter_subscription = Some(cx.subscribe_in(
            &editor,
            window,
            |pane, editor, event: &FilterEditorEvent, window, cx| match event {
                FilterEditorEvent::Apply(filter, meta) => {
                    pane.apply_filter(editor, filter.clone(), meta, window, cx)
                }
                FilterEditorEvent::Close => pane.close_filter(window, cx),
            },
        ));
        self.filter_opener = window.focused(cx);
        let focus = editor.read(cx).focus_handle().clone();
        self.filter_editor = Some(editor);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Removes the editor without moving focus during navigation.
    pub(super) fn discard_filter(&mut self) {
        self.filter_subscription = None;
        self.filter_editor = None;
        self.filter_opener = None;
        self.filter_applying = false;
    }

    /// Both popovers' drafts: the table, project or session they were made
    /// for is gone.
    pub(super) fn discard_editors(&mut self) {
        self.discard_sort();
        self.discard_filter();
    }

    /// Restores the opener for Cancel, Escape and Apply.
    pub fn close_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.filter_open() {
            return;
        }
        let back = self.filter_opener.take().or_else(|| {
            self.page
                .as_ref()
                .map(|page| page.grid.read(cx).focus_handle(cx))
        });
        self.discard_filter();
        if let Some(back) = back {
            window.focus(&back, cx);
        }
        cx.notify();
    }

    /// Applies the draft to the schema that supplied its columns. The editor
    /// stays until the read settles (`filter_settled`).
    fn apply_filter(
        &mut self,
        editor: &Entity<FilterEditor>,
        filter: Option<Filter>,
        meta: &TableMeta,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.filter_editor.as_ref() != Some(editor) {
            return;
        }
        let Some(page) = self.page.as_ref() else {
            self.close_filter(window, cx);
            return;
        };
        if !page.shown.meta().same_as(meta) {
            self.close_filter(window, cx);
            return;
        }
        let view = self.applied_view();
        if view.filter.as_deref() == filter.as_ref() {
            self.close_filter(window, cx);
            return;
        }
        let next = ViewRequest {
            filter: filter.map(Arc::new),
            ..view
        };
        // Before the read: a cached page lands inside `set_view`.
        self.filter_applying = true;
        if !self.set_view(next, window, cx) {
            self.filter_applying = false;
            let editor = editor.downgrade();
            cx.defer(move |cx| {
                let _ = editor.update(cx, |editor, cx| {
                    editor.say("Wait for the current read to finish, then apply again.", cx)
                });
            });
        }
    }

    /// A read ended. After a filter Apply, the builder closes on success; on
    /// failure it stays, with what went wrong, for the draft to be corrected.
    pub(super) fn filter_settled(
        &mut self,
        failure: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !std::mem::take(&mut self.filter_applying) {
            return;
        }
        match (failure, self.filter_editor.clone()) {
            (None, _) => self.close_filter(window, cx),
            (Some(message), Some(editor)) => {
                let message = message.to_owned();
                editor.update(cx, |editor, cx| editor.say(&message, cx));
            }
            (Some(_), None) => {}
        }
    }

    /// The editor of a filter made for another schema than the page now shown.
    pub(super) fn filter_editor_is_stale(&self, meta: &TableMeta, cx: &App) -> bool {
        self.filter_editor
            .as_ref()
            .is_some_and(|editor| !meta.same_as(editor.read(cx).meta()))
    }

    /// Clears the filter in force. The ordering stays.
    pub fn clear_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter_open() || self.busy() {
            return;
        }
        let view = self.applied_view();
        if view.filter.is_some() {
            self.set_view(
                ViewRequest {
                    filter: None,
                    ..view
                },
                window,
                cx,
            );
        }
    }

    /// Removes one top-level chip's condition or group from the filter.
    fn remove_chip(&mut self, member: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter_open() || self.busy() {
            return;
        }
        let view = self.applied_view();
        let Some(filter) = view.filter.as_deref() else {
            return;
        };
        if let Ok(rest) = filter_chips::without(filter, member) {
            let next = ViewRequest {
                filter: rest.map(Arc::new),
                ..view
            };
            self.set_view(next, window, cx);
        }
    }

    pub(super) fn filter_overlay(editor: Entity<FilterEditor>) -> impl IntoElement {
        deferred(
            h_flex()
                .absolute()
                .top(px(space::S))
                .bottom(px(space::S))
                .left(px(space::M))
                .right(px(space::M))
                .items_start()
                .justify_end()
                .child(editor),
        )
        .with_priority(1)
    }

    /// The filter in force as chips, how they combine, and Clear. `budget`
    /// is how many characters of chip fit on a line; the rest are counted by
    /// a "+n more" chip that opens the builder, where all of them are.
    pub(super) fn filter_bar(&self, budget: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = self.page.as_ref()?;
        let filter = page.shown.view.filter.as_deref()?;
        let theme = cx.theme().clone();
        let summary = filter_chips::summarize(filter, page.shown.meta());
        let shown = filter_chips::fit(&summary.chips, budget);
        let hidden = summary.chips.len() - shown;
        let word = match summary.logic {
            Some(Logic::All) => "AND",
            Some(Logic::Any) => "OR",
            None => "",
        };
        let mut line = h_flex()
            .id("filter-chips")
            .px(px(space::M))
            .py(px(space::XS))
            .gap(px(space::XS))
            .items_center()
            .flex_shrink_0()
            .overflow_hidden()
            .text_size(px(text::META))
            .child(div().text_color(theme.muted_foreground).child(
                match filter.condition_count() {
                    1 => "Filter · 1 condition".to_owned(),
                    n => format!("Filter · {n} conditions"),
                },
            ));
        for (index, chip) in summary.chips.iter().take(shown).enumerate() {
            if index > 0 {
                line = line.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(word),
                );
            }
            let spoken = format!("Remove filter: {}", chip.text);
            line = line.child(
                h_flex()
                    .id(("filter-chip", index))
                    .gap(px(2.))
                    .items_center()
                    .pl(px(space::S))
                    .rounded(px(size::RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .child(chip.text.clone())
                    .child(
                        Button::new(("filter-chip-remove", index))
                            .ghost()
                            .icon(IconName::Close)
                            .accessibility_label(spoken)
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.remove_chip(index, window, cx)
                            })),
                    ),
            );
        }
        if hidden > 0 {
            line = line.child(
                Button::new("filter-more")
                    .ghost()
                    .label(format!("+{hidden} more"))
                    .accessibility_label(format!(
                        "{hidden} more filter conditions. Open the filter"
                    ))
                    .on_click(cx.listener(|pane, _, window, cx| pane.open_filter(window, cx))),
            );
        }
        Some(
            line.child(div().flex_1())
                .child(
                    Button::new("filter-clear-applied")
                        .ghost()
                        .icon(icon(IconName::ListFilter))
                        .label("Clear")
                        .accessibility_label("Clear the filter")
                        .on_click(cx.listener(|pane, _, window, cx| pane.clear_filter(window, cx))),
                )
                .into_any_element(),
        )
    }
}

#[cfg(feature = "trace")]
impl PostgresPane {
    /// Fills the open builder with a gallery draft.
    pub fn fixture_fill_filter(
        &mut self,
        kind: super::filter_editor::FixtureDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.filter_editor.clone() {
            editor.update(cx, |editor, cx| editor.fixture_fill(kind, window, cx));
        }
    }

    pub fn fixture_filter_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.filter_editor.clone() {
            editor.update(cx, |editor, cx| editor.add_condition(&[], window, cx));
        }
    }

    pub fn fixture_filter_apply(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.filter_editor.clone() {
            editor.update(cx, |editor, cx| editor.apply(cx));
        }
    }

    /// Where focus is: inside the builder, or in the grid.
    pub fn fixture_filter_focused(&self, window: &Window, cx: &App) -> bool {
        self.filter_editor
            .as_ref()
            .is_some_and(|editor| editor.read(cx).focus_handle().contains_focused(window, cx))
    }
}
