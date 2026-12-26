//! Visible-frame clipping (`AXScrollArea` / `AXWindow`) and CoreGraphics-to-AppKit
//! coordinate conversion.

use objc2::MainThreadMarker;
use objc2_application_services::AXUIElement;
use objc2_core_foundation::CFRetained;
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::ax::element::{element_frame, parent, text_attr};
use crate::ax::workspace::primary_screen_height;

/// Maximum ancestors walked when clipping an element's visible frame.
const MAX_CLIP_DEPTH: usize = 32;

/// Axis-aligned rectangle in either CoreGraphics (top-left origin) or `AppKit`
/// (bottom-left origin) screen coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rect {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

impl Rect {
    /// Builds a validated rectangle from CoreGraphics values, returning `None` for
    /// non-finite coordinates or non-positive dimensions.
    pub(crate) fn from_cg(x: f64, y: f64, width: f64, height: f64) -> Option<Self> {
        let valid = x.is_finite()
            && y.is_finite()
            && width.is_finite()
            && height.is_finite()
            && width > 0.0
            && height > 0.0;
        valid.then_some(Self {
            x,
            y,
            width,
            height,
        })
    }

    /// Builds a validated rectangle from an `AppKit` `NSRect`.
    pub(crate) fn from_ns_rect(rect: NSRect) -> Option<Self> {
        Self::from_cg(
            rect.origin.x,
            rect.origin.y,
            rect.size.width,
            rect.size.height,
        )
    }

    /// Returns the horizontal right edge (`x + width`).
    pub(crate) fn right(self) -> f64 {
        self.x + self.width
    }

    /// Returns the vertical far edge (`y + height`).
    pub(crate) fn top(self) -> f64 {
        self.y + self.height
    }

    /// Returns the smallest rectangle containing both `self` and `other`.
    pub(crate) fn union(self, other: Self) -> Self {
        let left = self.x.min(other.x);
        let bottom = self.y.min(other.y);
        let right = self.right().max(other.right());
        let top = self.top().max(other.top());
        Self {
            x: left,
            y: bottom,
            width: right - left,
            height: top - bottom,
        }
    }

    /// Intersects `self` with `other`, returning `None` if they do not overlap.
    pub(crate) fn intersect(self, other: Self) -> Option<Self> {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        Self::from_cg(left, top, right - left, bottom - top)
    }

    /// Converts a CoreGraphics top-left rect to `AppKit` bottom-left screen coordinates
    /// relative to the primary screen height.
    pub(crate) fn to_appkit(self, primary_screen_height: f64) -> Self {
        Self {
            x: self.x,
            y: primary_screen_height - (self.y + self.height),
            width: self.width,
            height: self.height,
        }
    }

    /// Converts this rect into an `AppKit` `NSRect`.
    pub(crate) fn to_ns_rect(self) -> NSRect {
        NSRect::new(
            NSPoint::new(self.x, self.y),
            NSSize::new(self.width, self.height),
        )
    }
}

/// Clips `element_rect` against each enclosing `AXScrollArea` and `AXWindow` ancestor.
///
/// Each tuple is `(role, frame)`. Stops walking at the first `AXWindow`. Returns `None`
/// if clipping leaves no visible area.
pub(crate) fn clip_to_ancestors(element_rect: Rect, ancestors: &[(&str, Rect)]) -> Option<Rect> {
    let mut visible = element_rect;
    for &(role, frame) in ancestors {
        if matches!(role, "AXScrollArea" | "AXWindow") {
            visible = visible.intersect(frame)?;
        }
        if role == "AXWindow" {
            break;
        }
    }
    Some(visible)
}

/// Returns the nearest enclosing `AXScrollArea` and `AXWindow` ancestors of `element`.
pub(crate) fn enclosing_clip_elements(
    element: &AXUIElement,
) -> (
    Option<CFRetained<AXUIElement>>,
    Option<CFRetained<AXUIElement>>,
) {
    let mut scroll_area = None;
    let mut window = None;
    let mut current = parent(element);
    for _ in 0..MAX_CLIP_DEPTH {
        let Some(node) = current else {
            break;
        };
        let role = text_attr(&node, "AXRole").unwrap_or_default();
        if role == "AXScrollArea" && scroll_area.is_none() {
            scroll_area = Some(node.clone());
        } else if role == "AXWindow" {
            window = Some(node);
            break;
        } else if role == "AXApplication" {
            break;
        }
        current = parent(&node);
    }
    (scroll_area, window)
}

