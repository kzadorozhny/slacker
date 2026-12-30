//! Shared visual styling tokens and pure display geometry for the click-through
//! active-editor underline overlay (ADR 0009).
//!
//! Kept free of `AppKit` and Accessibility dependencies so both the live
//! `NSPanel` overlay and headless Storybook previews render identical underlines
//! and popup placement rules.

/// Thickness of rendered underline strokes in points.
pub const UNDERLINE_HEIGHT: f64 = 2.0;
/// Corner radius applied to underline bars so ends look smooth without extra chrome.
pub const UNDERLINE_CORNER_RADIUS: f64 = 1.0;
/// Subtle coral-red spelling underline tint in sRGB `(r, g, b, a)` normalized to `0.0..=1.0`.
pub const UNDERLINE_SPELLING_RGBA: (f64, f64, f64, f64) = (0.90, 0.25, 0.22, 0.88);
/// Packed `0xRRGGBBAA` sRGB color matching [`UNDERLINE_SPELLING_RGBA`] for NSH styling.
pub const UNDERLINE_SPELLING_RGBA_HEX: u32 = 0xE640_38E0;
/// Blue grammar and mechanics underline tint in sRGB `(r, g, b, a)` normalized to `0.0..=1.0`.
pub const UNDERLINE_GRAMMAR_RGBA: (f64, f64, f64, f64) = (0.15, 0.45, 0.92, 0.88);
/// Packed `0xRRGGBBAA` sRGB color matching [`UNDERLINE_GRAMMAR_RGBA`] for NSH styling.
pub const UNDERLINE_GRAMMAR_RGBA_HEX: u32 = 0x2673_EBE0;
/// Green clarity and style underline tint in sRGB `(r, g, b, a)` normalized to `0.0..=1.0`.
pub const UNDERLINE_CLARITY_RGBA: (f64, f64, f64, f64) = (0.11, 0.60, 0.33, 0.88);
/// Packed `0xRRGGBBAA` sRGB color matching [`UNDERLINE_CLARITY_RGBA`] for NSH styling.
pub const UNDERLINE_CLARITY_RGBA_HEX: u32 = 0x1C99_54E0;
/// Default underline tint alias matching [`UNDERLINE_SPELLING_RGBA`].
pub const UNDERLINE_RGBA: (f64, f64, f64, f64) = UNDERLINE_SPELLING_RGBA;
/// Default packed underline color alias matching [`UNDERLINE_SPELLING_RGBA_HEX`].
pub const UNDERLINE_RGBA_HEX: u32 = UNDERLINE_SPELLING_RGBA_HEX;
/// Synthetic underline width in points centered on a zero-length insertion span.
pub const INSERTION_INDICATOR_WIDTH: f64 = 6.0;
/// Gap in points between an underlined span anchor and an anchored suggestion popup.
pub const POPUP_ANCHOR_GAP: f64 = 8.0;
/// Minimum inset in points from viewport edges when positioning a suggestion popup.
pub const POPUP_SCREEN_MARGIN: f64 = 8.0;

/// Correction category controlling the color-coded underline bar tint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UnderlineCategory {
    /// Spelling mistakes, typos, word-boundary errors, malapropisms, and eggcorns (coral-red).
    #[default]
    Spelling,
    /// Grammar, agreement, punctuation, capitalization, formatting, and usage (blue).
    Grammar,
    /// Style, readability, redundancy, repetition, word choice, and rewrites (green).
    Clarity,
}

impl UnderlineCategory {
    /// All correction categories in display order.
    pub const ALL: [Self; 3] = [Self::Spelling, Self::Grammar, Self::Clarity];

    /// Normalized sRGB `(r, g, b, a)` tint for this category.
    pub const fn rgba(self) -> (f64, f64, f64, f64) {
        match self {
            Self::Spelling => UNDERLINE_SPELLING_RGBA,
            Self::Grammar => UNDERLINE_GRAMMAR_RGBA,
            Self::Clarity => UNDERLINE_CLARITY_RGBA,
        }
    }

    /// Packed `0xRRGGBBAA` sRGB tint matching [`Self::rgba`] for NSH styling.
    pub const fn rgba_hex(self) -> u32 {
        match self {
            Self::Spelling => UNDERLINE_SPELLING_RGBA_HEX,
            Self::Grammar => UNDERLINE_GRAMMAR_RGBA_HEX,
            Self::Clarity => UNDERLINE_CLARITY_RGBA_HEX,
        }
    }

