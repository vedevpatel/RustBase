//! The keyboard-driven project switcher: a palette over the window with a
//! search field and one dense row per saved project.
//!
//! It draws only from `Entry` rows built from memory when it opens, so a
//! keystroke filters a list already in hand and choosing a row hands the id
//! back to the app, which does the switch.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::supabase::switcher::{Entry, initial_selection, rank, step};
use crate::theme::{Tone, size, space, text};
use crate::ui::{icon, link_status};

#[cfg(feature = "trace")]
mod bench;
#[cfg(feature = "trace")]
mod fixture;
#[cfg(feature = "trace")]
pub use bench::run_bench;
#[cfg(feature = "trace")]
pub use fixture::{run_fixture, seed};

const WIDTH: f32 = 560.;
const ROW_HEIGHT: f32 = 52.;
const MAX_ROWS: f32 = 6.;
const AVATAR: f32 = 32.;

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

    /// One project: a letter tile, its name and where it lives, and how it is
    /// connected. The frame gives the row the list's width, because a list
    /// row is otherwise laid out at the width of its content.
    fn render_row(
        &self,
        position: usize,
        entry: &Entry,
        count: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let selected = position == self.selected;
        let (tone, status) = link_status(entry.link);
        let tone_color = tone.color(cx);
        let id = entry.id.clone();
        // The tile takes the tone of the connection, so it never relies on
        // colour alone: the status is also written out beside it.
        let (tile, letter) = match tone {
            Tone::Connected => (tone_color.opacity(0.12), tone_color),
            Tone::Warning => (tone_color.opacity(0.12), tone_color),
            Tone::Neutral => (theme.muted, theme.muted_foreground),
        };
        let row = h_flex()
            .id(("project", position))
            .role(Role::ListBoxOption)
            .aria_label(entry.accessible_name())
            .aria_position_in_set(position + 1)
            .aria_size_of_set(count)
            .aria_selected(selected)
            .size_full()
            .px(px(space::S))
            .gap(px(space::M))
            .items_center()
            .rounded(px(size::RADIUS))
            .cursor_pointer()
            .when(selected, |row| row.bg(theme.list_active))
            .when(!selected, |row| row.hover(|row| row.bg(theme.list_hover)))
            // Whatever the row had to cut short is in the tooltip, whole.
            .tooltip({
                let full = SharedString::from(format!("{}\n{}", entry.name, entry.full_detail()));
                move |window, cx| Tooltip::new(full.clone()).build(window, cx)
            })
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(SwitcherEvent::Pick(id.clone()));
            }))
            .child(
                div()
                    .size(px(AVATAR))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(size::RADIUS))
                    .bg(tile)
                    .text_color(letter)
                    .text_size(px(text::BODY))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(entry.initial()),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(text::BODY))
                            .when(selected, |name| {
                                name.text_color(theme.primary)
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .child(entry.name.clone()),
                    )
                    .child(
                        // The detail gives way first; the short text that
                        // tells same-named projects apart never does.
                        h_flex()
                            .gap(px(space::XS))
                            .text_size(px(text::META))
                            .text_color(theme.muted_foreground)
                            .child(div().min_w_0().truncate().child(entry.detail.clone()))
                            .when(!entry.distinguisher.is_empty(), |line| {
                                line.child(
                                    div()
                                        .flex_shrink_0()
                                        .max_w(px(160.))
                                        .truncate()
                                        .child(format!("· {}", entry.distinguisher)),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(text::META))
                    .text_color(tone_color)
                    .child(status),
            )
            .child(
                div().w(px(size::ICON)).flex_shrink_0().children(
                    entry
                        .active
                        .then(|| icon(IconName::Check).text_color(theme.muted_foreground)),
                ),
            );
        div()
            .w_full()
            .h(px(ROW_HEIGHT))
            .px(px(space::S))
            .py(px(space::XS / 2.))
            .child(row)
            .into_any_element()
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
        let muted = theme.muted_foreground;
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
                div()
                    .p(px(space::M))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        // The field always has focus here, so it always wears
                        // the focus ring.
                        div()
                            .rounded(px(size::RADIUS + 2.))
                            .border_2()
                            .border_color(theme.primary)
                            .px(px(space::XS))
                            .child(
                                Input::new(&self.input)
                                    .aria_label("Switch project")
                                    .appearance(false)
                                    .prefix(icon(IconName::Search).text_color(muted))
                                    .suffix(Kbd::label("esc")),
                            ),
                    ),
            )
            .child(if count == 0 {
                div()
                    .id("project-switcher-empty")
                    .role(Role::Status)
                    .aria_label(empty)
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
                let list = uniform_list(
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
                                let count = this.ranked.len();
                                this.render_row(position, &entry, count, cx)
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .h(px(ROW_HEIGHT * count.min(MAX_ROWS as usize) as f32));
                div()
                    .id("project-switcher-options")
                    .role(Role::ListBox)
                    .aria_label(match count {
                        1 => "Projects, 1 shown".to_owned(),
                        n => format!("Projects, {n} shown"),
                    })
                    .child(list)
                    .into_any_element()
            })
            .child(
                h_flex()
                    .px(px(space::L))
                    .py(px(space::S))
                    .justify_between()
                    .border_t_1()
                    .border_color(theme.border)
                    .text_size(px(text::META))
                    .text_color(muted)
                    .child("↑↓  Navigate")
                    .child("↵  Open project"),
            )
    }
}
