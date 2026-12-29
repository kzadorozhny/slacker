//! Shared icon-only button builder that enforces popup hints (tooltips) and
//! accessible metadata across all `slacker-ui` views.
//!
//! Slacker's app-wide UI rule requires every icon-like (icon-only / symbol-only)
//! button to expose a popup hint explaining its action. Constructing icon buttons
//! through [`IconButton`] enforces this at compile time via a required `tooltip`
//! parameter alongside `test_id`, `accessibility_label`, and `UiTypeScale` sizing.

use nsh_base::{button, theme, tooltip};
use nsh_core::{
    element::{AdaptiveColor, Signal},
    prelude::{ComponentBuilder, FontWeight, IntoElement, ParentElement, Styled, px, text},
};

use crate::typography::{UiTypeScale, type_scale};

const ICON_FG: AdaptiveColor = AdaptiveColor::rgb(0x52_52_5B, 0xA1_A1_AA);
const HOVER_BG: AdaptiveColor = AdaptiveColor::rgb(0xF3_F4_F6, 0x26_26_26);
const ACTIVE_BG: AdaptiveColor = AdaptiveColor::rgb(0xE5_E7_EB, 0x33_33_33);
const HIGHLIGHTED_HOVER_BG: AdaptiveColor = AdaptiveColor::rgb(0xE5_E7_EB, 0x33_33_33);
const HIGHLIGHTED_ACTIVE_BG: AdaptiveColor = AdaptiveColor::rgb(0xD1_D5_DB, 0x38_38_38);

/// Enabled/disabled interactivity state for an [`IconButton`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IconButtonState {
    /// Button accepts pointer and keyboard activation.
    #[default]
    Enabled,
    /// Button is visibly dimmed and ignores presses while keeping its hover hint.
    Disabled,
}

/// Builder for an icon-only button with a mandatory popup hint (tooltip).
///
/// Hit targets scale with `UiTypeScale::control_height()` (`>= 28pt`) and
/// tooltips render via [`nsh_base::tooltip`] in a non-activating floating
/// overlay (`beyond_root` on macOS) so hints never steal editor focus or clip
/// inside compact popups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IconButton {
    test_id: &'static str,
    glyph: &'static str,
    accessibility_label: &'static str,
    tooltip: &'static str,
    accessibility_hint: Option<&'static str>,
    state: IconButtonState,
    fill_height: bool,
    on_highlighted_surface: bool,
}

impl IconButton {
    /// Creates an icon-only button specification with mandatory `test_id`,
    /// visible `glyph`, screen-reader `accessibility_label`, and hover `tooltip`.
    ///
    /// # Panics
    ///
    /// Panics if `test_id`, `glyph`, `accessibility_label`, or `tooltip` is blank.
    #[must_use]
    pub fn new(
        test_id: &'static str,
        glyph: &'static str,
        accessibility_label: &'static str,
        tooltip: &'static str,
    ) -> Self {
        assert!(
            !test_id.trim().is_empty(),
            "IconButton test_id must not be blank"
        );
        assert!(
            !glyph.trim().is_empty(),
            "IconButton glyph must not be blank"
        );
        assert!(
            !accessibility_label.trim().is_empty(),
            "IconButton accessibility_label must not be blank"
        );
        assert!(
            !tooltip.trim().is_empty(),
            "IconButton tooltip must not be blank"
        );
        Self {
            test_id,
            glyph,
            accessibility_label,
            tooltip,
            accessibility_hint: None,
            state: IconButtonState::Enabled,
            fill_height: false,
            on_highlighted_surface: false,
        }
    }

    /// Sets an optional `VoiceOver` `accessibility_hint` explaining what activating
    /// the button does. When unset, falls back to the tooltip text.
    #[must_use]
    pub const fn accessibility_hint(mut self, hint: &'static str) -> Self {
        self.accessibility_hint = Some(hint);
        self
    }

    /// Sets whether the button is enabled or disabled.
    #[must_use]
    pub const fn state(mut self, state: IconButtonState) -> Self {
        self.state = state;
        self
    }

    /// Stretches the button vertically to fill its parent flex row while keeping
    /// a minimum height matching the button width and centering the glyph.
    #[must_use]
    pub const fn fill_height(mut self) -> Self {
        self.fill_height = true;
        self
    }

    /// Uses stronger hover/active fill tokens so hover feedback remains clearly
    /// visible when the button sits inside an already-highlighted row surface.
    #[must_use]
    pub const fn on_highlighted_surface(mut self) -> Self {
        self.on_highlighted_surface = true;
        self
    }