/// Computes `element`'s visible frame clipped to enclosing `AXScrollArea`/`AXWindow`
/// ancestors in CoreGraphics screen coordinates.
pub(crate) fn visible_frame_cg(element: &AXUIElement) -> Option<Rect> {
    let element_rect = element_frame(element)?;
    let mut clips = Vec::new();
    let mut current = parent(element);
    for _ in 0..MAX_CLIP_DEPTH {
        let Some(node) = current else {
            break;
        };
        let role = text_attr(&node, "AXRole").unwrap_or_default();
        let stop = role == "AXWindow" || role == "AXApplication";
        if matches!(role.as_str(), "AXScrollArea" | "AXWindow")
            && let Some(frame) = element_frame(&node)
        {
            clips.push((role, frame));
        }
        if stop {
            break;
        }
        current = parent(&node);
    }
    let clip_refs: Vec<(&str, Rect)> = clips.iter().map(|(r, f)| (r.as_str(), *f)).collect();
    clip_to_ancestors(element_rect, &clip_refs)
}

/// Computes `element`'s visible frame clipped to enclosing `AXScrollArea`/`AXWindow`
/// ancestors in `AppKit` bottom-left screen coordinates.
pub(crate) fn visible_frame_appkit(element: &AXUIElement, mtm: MainThreadMarker) -> Option<NSRect> {
    let primary_height = primary_screen_height(mtm)?;
    visible_frame_cg(element).map(|rect| rect.to_appkit(primary_height).to_ns_rect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_cg_rects_to_appkit_on_primary_and_secondary_displays() {
        let primary_height = 900.0;

        let on_primary = Rect::from_cg(100.0, 50.0, 200.0, 40.0).expect("valid rect");
        assert_eq!(
            on_primary.to_appkit(primary_height),
            Rect {
                x: 100.0,
                y: 810.0,
                width: 200.0,
                height: 40.0,
            }
        );

        let above_primary = Rect::from_cg(20.0, -850.0, 300.0, 40.0).expect("valid rect");
        assert_eq!(
            above_primary.to_appkit(primary_height),
            Rect {
                x: 20.0,
                y: 1710.0,
                width: 300.0,
                height: 40.0,
            }
        );

        let below_primary = Rect::from_cg(20.0, 950.0, 300.0, 40.0).expect("valid rect");
        assert_eq!(
            below_primary.to_appkit(primary_height),
            Rect {
                x: 20.0,
                y: -90.0,
                width: 300.0,
                height: 40.0,
            }
        );
    }

    #[test]
    fn clips_to_scroll_area_and_window_and_drops_offscreen_elements() {
        let field = Rect::from_cg(100.0, 100.0, 300.0, 80.0).expect("valid field");
        let scroll = Rect::from_cg(120.0, 80.0, 200.0, 70.0).expect("valid scroll");
        let window = Rect::from_cg(0.0, 0.0, 280.0, 600.0).expect("valid window");
        let ignored = Rect::from_cg(500.0, 500.0, 10.0, 10.0).expect("valid ignored");
        let outer = Rect::from_cg(0.0, 0.0, 50.0, 50.0).expect("valid outer");

        let clipped = clip_to_ancestors(
            field,
            &[
                ("AXGroup", ignored),
                ("AXScrollArea", scroll),
                ("AXWindow", window),
                ("AXScrollArea", outer),
            ],
        );
        assert_eq!(
            clipped,
            Some(Rect {
                x: 120.0,
                y: 100.0,
                width: 160.0,
                height: 50.0,
            })
        );

        let offscreen = Rect::from_cg(500.0, 500.0, 100.0, 20.0).expect("valid field");
        assert_eq!(
            clip_to_ancestors(offscreen, &[("AXScrollArea", scroll)]),
            None
        );
    }

    #[test]
    fn rejects_empty_or_non_finite_rects() {
        assert_eq!(Rect::from_cg(0.0, 0.0, 0.0, 10.0), None);
        assert_eq!(Rect::from_cg(0.0, 0.0, 10.0, -1.0), None);
        assert_eq!(Rect::from_cg(f64::NAN, 0.0, 10.0, 10.0), None);
    }
}
