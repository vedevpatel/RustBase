//! Design tokens: the palette, type sizes, spacing and fixed dimensions the
//! whole window draws from.
//!
//! Colors live in one `Palette`. Components keep reading `cx.theme()`, and
//! `Palette::apply` maps the palette onto that theme once at startup, so a
//! stock `Button` or `Input` picks up the same colors as our own elements. A
//! dark palette would be a second constructor beside `Palette::light`; nothing
//! else reads a hex value.

use gpui_kit::component::{Theme, ThemeColor};
use gpui_kit::*;

/// Spacing scale in pixels. Use these instead of ad-hoc numbers.
pub mod space {
    pub const XS: f32 = 4.;
    pub const S: f32 = 8.;
    pub const M: f32 = 12.;
    pub const L: f32 = 16.;
    pub const XL: f32 = 24.;
}

/// Type sizes in pixels. The app's rem stays at 16 so the stock components
/// keep their spacing; text sizes are set in pixels where they matter.
pub mod text {
    /// Standard UI text.
    pub const BODY: f32 = 13.;
    /// Secondary metadata.
    pub const META: f32 = 12.;
    /// Dialog headings.
    pub const DIALOG: f32 = 18.;
    /// The launch screen heading.
    pub const LAUNCH: f32 = 26.;
}

/// Fixed dimensions in pixels.
pub mod size {
    pub const ICON: f32 = 16.;
    pub const HEADER: f32 = 48.;
    pub const TOOLBAR: f32 = 48.;
    pub const FOOTER: f32 = 32.;
    pub const SIDEBAR: f32 = 232.;
    /// Control height for header buttons.
    /// Height of one catalog row.
    pub const ROW: f32 = 32.;
    /// Below this window width the sidebar becomes an overlay drawer.
    pub const DRAWER_BREAKPOINT: f32 = 1040.;
    /// Radius of buttons, inputs and rows.
    pub const RADIUS: f32 = 6.;
}

/// Every color the app uses. Text and surfaces first, then state colors.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub canvas: Rgba,
    pub sidebar: Rgba,
    pub text: Rgba,
    pub text_secondary: Rgba,
    pub border: Rgba,
    /// Actions and keyboard focus.
    pub accent: Rgba,
    pub accent_hover: Rgba,
    pub accent_pressed: Rgba,
    /// Text on an accent surface.
    pub on_accent: Rgba,
    /// The selected row or item.
    pub selection: Rgba,
    pub connected: Rgba,
    pub warning: Rgba,
    /// Errors. Not part of the approved palette: the stock red misses 4.5:1
    /// on white, so this is the same hue at a readable depth.
    pub danger: Rgba,
    /// Hovered and pressed neutral surfaces.
    pub hover: Rgba,
    pub pressed: Rgba,
}

/// Colour and opacity that, over the white canvas, come out as `selection`.
const SELECTION_WASH: u32 = 0xE4732A;
const SELECTION_WASH_ALPHA: f32 = 0.15;

impl Palette {
    pub fn light() -> Self {
        Self {
            canvas: rgb(0xFFFFFF),
            sidebar: rgb(0xF8F8F6),
            text: rgb(0x252725),
            text_secondary: rgb(0x656862),
            border: rgb(0xE4E4DF),
            accent: rgb(0xAC401E),
            accent_hover: rgb(0x9A3819),
            accent_pressed: rgb(0x872F13),
            on_accent: rgb(0xFFFFFF),
            selection: rgb(0xFBEADF),
            connected: rgb(0x197254),
            warning: rgb(0x975210),
            danger: rgb(0xB42318),
            hover: rgb(0xF1F1EE),
            pressed: rgb(0xE8E8E3),
        }
    }

    /// Writes the palette into the component theme. Call once after
    /// `gpui_kit::init`.
    pub fn apply(self, cx: &mut App) {
        Theme::update(cx, |theme| {
            theme.colors = self.theme_colors(theme.colors);
            theme.radius = px(size::RADIUS);
            theme.radius_lg = px(size::RADIUS + 2.);
            theme.shadow = false;
        });
    }