    /// Human-readable label for this correction category.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Spelling => "Spelling",
            Self::Grammar => "Grammar",
            Self::Clarity => "Clarity",
        }
    }
}

/// Whether an underline covers a non-empty text range or a zero-length insertion point.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnderlineSpanKind {
    /// Underlines a replaced or deleted text span.
    Range,
    /// Synthetic indicator centered under a zero-length insertion point.
    Insertion,
}

/// Pure axis-aligned rectangle in points (origin convention depends on the caller).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayRect {
    /// Horizontal origin in points.
    pub x: f64,
    /// Vertical origin in points.
    pub y: f64,
    /// Width in points.
    pub width: f64,
    /// Height in points.
    pub height: f64,
}

impl OverlayRect {
    /// Constructs a rectangle from origin coordinates and dimensions in points.
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Constructs a validated rectangle, returning `None` for non-finite coordinates
    /// or non-positive dimensions.
    pub fn from_bounds(x: f64, y: f64, width: f64, height: f64) -> Option<Self> {
        let valid = x.is_finite()
            && y.is_finite()
            && width.is_finite()
            && height.is_finite()
            && width > 0.0
            && height > 0.0;
        valid.then_some(Self::new(x, y, width, height))
    }

    /// Returns the horizontal right edge (`x + width`).
    pub const fn right(self) -> f64 {
        self.x + self.width
    }

    /// Returns the far vertical edge (`y + height`).
    pub const fn top(self) -> f64 {
        self.y + self.height
    }

    /// Returns the smallest rectangle containing both `self` and `other`.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        let left = self.x.min(other.x);
        let y_min = self.y.min(other.y);
        let right = self.right().max(other.right());
        let y_max = self.top().max(other.top());
        Self::new(left, y_min, right - left, y_max - y_min)
    }

    /// Intersects `self` with `other`, returning `None` if they do not overlap.
    pub fn intersect(self, other: Self) -> Option<Self> {
        let left = self.x.max(other.x);
        let y_min = self.y.max(other.y);
        let right = self.right().min(other.right());
        let y_max = self.top().min(other.top());
        Self::from_bounds(left, y_min, right - left, y_max - y_min)
    }
}

/// Pure display description of one rendered underline segment.
#[derive(Clone, Debug, PartialEq)]
pub struct UnderlineSegment {
    /// Index into the active snapshot's suggestions list.
    pub span_index: usize,
    /// Full clipped span rect in the host coordinate space.
    pub screen_rect: OverlayRect,
    /// Underline bar rect clamped inside the visible field frame.
    pub draw_rect: OverlayRect,
    /// Whether this segment covers a range edit or an insertion point.
    pub kind: UnderlineSpanKind,
    /// Correction category selecting the coral-red, blue, or green underline bar tint.
    pub category: UnderlineCategory,
}

/// Vertical placement chosen for a suggestion popup relative to its anchor span.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PopupPlacement {
    /// Popup opens below the underlined span when space above is insufficient.
    Below,
    /// Popup opens above the underlined span by default.
    Above,
}

/// Positions a popup of `panel_size` relative to `anchor` in top-down viewport
/// coordinates (`y = 0` at the top edge, increasing downward).
///
/// Prefers placing the popup above `anchor` separated by [`POPUP_ANCHOR_GAP`],
/// flipping below when there is insufficient vertical room above, and clamping
/// both axes inside `viewport` inset by [`POPUP_SCREEN_MARGIN`].
pub fn position_popup_top_down(
    anchor: OverlayRect,
    panel_size: (f64, f64),
    viewport: OverlayRect,
) -> (OverlayRect, PopupPlacement) {
    let width = panel_size.0.max(0.0);
    let height = panel_size.1.max(0.0);

    let min_x = viewport.x + POPUP_SCREEN_MARGIN;
    let max_x = viewport.right() - POPUP_SCREEN_MARGIN - width;
    let x = clamp_axis(anchor.x, min_x, max_x, viewport.x);

    let min_y = viewport.y + POPUP_SCREEN_MARGIN;
    let max_y = viewport.top() - POPUP_SCREEN_MARGIN - height;

    let below_y = anchor.top() + POPUP_ANCHOR_GAP;
    let above_y = anchor.y - POPUP_ANCHOR_GAP - height;

    let space_below = (viewport.top() - POPUP_SCREEN_MARGIN - below_y).max(0.0);
    let space_above = (anchor.y - POPUP_ANCHOR_GAP - min_y).max(0.0);

    let (preferred_y, placement) = if above_y >= min_y {
        (above_y, PopupPlacement::Above)
    } else if below_y <= max_y || space_below > space_above {
        (below_y, PopupPlacement::Below)
    } else {
        (above_y, PopupPlacement::Above)
    };

    let y = clamp_axis(preferred_y, min_y, max_y, viewport.y);
    (OverlayRect::new(x, y, width, height), placement)
}