    /// Returns the required popup hint (tooltip) text configured for this button.
    #[must_use]
    pub const fn tooltip_text(self) -> &'static str {
        self.tooltip
    }

    /// Renders the icon button scaled by `font_size` with the given `on_press` handler.
    pub fn render(self, font_size: Signal<f32>, on_press: impl Fn() + 'static) -> impl IntoElement {
        self.render_with_width(font_size, UiTypeScale::control_height, on_press)
    }

    /// Renders the icon button scaled by `font_size` using `width_for_scale` as the
    /// button width (and minimum height when [`Self::fill_height`] is enabled).
    pub fn render_with_width(
        self,
        font_size: Signal<f32>,
        width_for_scale: impl Fn(UiTypeScale) -> f32 + Copy + 'static,
        on_press: impl Fn() + 'static,
    ) -> impl IntoElement {
        let tooltip_text = self.tooltip;
        let hint_text = self
            .accessibility_hint
            .filter(|hint| !hint.trim().is_empty())
            .unwrap_or(self.tooltip);
        let tooltip_test_id = format!("{}-tooltip", self.test_id);
        let glyph = self.glyph;
        let (hover_bg, active_bg) = if self.on_highlighted_surface {
            (HIGHLIGHTED_HOVER_BG, HIGHLIGHTED_ACTIVE_BG)
        } else {
            (HOVER_BG, ACTIVE_BG)
        };

        let btn = button()
            .test_id(self.test_id)
            .accessibility_label(self.accessibility_label)
            .accessibility_hint(hint_text)
            .disabled(self.state == IconButtonState::Disabled)
            .tooltip(
                tooltip()
                    .test_id(&tooltip_test_id)
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .border(px(1.0))
                    .border_color(move || theme().border)
                    .bg(move || theme().popover)
                    .child(
                        text(tooltip_text)
                            .text_size(move || px(type_scale(font_size).meta()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || theme().popover_foreground),
                    ),
            )
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .w(move || {
                let scale = type_scale(font_size);
                px(width_for_scale(scale).max(scale.control_height()))
            });

        let btn = if self.fill_height {
            btn.min_h(move || {
                let scale = type_scale(font_size);
                px(width_for_scale(scale).max(scale.control_height()))
            })
            .self_stretch()
        } else {
            btn.h(move || {
                let scale = type_scale(font_size);
                px(width_for_scale(scale).max(scale.control_height()))
            })
        };

        btn.rounded(px(6.0))
            .hover(move |s| s.bg(hover_bg))
            .active(move |s| s.bg(active_bg))
            .disabled_style(|s| s.opacity(0.4))
            .on_press(on_press)
            .child(
                text(glyph)
                    .text_size(move || px(type_scale(font_size).body()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ICON_FG),
            )
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::color::Hsla;

    use super::{
        ACTIVE_BG, HIGHLIGHTED_ACTIVE_BG, HIGHLIGHTED_HOVER_BG, HOVER_BG, ICON_FG, IconButton,
        IconButtonState,
    };

    fn channel_to_linear(channel: f64) -> f64 {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    }

    fn contrast(fg: Hsla, bg: Hsla) -> f64 {
        let fg_rgb = fg.to_rgb();
        let bg_rgb = bg.to_rgb();
        let l1 = 0.2126 * channel_to_linear(f64::from(fg_rgb.r))
            + 0.7152 * channel_to_linear(f64::from(fg_rgb.g))
            + 0.0722 * channel_to_linear(f64::from(fg_rgb.b));
        let l2 = 0.2126 * channel_to_linear(f64::from(bg_rgb.r))
            + 0.7152 * channel_to_linear(f64::from(bg_rgb.g))
            + 0.0722 * channel_to_linear(f64::from(bg_rgb.b));
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn icon_foreground_meets_wcag_aa_on_hover_and_active_surfaces() {
        assert_ne!(ICON_FG.light, ICON_FG.dark);
        assert_ne!(
            HIGHLIGHTED_HOVER_BG.light, HOVER_BG.light,
            "highlighted hover bg must stand out on top of row hover surface in Light"
        );
        assert_ne!(
            HIGHLIGHTED_HOVER_BG.dark, HOVER_BG.dark,
            "highlighted hover bg must stand out on top of row hover surface in Dark"
        );
        for (name, bg) in [
            ("hover", HOVER_BG),
            ("active", ACTIVE_BG),
            ("highlighted hover", HIGHLIGHTED_HOVER_BG),
            ("highlighted active", HIGHLIGHTED_ACTIVE_BG),
        ] {
            let light = contrast(ICON_FG.light, bg.light);
            let dark = contrast(ICON_FG.dark, bg.dark);
            assert!(
                light >= 4.5,
                "Light icon on {name} contrast {light:.2}:1 below 4.5:1"
            );
            assert!(
                dark >= 4.5,
                "Dark icon on {name} contrast {dark:.2}:1 below 4.5:1"
            );
        }
    }

    #[test]
    fn builder_stores_required_tooltip_and_optional_metadata() {
        let btn = IconButton::new("fix-panel-dismiss", "×", "Close", "Close")
            .accessibility_hint("Closes the panel without ignoring the suggestion")
            .state(IconButtonState::Disabled)
            .fill_height()
            .on_highlighted_surface();
        assert_eq!(
            btn.tooltip_text(),
            "Close",
            "expected tooltip text to be preserved"
        );
        assert_eq!(
            btn.state,
            IconButtonState::Disabled,
            "expected disabled state to be preserved"
        );
        assert!(btn.fill_height, "expected fill_height to be preserved");
        assert!(
            btn.on_highlighted_surface,
            "expected on_highlighted_surface to be preserved"
        );
    }

    #[test]
    #[should_panic(expected = "IconButton tooltip must not be blank")]
    fn rejects_blank_tooltip() {
        let _ = IconButton::new("test-btn", "×", "Close", "   ");
    }

    #[test]
    #[should_panic(expected = "IconButton test_id must not be blank")]
    fn rejects_blank_test_id() {
        let _ = IconButton::new("", "×", "Close", "Close");
    }

    #[test]
    #[should_panic(expected = "IconButton glyph must not be blank")]
    fn rejects_blank_glyph() {
        let _ = IconButton::new("test-btn", " ", "Close", "Close");
    }

    #[test]
    #[should_panic(expected = "IconButton accessibility_label must not be blank")]
    fn rejects_blank_accessibility_label() {
        let _ = IconButton::new("test-btn", "×", "", "Close");
    }
}
