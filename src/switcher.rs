//! The keyboard-driven project switcher: a palette over the window with a
//! search field and one dense row per saved project.
//!
//! It draws only from `Entry` rows built from memory when it opens, so a
//! keystroke filters a list already in hand and choosing a row hands the id
//! back to the app, which does the switch.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::supabase::switcher::{Entry, initial_selection, link_label, rank, step};
use crate::supabase::workspace::Link;

#[cfg(feature = "trace")]
mod bench;
#[cfg(feature = "trace")]
mod fixture;
#[cfg(feature = "trace")]
pub use bench::run_bench;
#[cfg(feature = "trace")]
pub use fixture::{run_fixture, seed};

const WIDTH: f32 = 560.;
const ROW_HEIGHT: f32 = 40.;
const MAX_ROWS: f32 = 8.;

pub enum SwitcherEvent {
    /// The user chose this project.
    Pick(String),
    Close,
}

pub struct Switcher {
    input: Entity<InputState>,
    entries: Vec<Entry>,
    /// Indexes into `entries`, best first.
    ranked: Vec<usize>,
    selected: usize,
    scroll: UniformListScrollHandle,
    /// The rows the list built for the last frame, for the fixture.
    #[cfg(feature = "trace")]
    built: std::ops::Range<usize>,
    _subscription: Subscription,
}

impl EventEmitter<SwitcherEvent> for Switcher {}

impl Focusable for Switcher {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl Switcher {
    pub fn new(entries: Vec<Entry>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Switch project…"));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, input, event: &InputEvent, _, cx| match event {
                InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    this.set_query(&query, cx);
                }
                InputEvent::PressEnter { .. } => this.confirm(cx),
                _ => {}
            },
        );
        let ranked = rank(&entries, "");
        let selected = initial_selection(&entries, &ranked);
        let this = Self {
            input,
            entries,
            ranked,
            selected,
            scroll: UniformListScrollHandle::new(),
            #[cfg(feature = "trace")]
            built: 0..0,
            _subscription: subscription,
        };
        window.focus(&this.focus_handle(cx), cx);
        this
    }

    fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.ranked = rank(&self.entries, query);
        // The best match is first. With no query, stay on the active project.
        self.selected = if query.trim().is_empty() {
            initial_selection(&self.entries, &self.ranked)
        } else {
            0
        };
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.selected = step(self.selected, self.ranked.len(), delta);
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(&index) = self.ranked.get(self.selected) {
            cx.emit(SwitcherEvent::Pick(self.entries[index].id.clone()));
        }
    }

    #[cfg(feature = "trace")]
    pub fn selected_name(&self) -> Option<&str> {
        let index = *self.ranked.get(self.selected)?;
        Some(&self.entries[index].name)
    }

    #[cfg(feature = "trace")]
    pub fn selected_position(&self) -> usize {
        self.selected
    }

    #[cfg(feature = "trace")]
    pub fn built(&self) -> std::ops::Range<usize> {
        self.built.clone()
    }

    #[cfg(feature = "trace")]
    pub fn visible(&self) -> usize {
        self.ranked.len()
    }

    #[cfg(feature = "trace")]
    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    fn render_row(&self, position: usize, entry: &Entry, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let selected = position == self.selected;
        let dot = match entry.link {
            Link::Online => theme.success,
            Link::Connecting { .. } | Link::NeedsPassword | Link::Misconfigured => theme.warning,
            Link::Offline { .. } => theme.danger,
            Link::Idle => theme.muted_foreground.opacity(0.5),
        };
        let id = entry.id.clone();
        h_flex()
            .id(("project", position))
            .h(px(ROW_HEIGHT))
            .px_3()
            .gap_3()
            .flex_shrink_0()
            .items_center()
            .cursor_pointer()
            .when(selected, |row| row.bg(theme.accent))
            .hover(|row| row.bg(theme.accent))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(SwitcherEvent::Pick(id.clone()));
            }))
            .child(
                Icon::new(IconName::Database)
                    .small()
                    .text_color(theme.muted_foreground),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_sm().truncate().child(entry.name.clone()))
                            .children(link_label(entry.link).map(|label| {
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(label)
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .child(entry.detail.clone()),
                    ),
            )
            .children(entry.tables.map(|tables| {
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(match tables {
                        1 => "1 table".to_owned(),
                        n => format!("{n} tables"),
                    })
            }))
            .child(div().size_2().flex_shrink_0().rounded_full().bg(dot))
            .child(
                div().w_4().flex_shrink_0().children(
                    entry
                        .active
                        .then(|| Icon::new(IconName::Check).small().text_color(theme.success)),
                ),
            )
    }
}

impl Render for Switcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Names the query and the selected row, for the benchmark.
        crate::metrics::drawn(|| {
            let selected = self
                .ranked
                .get(self.selected)
                .map_or("", |&index| self.entries[index].name.as_str());
            format!("switcher|{}|{selected}", self.input.read(cx).value())
        });
        let theme = cx.theme().clone();
        let count = self.ranked.len();
        let empty = if self.entries.is_empty() {
            "No projects yet. Add one from Supabase or PostgreSQL."
        } else {
            "No matching projects"
        };

        v_flex()
            .id("project-switcher-panel")
            .key_context("Switcher")
            .w(px(WIDTH))
            .max_w_full()
            .overflow_hidden()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg()
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.move_selection(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.move_selection(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|_, _: &Escape, _, cx| {
                cx.emit(SwitcherEvent::Close);
                cx.stop_propagation();
            }))
            .child(
                div().p_2().border_b_1().border_color(theme.border).child(
                    Input::new(&self.input)
                        .aria_label("Switch project")
                        .appearance(false)
                        .prefix(Icon::new(IconName::Search).small()),
                ),
            )
            .child(if count == 0 {
                div()
                    .h(px(ROW_HEIGHT * 2.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(empty)
                    .into_any_element()
            } else {
                // Only the rows in view are built, so opening the palette and
                // each keystroke cost the same with 4 projects or 400.
                uniform_list(
                    "project-switcher-list",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        #[cfg(feature = "trace")]
                        {
                            this.built = range.clone();
                        }
                        range
                            .map(|position| {
                                let entry = this.entries[this.ranked[position]].clone();
                                this.render_row(position, &entry, cx)
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .h(px(ROW_HEIGHT * count.min(MAX_ROWS as usize) as f32))
                .into_any_element()
            })
            .child(
                h_flex()
                    .px_3()
                    .py_1p5()
                    .gap_4()
                    .border_t_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("↑↓ Navigate")
                    .child("↵ Open")
                    .child("Esc Close"),
            )
    }
}