fn clamp_axis(value: f64, min: f64, max: f64, fallback_origin: f64) -> f64 {
    if min <= max {
        value.clamp(min, max)
    } else {
        fallback_origin
    }
}

#[cfg(test)]
mod tests {
    use super::{
        OverlayRect, POPUP_ANCHOR_GAP, POPUP_SCREEN_MARGIN, PopupPlacement, UNDERLINE_RGBA,
        UNDERLINE_RGBA_HEX, UnderlineCategory, position_popup_top_down,
    };

    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "normalized 0.0..=1.0 sRGB channels round cleanly into u8"
    )]
    fn channel_u8(value: f64) -> u8 {
        (value.clamp(0.0, 1.0) * 255.0).round() as u8
    }

    fn srgb_to_linear(channel: f64) -> f64 {
        let clamped = channel.clamp(0.0, 1.0);
        if clamped <= 0.040_45 {
            clamped / 12.92
        } else {
            ((clamped + 0.055) / 1.055).powf(2.4)
        }
    }

    fn composite_luminance(fg: (f64, f64, f64, f64), bg: (f64, f64, f64)) -> f64 {
        let a = fg.3.clamp(0.0, 1.0);
        let r = fg.0 * a + bg.0 * (1.0 - a);
        let g = fg.1 * a + bg.1 * (1.0 - a);
        let b = fg.2 * a + bg.2 * (1.0 - a);
        0.2126 * srgb_to_linear(r) + 0.7152 * srgb_to_linear(g) + 0.0722 * srgb_to_linear(b)
    }

    fn contrast_on(fg: (f64, f64, f64, f64), bg: (f64, f64, f64)) -> f64 {
        let l1 = composite_luminance(fg, bg);
        let l2 = 0.2126 * srgb_to_linear(bg.0)
            + 0.7152 * srgb_to_linear(bg.1)
            + 0.0722 * srgb_to_linear(bg.2);
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn underline_hex_matches_normalized_srgb_tuple() {
        let (r, g, b, a) = UNDERLINE_RGBA;
        let packed =
            u32::from_be_bytes([channel_u8(r), channel_u8(g), channel_u8(b), channel_u8(a)]);
        assert_eq!(
            UNDERLINE_RGBA_HEX, packed,
            "UNDERLINE_RGBA_HEX should match UNDERLINE_RGBA channels"
        );

        for category in UnderlineCategory::ALL {
            let (r, g, b, a) = category.rgba();
            let expected =
                u32::from_be_bytes([channel_u8(r), channel_u8(g), channel_u8(b), channel_u8(a)]);
            assert_eq!(
                category.rgba_hex(),
                expected,
                "{category:?}: rgba_hex() must match normalized rgba() channels"
            );
            assert!(
                !category.label().is_empty(),
                "{category:?}: label must not be empty"
            );
        }
    }

    #[test]
    fn underline_categories_meet_wcag_aa_non_text_contrast() {
        let light_surface = (1.0, 1.0, 1.0);
        let dark_surface = (
            f64::from(0x1E) / 255.0,
            f64::from(0x1E) / 255.0,
            f64::from(0x1E) / 255.0,
        );
        for category in UnderlineCategory::ALL {
            let light = contrast_on(category.rgba(), light_surface);
            let dark = contrast_on(category.rgba(), dark_surface);
            assert!(
                light >= 3.0,
                "{category:?}: Light contrast {light:.2}:1 below 3.0:1"
            );
            assert!(
                dark >= 3.0,
                "{category:?}: Dark contrast {dark:.2}:1 below 3.0:1"
            );
        }
    }

    #[test]
    fn overlay_rect_validates_unions_and_intersects() {
        let a = OverlayRect::from_bounds(10.0, 20.0, 40.0, 16.0).expect("valid rect a");
        let b = OverlayRect::from_bounds(30.0, 24.0, 40.0, 16.0).expect("valid rect b");

        assert_eq!(a.union(b), OverlayRect::new(10.0, 20.0, 60.0, 20.0));
        assert_eq!(
            a.intersect(b),
            Some(OverlayRect::new(30.0, 24.0, 20.0, 12.0))
        );
        assert_eq!(
            a.intersect(OverlayRect::new(100.0, 100.0, 10.0, 10.0)),
            None
        );
        assert_eq!(OverlayRect::from_bounds(0.0, 0.0, 0.0, 10.0), None);
        assert_eq!(OverlayRect::from_bounds(f64::NAN, 0.0, 10.0, 10.0), None);
    }

    #[test]
    fn positions_popup_above_flips_below_and_clamps_to_viewport() {
        let vp = OverlayRect::new(0.0, 0.0, 620.0, 440.0);

        // Plenty of room above: opens above separated by POPUP_ANCHOR_GAP.
        let bottom_anchor = OverlayRect::new(360.0, 380.0, 80.0, 20.0);
        let (above, placement) = position_popup_top_down(bottom_anchor, (420.0, 190.0), vp);
        assert_eq!(placement, PopupPlacement::Above);
        assert!(
            above.right() <= vp.right() - POPUP_SCREEN_MARGIN,
            "expected right edge clamped inside viewport: {above:?}"
        );
        assert!((above.top() - (bottom_anchor.y - POPUP_ANCHOR_GAP)).abs() < f64::EPSILON);

        // Near top edge: flips below separated by POPUP_ANCHOR_GAP.
        let top_anchor = OverlayRect::new(40.0, 60.0, 80.0, 20.0);
        let (below, placement) = position_popup_top_down(top_anchor, (420.0, 190.0), vp);
        assert_eq!(placement, PopupPlacement::Below);
        assert!((below.x - 40.0).abs() < f64::EPSILON);
        assert!((below.y - (top_anchor.top() + POPUP_ANCHOR_GAP)).abs() < f64::EPSILON);

        // Off-left anchor clamps to left margin.
        let left_anchor = OverlayRect::new(-20.0, 380.0, 40.0, 20.0);
        let (clamped_left, _) = position_popup_top_down(left_anchor, (420.0, 190.0), vp);
        assert!((clamped_left.x - POPUP_SCREEN_MARGIN).abs() < f64::EPSILON);

        // Degenerate viewport smaller than panel falls back to viewport origin.
        let tiny = OverlayRect::new(10.0, 20.0, 200.0, 100.0);
        let (fallback, _) = position_popup_top_down(top_anchor, (420.0, 190.0), tiny);
        assert!((fallback.x - tiny.x).abs() < f64::EPSILON);
        assert!((fallback.y - tiny.y).abs() < f64::EPSILON);
    }

    #[test]
    fn anchors_below_and_above_underlined_span_not_enclosing_field() {
        let canvas = OverlayRect::new(0.0, 32.0, 620.0, 408.0);
        let panel_size = (260.0, 124.0);

        // Top field (y=44..116) with an underlined span on line 1 (x=96, y=57, h=22 -> bottom=79).
        let top_field = OverlayRect::new(16.0, 44.0, 588.0, 72.0);
        let top_span = OverlayRect::new(96.0, 57.0, 26.0, 22.0);
        let (below, placement) = position_popup_top_down(top_span, panel_size, canvas);
        assert_eq!(placement, PopupPlacement::Below);
        assert!((below.x - top_span.x).abs() < f64::EPSILON);
        assert!((below.y - (top_span.top() + POPUP_ANCHOR_GAP)).abs() < f64::EPSILON);
        assert!(
            below.y < top_field.top(),
            "popup should anchor directly below the span ({}), not below the enclosing field ({})",
            top_span.top(),
            top_field.top()
        );

        // Bottom field (y=352..428) with an underlined span on line 1 (x=115, y=365, h=22).
        let bottom_span = OverlayRect::new(115.0, 365.0, 26.0, 22.0);
        let (above, placement) = position_popup_top_down(bottom_span, panel_size, canvas);
        assert_eq!(placement, PopupPlacement::Above);
        assert!((above.x - bottom_span.x).abs() < f64::EPSILON);
        assert!((above.top() - (bottom_span.y - POPUP_ANCHOR_GAP)).abs() < f64::EPSILON);
    }
}
