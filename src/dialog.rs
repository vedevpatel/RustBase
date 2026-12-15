//! The one shell every connection and account dialog uses.
//!
//! GPUI's dialog host already does the hard parts: it dims and blocks the
//! window behind, traps Tab inside, sends Escape to a cancel handler and Enter
//! to a confirm handler, and puts focus back where it was when the dialog
//! closes. This module only fixes the look (width, a title row, a scrolling
//! body and a footer that never scrolls away) and the open rules, so every
//! dialog behaves alike and none builds its own frame.

use std::rc::Rc;

use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{size, space, text};

/// The default width. The host shrinks it to fit a narrower window.
pub const WIDTH: f32 = 510.;

/// Room kept above and below a dialog. The host keeps its own margin on top
/// of this, so the footer stays on screen at 900×600.
const VERTICAL_ROOM: f32 = 96.;

/// A key's action. Returns whether the dialog should close.
pub type KeyAction = Rc<dyn Fn(&mut Window, &mut App) -> bool>;

/// What a dialog does for the two keys every dialog answers to.
pub struct Keys {
    /// Enter, outside a multi-line field. Returns whether to close.
    pub confirm: KeyAction,
    /// Escape. Returns whether to close.
    pub cancel: KeyAction,
}

/// Opens `view` as a dialog, unless one is already open. Returns whether it
/// opened, so a second shortcut press or click opens nothing.
pub fn open<V: Render>(view: Entity<V>, keys: Keys, window: &mut Window, cx: &mut App) -> bool {
    if window.has_active_dialog(cx) {
        return false;
    }
    let view: AnyView = view.into();
    window.open_dialog(cx, move |dialog, _, _| {
        let (confirm, cancel) = (keys.confirm.clone(), keys.cancel.clone());
        dialog
            .w(px(WIDTH))
            .p_0()
            .close_button(false)
            .overlay_closable(false)
            .entrance(DialogEntrance::None)
            .on_ok(move |_, window, cx| confirm(window, cx))
            .on_cancel(move |_, window, cx| cancel(window, cx))
            .child(view.clone())
    });
    true
}

/// Whether any dialog is open. Shortcuts that act on the window behind a
/// dialog check this first, so typing in a field never triggers one.
pub fn is_open(window: &mut Window, cx: &mut App) -> bool {
    window.has_active_dialog(cx)
}

/// Closes the top dialog.
pub fn close(window: &mut Window, cx: &mut App) {
    window.close_dialog(cx);
}

/// The dialog's layout: a title row, a body that scrolls when the window is
/// short, and a footer that stays put. `label` also names the dialog for
/// assistive technology.
pub fn frame(
    label: impl Into<SharedString>,
    body: impl IntoElement,
    footer: impl IntoElement,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let label: SharedString = label.into();
    let room = (window.viewport_size().height.as_f32() - VERTICAL_ROOM).max(160.);
    v_flex()
        .id("dialog-frame")
        .role(Role::Group)
        .aria_label(label.clone())
        .w_full()
        .max_h(px(room))
        .child(
            div()
                .px(px(space::XL))
                .py(px(space::L))
                .border_b_1()
                .border_color(theme.border)
                .text_size(px(text::DIALOG))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(
            v_flex()
                .id("dialog-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(space::XL))
                .py(px(space::L))
                .gap(px(space::M))
                .child(body),
        )
        .child(
            h_flex()
                .px(px(space::XL))
                .py(px(space::M))
                .gap(px(space::S))
                .justify_end()
                .items_center()
                .border_t_1()
                .border_color(theme.border)
                .bg(theme.secondary)
                .rounded_b(px(size::RADIUS))
                .child(footer),
        )
}

/// A control that gets a red outline when something is wrong with it. The
/// border is always there, transparent when all is well, so a field does not
/// move when an error appears.
pub fn outlined(control: impl IntoElement, flagged: bool, cx: &App) -> Div {
    div()
        .rounded(px(size::RADIUS))
        .border_1()
        .border_color(if flagged {
            cx.theme().danger
        } else {
            gpui_kit::transparent_black()
        })
        .child(control)
}

/// A labelled field: its label, the control, and its error beneath it.
pub fn field(label: &'static str, control: impl IntoElement, error: Option<&str>, cx: &App) -> Div {
    let theme = cx.theme();
    let label: SharedString = label.into();
    v_flex()
        .gap(px(space::XS))
        .child(
            div()
                .text_size(px(text::META))
                .text_color(theme.muted_foreground)
                .child(label),
        )
        .child(control)
        .when_some(error, |field, error| {
            field.child(
                div()
                    .text_size(px(text::META))
                    .text_color(theme.danger)
                    .child(error.to_owned()),
            )
        })
}
