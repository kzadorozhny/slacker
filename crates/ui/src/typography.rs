//! Shared proportional typography scale for native `slacker-ui` views.
//!
//! Ratios follow GPUI's `rems` UI hierarchy (`1.25`, `1.0`, `0.875`, `0.75`, `0.625`)
//! derived from a single base font size defaulting to `16.0pt`.

use nsh_core::element::Signal;

/// Default native `slacker-ui` base font size in points.
pub const DEFAULT_UI_FONT_SIZE: f32 = 16.0;
/// Minimum allowed native `slacker-ui` base font size in points.
pub const MIN_UI_FONT_SIZE: f32 = 12.0;
/// Maximum allowed native `slacker-ui` base font size in points.
pub const MAX_UI_FONT_SIZE: f32 = 24.0;
/// Increment in points for stepping native `slacker-ui` font size up or down.
pub const UI_FONT_SIZE_STEP: f32 = 2.0;

/// Proportional font-size hierarchy for native `slacker-ui` views.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiTypeScale {
    base: f32,
}

impl UiTypeScale {
    /// Builds a typography scale from `base` in points.
    pub const fn new(base: f32) -> Self {
        Self { base }
    }

    /// Returns the base font size in points used to derive every role.
    pub const fn base(self) -> f32 {
        self.base
    }

    /// Primary window or section title (`1.25 rem` = 20pt at 16pt default).
    pub fn title(self) -> f32 {
        self.base * 1.25
    }

    /// Panel heading and brand title (`1.0 rem` = 16pt at 16pt default).
    pub fn heading(self) -> f32 {
        self.base
    }

    /// Primary body text and interactive labels (`0.875 rem` = 14pt at 16pt default).
    pub fn body(self) -> f32 {
        self.base * 0.875
    }

    /// Secondary descriptions, subtitles, and field labels (`0.75 rem` = 12pt at 16pt default).
    pub fn secondary(self) -> f32 {
        self.base * 0.75
    }

    /// Compact badges, footer hints, and metadata (`0.625 rem` = 10pt at 16pt default).
    pub fn meta(self) -> f32 {
        self.base * 0.625
    }

    /// Minimum action button height scaled so labels stay unclipped across font sizes.
    pub fn control_height(self) -> f32 {
        (self.secondary() * 2.0).max(28.0)
    }
}

impl Default for UiTypeScale {
    fn default() -> Self {
        Self::new(DEFAULT_UI_FONT_SIZE)
    }
}

/// Reads the current reactive [`UiTypeScale`] from `font_size`.
pub(crate) fn type_scale(font_size: Signal<f32>) -> UiTypeScale {
    UiTypeScale::new(font_size.get())
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_UI_FONT_SIZE, MAX_UI_FONT_SIZE, MIN_UI_FONT_SIZE, UI_FONT_SIZE_STEP, UiTypeScale,
    };

    fn assert_pt(actual: f32, expected: f32, label: &str) {
        assert!(
            (actual - expected).abs() < f32::EPSILON,
            "{label}: expected {expected}pt, got {actual}pt"
        );
    }

    #[test]
    fn ui_type_scale_matches_proportional_ratios() {
        let default = UiTypeScale::default();
        assert_pt(default.base(), DEFAULT_UI_FONT_SIZE, "default base");
        assert_pt(default.title(), 20.0, "default title");
        assert_pt(default.heading(), 16.0, "default heading");
        assert_pt(default.body(), 14.0, "default body");
        assert_pt(default.secondary(), 12.0, "default secondary");
        assert_pt(default.meta(), 10.0, "default meta");
        assert_pt(default.control_height(), 28.0, "default control_height");

        let min = UiTypeScale::new(MIN_UI_FONT_SIZE);
        assert_pt(min.title(), 15.0, "min title");
        assert_pt(min.heading(), 12.0, "min heading");
        assert_pt(min.body(), 10.5, "min body");
        assert_pt(min.secondary(), 9.0, "min secondary");
        assert_pt(min.meta(), 7.5, "min meta");
        assert_pt(min.control_height(), 28.0, "min control_height");

        let max = UiTypeScale::new(MAX_UI_FONT_SIZE);
        assert_pt(max.title(), 30.0, "max title");
        assert_pt(max.heading(), 24.0, "max heading");
        assert_pt(max.body(), 21.0, "max body");
        assert_pt(max.secondary(), 18.0, "max secondary");
        assert_pt(max.meta(), 15.0, "max meta");
        assert_pt(max.control_height(), 36.0, "max control_height");

        const {
            assert!(
                MIN_UI_FONT_SIZE < DEFAULT_UI_FONT_SIZE && DEFAULT_UI_FONT_SIZE < MAX_UI_FONT_SIZE,
                "default UI font size must sit strictly inside [MIN, MAX]"
            );
            assert!(
                UI_FONT_SIZE_STEP > 0.0,
                "UI font size step must be positive"
            );
        }
    }
}
