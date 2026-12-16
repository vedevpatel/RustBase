//! Small shared pieces of the visual language. Anything used by more than one
//! screen lives here; one-off layout stays with its screen.

use std::sync::{Arc, LazyLock};

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::*;

use crate::supabase::workspace::Link;
use crate::theme::{Tone, size, space, text};

/// A 16 px outline icon in the current text color.
pub fn icon(name: IconName) -> Icon {
    Icon::new(name).size(px(size::ICON))
}

/// Digits of equal width (OpenType `tnum`), for any number that changes or
/// lines up with others.
pub fn tabular_figures() -> FontFeatures {
    static FIGURES: LazyLock<FontFeatures> =
        LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".into(), 1)])));
    FIGURES.clone()
}

/// A filled status dot. Callers always pair it with a text label.
pub fn dot(tone: Tone, cx: &App) -> Div {
    div()
        .size(px(6.))
        .flex_shrink_0()
        .rounded_full()
        .bg(tone.color(cx))
}

/// The stacked-layer mark with the product name.
pub fn wordmark(cx: &App) -> impl IntoElement {
    let accent = cx.theme().primary;
    h_flex()
        .gap_2()
        .items_center()
        .text_color(accent)
        .child(icon(IconName::Layers).size(px(22.)))
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("RustBase"),
        )
}

/// What to show for a project's connection, with the tone of its dot.
pub fn link_status(link: Link) -> (Tone, &'static str) {
    match link {
        Link::Idle => (Tone::Neutral, "Not connected"),
        Link::Online => (Tone::Connected, "Connected"),
        Link::Connecting { .. } => (Tone::Neutral, "Connecting…"),
        Link::Offline { .. } => (Tone::Warning, "Offline"),
        Link::NeedsPassword => (Tone::Warning, "Password needed"),
        Link::Misconfigured => (Tone::Warning, "Check settings"),
    }
}

/// Button text at the standard 13 px. The stock button sizes its own label at
/// 14 px, so ours goes in as content instead of `label`; give the button an
/// `accessibility_label` so it is still announced by name.
pub fn button_text(label: impl Into<SharedString>) -> Div {
    div().text_size(px(text::BODY)).child(label.into())
}

/// A state that fills the work area: what is happening or went wrong, and what
/// to do about it. `lead` is an icon or a spinner. Every state uses this one
/// layout, so switching between them moves nothing.
pub fn notice(
    lead: impl IntoElement,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    extra: Option<SharedString>,
    actions: impl IntoElement,
    cx: &App,
) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            v_flex()
                .max_w(px(420.))
                .px(px(space::XL))
                .gap(px(space::M))
                .items_center()
                .text_center()
                .child(lead)
                .child(
                    div()
                        .text_size(px(text::DIALOG))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.into()),
                )
                .child(div().text_color(muted).child(detail.into()))
                .children(extra.map(|line| {
                    div()
                        .text_size(px(text::META))
                        .text_color(muted)
                        .child(line)
                }))
                .child(actions),
        )
}

/// Secondary text: 12 px in the secondary color.
pub fn meta(cx: &App) -> Div {
    div()
        .text_size(px(text::META))
        .text_color(cx.theme().muted_foreground)
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that would bring GPUI's own `test` attribute into scope.
    use super::{Link, Tone, link_status};

    #[test]
    fn every_link_state_has_words_and_a_tone() {
        let states = [
            Link::Idle,
            Link::Online,
            Link::Connecting { attempts: 0 },
            Link::Offline {
                attempts: 1,
                retry_at: 0,
            },
            Link::NeedsPassword,
            Link::Misconfigured,
        ];
        for link in states {
            let (_, label) = link_status(link);
            assert!(!label.is_empty());
        }
        assert_eq!(link_status(Link::Online), (Tone::Connected, "Connected"));
        assert_eq!(link_status(Link::Idle), (Tone::Neutral, "Not connected"));
        assert_eq!(
            link_status(Link::Offline {
                attempts: 1,
                retry_at: 0
            })
            .0,
            Tone::Warning
        );
    }
}