    fn theme_colors(&self, mut colors: ThemeColor) -> ThemeColor {
        let c = |color: Rgba| Hsla::from(color);
        colors.background = c(self.canvas);
        colors.foreground = c(self.text);
        colors.muted = c(self.sidebar);
        colors.muted_foreground = c(self.text_secondary);
        colors.border = c(self.border);
        colors.input = c(self.border);
        colors.popover = c(self.canvas);
        colors.popover_foreground = c(self.text);
        colors.accent = c(self.hover);
        colors.accent_foreground = c(self.text);
        colors.button = c(self.canvas);
        colors.button_hover = c(self.hover);
        colors.button_active = c(self.pressed);
        colors.button_foreground = c(self.text);
        colors.button_primary = c(self.accent);
        colors.button_primary_hover = c(self.accent_hover);
        colors.button_primary_active = c(self.accent_pressed);
        colors.button_primary_foreground = c(self.on_accent);
        colors.primary = c(self.accent);
        colors.primary_hover = c(self.accent_hover);
        colors.primary_active = c(self.accent_pressed);
        colors.primary_foreground = c(self.on_accent);
        colors.secondary = c(self.canvas);
        colors.secondary_hover = c(self.hover);
        colors.secondary_active = c(self.pressed);
        colors.secondary_foreground = c(self.text);
        colors.ring = c(self.accent);
        colors.caret = c(self.accent);
        colors.selection = c(self.selection);
        colors.link = c(self.accent);
        colors.link_hover = c(self.accent_hover);
        colors.link_active = c(self.accent_pressed);
        colors.success = c(self.connected);
        colors.success_hover = c(self.connected);
        colors.success_active = c(self.connected);
        colors.success_foreground = c(self.on_accent);
        colors.warning = c(self.warning);
        colors.warning_hover = c(self.warning);
        colors.warning_active = c(self.warning);
        colors.warning_foreground = c(self.on_accent);
        colors.danger = c(self.danger);
        colors.danger_hover = c(self.danger);
        colors.danger_active = c(self.danger);
        colors.danger_foreground = c(self.on_accent);
        colors.sidebar = c(self.sidebar);
        colors.sidebar_foreground = c(self.text);
        colors.sidebar_border = c(self.border);
        colors.sidebar_accent = c(self.hover);
        colors.sidebar_accent_foreground = c(self.text);
        colors.sidebar_primary = c(self.accent);
        colors.sidebar_primary_foreground = c(self.on_accent);
        colors.title_bar = c(self.sidebar);
        colors.title_bar_border = c(self.border);
        colors.status_bar = c(self.canvas);
        colors.status_bar_border = c(self.border);
        colors.list = c(self.canvas);
        colors.list_hover = c(self.hover);
        colors.list_active = c(self.selection);
        colors.list_active_border = c(self.accent);
        colors.table = c(self.canvas);
        colors.table_head = c(self.sidebar);
        colors.table_head_foreground = c(self.text);
        colors.table_row_border = c(self.border);
        colors.table_hover = c(self.hover);
        // The table paints its selected cell as an overlay above the text, so
        // this one must stay see-through. The wash is the accent's orange at
        // 15%, which over white is the approved selection color.
        colors.table_active = Hsla {
            a: SELECTION_WASH_ALPHA,
            ..c(rgb(SELECTION_WASH))
        };
        colors.table_active_border = c(self.accent);
        colors.tab_bar = c(self.sidebar);
        colors
    }
}

/// The meaning of a status. Always shown with text, never by color alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Connected,
    Warning,
    Neutral,
}

impl Tone {
    pub fn color(self, cx: &App) -> Hsla {
        let theme = cx.global::<Theme>();
        match self {
            Tone::Connected => theme.success,
            Tone::Warning => theme.warning,
            Tone::Neutral => theme.muted_foreground,
        }
    }
}

/// WCAG contrast ratio of two colors, 1 to 21.
#[cfg(test)]
pub fn contrast(a: Rgba, b: Rgba) -> f32 {
    fn luminance(color: Rgba) -> f32 {
        let channel = |value: f32| {
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
    }
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that would bring GPUI's own `test` attribute into scope.
    use super::{Palette, ThemeColor, contrast, rgb, space};

    #[test]
    fn approved_palette_values() {
        let palette = Palette::light();
        assert_eq!(palette.canvas, rgb(0xFFFFFF));
        assert_eq!(palette.sidebar, rgb(0xF8F8F6));
        assert_eq!(palette.text, rgb(0x252725));
        assert_eq!(palette.text_secondary, rgb(0x656862));
        assert_eq!(palette.border, rgb(0xE4E4DF));
        assert_eq!(palette.accent, rgb(0xAC401E));
        assert_eq!(palette.selection, rgb(0xFBEADF));
        assert_eq!(palette.connected, rgb(0x197254));
        assert_eq!(palette.warning, rgb(0x975210));
    }

    #[test]
    fn text_meets_contrast_on_every_surface_it_sits_on() {
        let p = Palette::light();
        for surface in [p.canvas, p.sidebar, p.selection, p.hover] {
            for (name, text) in [
                ("text", p.text),
                ("secondary", p.text_secondary),
                ("accent", p.accent),
                ("connected", p.connected),
                ("warning", p.warning),
                ("danger", p.danger),
            ] {
                let ratio = contrast(text, surface);
                assert!(ratio >= 4.5, "{name} on {surface:?} is {ratio:.2}:1");
            }
        }
        assert!(contrast(p.on_accent, p.accent) >= 4.5);
        assert!(contrast(p.on_accent, p.accent_pressed) >= 4.5);
    }

    #[test]
    fn the_selected_cell_overlay_lets_the_text_show_through() {
        let colors = Palette::light().theme_colors(ThemeColor::default());
        let wash = colors.table_active;
        assert!(wash.a < 0.5, "an opaque overlay would hide the cell text");
        // Over white it comes out as the approved selection colour, within
        // rounding.
        let over_white = rgb(0xFFFFFF).blend(wash.into());
        let want = Palette::light().selection;
        for (got, want) in [
            (over_white.r, want.r),
            (over_white.g, want.g),
            (over_white.b, want.b),
        ] {
            assert!((got - want).abs() < 0.01, "{over_white:?} vs {want:?}");
        }
    }

    #[test]
    fn the_focus_ring_stands_out_from_its_surroundings() {
        let p = Palette::light();
        // Non-text contrast: 3:1 against what the ring sits next to.
        for surface in [p.canvas, p.sidebar, p.selection] {
            assert!(contrast(p.accent, surface) >= 3.);
        }
    }

    #[test]
    fn spacing_follows_the_four_point_scale() {
        for step in [space::XS, space::S, space::M, space::L, space::XL] {
            assert_eq!(step % 4., 0.);
        }
    }
}
