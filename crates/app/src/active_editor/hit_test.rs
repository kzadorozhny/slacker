//! Pure, testable hit-testing for rendered active-editor underline segments.
//!
//! Operates strictly on screen-space `AppKit` rectangles so hovering or clicking
//! an underline never steals target app focus and never requires Input Monitoring
//! (ADR 0009). Explicitly provides no floating field button or badge geometry.

use slacker_ui::UnderlineSegment;

use crate::active_editor::overlay::{from_overlay_rect, from_underline_span_kind};
use crate::ax::{Rect, SpanKind};

/// Horizontal hit padding (in points) added around each underline span rect.
pub(crate) const HIT_PADDING_X: f64 = 2.0;
/// Vertical hit padding (in points) added around each underline span rect so the
/// 2 pt underline bar and the text glyphs immediately above it are easy to target.
pub(crate) const HIT_PADDING_Y: f64 = 3.0;

/// Describes a resolved hover or click hit on a rendered underline segment.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UnderlineHit {
    pub(crate) field_id: u64,
    pub(crate) span_index: usize,
    /// Unpadded union of the span's text rect and underline draw rect, used to
    /// anchor the suggestion popup directly beside the interacted span.
    pub(crate) anchor_rect: Rect,
    pub(crate) kind: SpanKind,
}

/// Transition emitted by [`HitTestState`] in response to pointer movement,
/// mouse-down events, or overlay teardown.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HitTestEvent {
    HoverChanged(Option<UnderlineHit>),
    Clicked(UnderlineHit),
    RightClicked(UnderlineHit),
}

/// Returns the unpadded anchor rect covering both the underlined span and its bar.
pub(crate) fn segment_anchor_rect(segment: &UnderlineSegment) -> Rect {
    from_overlay_rect(segment.screen_rect).union(from_overlay_rect(segment.draw_rect))
}

/// Expands a segment's anchor rect by hit slop padding and clips it to `visible_frame`.
pub(crate) fn expand_hit_rect(segment: &UnderlineSegment, visible_frame: Rect) -> Option<Rect> {
    let base = segment_anchor_rect(segment);
    let expanded = Rect::from_cg(
        base.x - HIT_PADDING_X,
        base.y - HIT_PADDING_Y,
        base.width + HIT_PADDING_X * 2.0,
        base.height + HIT_PADDING_Y * 2.0,
    )?;
    expanded.intersect(visible_frame)
}

fn rect_contains_inclusive(rect: Rect, x: f64, y: f64) -> bool {
    x >= rect.x && x <= rect.right() && y >= rect.y && y <= rect.top()
}

fn center_distance_sq(rect: Rect, x: f64, y: f64) -> f64 {
    let dx = (rect.x + rect.width * 0.5) - x;
    let dy = (rect.y + rect.height * 0.5) - y;
    dx * dx + dy * dy
}

/// Hit-tests `AppKit` screen point `(x, y)` against active underline segments.
///
/// Prefers exact containment inside the unpadded span/underline rect, then the
/// nearest segment center, and finally the lowest `span_index` for determinism.
pub(crate) fn hit_test_segments(
    segments: &[UnderlineSegment],
    visible_frame: Rect,
    field_id: u64,
    x: f64,
    y: f64,
) -> Option<UnderlineHit> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }

    let mut best: Option<(bool, f64, usize, &UnderlineSegment, Rect)> = None;
    for segment in segments {
        let Some(hit_rect) = expand_hit_rect(segment, visible_frame) else {
            continue;
        };
        if !rect_contains_inclusive(hit_rect, x, y) {
            continue;
        }
        let anchor_rect = segment_anchor_rect(segment);
        let is_exact = rect_contains_inclusive(anchor_rect, x, y);
        let dist_sq = center_distance_sq(anchor_rect, x, y);
        let candidate_wins = match &best {
            None => true,
            Some((best_exact, best_dist, best_index, _, _)) => {
                (is_exact && !*best_exact)
                    || (is_exact == *best_exact
                        && (dist_sq < *best_dist
                            || ((dist_sq - *best_dist).abs() < f64::EPSILON
                                && segment.span_index < *best_index)))
            }
        };
        if candidate_wins {
            best = Some((is_exact, dist_sq, segment.span_index, segment, anchor_rect));
        }
    }

    best.map(|(_, _, _, segment, anchor_rect)| UnderlineHit {
        field_id,
        span_index: segment.span_index,
        anchor_rect,
        kind: from_underline_span_kind(segment.kind),
    })
}

/// Pure hover/click transition tracker for active underline segments.
#[derive(Clone, Debug, Default)]
pub(crate) struct HitTestState {
    hovered: Option<UnderlineHit>,
}

impl HitTestState {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "used by unit tests; production uses Default")
    )]
    pub(crate) fn new() -> Self {
        Self { hovered: None }
    }

    pub(crate) fn hovered(&self) -> Option<&UnderlineHit> {
        self.hovered.as_ref()
    }

    /// Processes a pointer-move event and emits [`HitTestEvent::HoverChanged`] only
    /// when the hovered span identity (`(field_id, span_index)`) changes.
    pub(crate) fn on_mouse_moved(
        &mut self,
        segments: &[UnderlineSegment],
        visible_frame: Option<Rect>,
        field_id: Option<u64>,
        x: f64,
        y: f64,
    ) -> Option<HitTestEvent> {
        let next = match (visible_frame, field_id) {
            (Some(frame), Some(id)) => hit_test_segments(segments, frame, id, x, y),
            _ => None,
        };
        let same_target = matches!(
            (&self.hovered, &next),
            (Some(prev), Some(curr))
                if prev.field_id == curr.field_id && prev.span_index == curr.span_index
        ) || (self.hovered.is_none() && next.is_none());

        self.hovered.clone_from(&next);
        if same_target {
            None
        } else {
            Some(HitTestEvent::HoverChanged(next))
        }
    }

    /// Processes a left mouse-down event and emits [`HitTestEvent::Clicked`] when
    /// the click hits an active underline. Misses return `None` so clicks pass
    /// straight through to the target app.
    pub(crate) fn on_mouse_down(
        &mut self,
        segments: &[UnderlineSegment],
        visible_frame: Option<Rect>,
        field_id: Option<u64>,
        x: f64,
        y: f64,
    ) -> Option<HitTestEvent> {
        let hit = hit_test_segments(segments, visible_frame?, field_id?, x, y)?;
        self.hovered = Some(hit.clone());
        Some(HitTestEvent::Clicked(hit))
    }

    /// Processes a right mouse-down event and emits [`HitTestEvent::RightClicked`]
    /// when the click hits an active underline. Misses return `None` so right-clicks
    /// pass straight through to the target app unmodified.
    pub(crate) fn on_right_mouse_down(
        &mut self,
        segments: &[UnderlineSegment],
        visible_frame: Option<Rect>,
        field_id: Option<u64>,
        x: f64,
        y: f64,
    ) -> Option<HitTestEvent> {
        let hit = hit_test_segments(segments, visible_frame?, field_id?, x, y)?;
        self.hovered = Some(hit.clone());
        Some(HitTestEvent::RightClicked(hit))
    }

    /// Clears hover state when underlines hide, emitting `HoverChanged(None)` if
    /// a span was previously hovered.
    pub(crate) fn clear(&mut self) -> Option<HitTestEvent> {
        self.hovered
            .take()
            .map(|_| HitTestEvent::HoverChanged(None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn segment(span_index: usize, screen_rect: Rect, draw_rect: Rect) -> UnderlineSegment {
        UnderlineSegment {
            span_index,
            screen_rect: crate::active_editor::overlay::to_overlay_rect(screen_rect),
            draw_rect: crate::active_editor::overlay::to_overlay_rect(draw_rect),
            kind: slacker_ui::UnderlineSpanKind::Range,
            category: slacker_ui::UnderlineCategory::Spelling,
        }
    }

    #[test]
    fn hits_underline_bar_word_rect_and_padding_clipped_to_visible_frame() {
        let visible = rect(100.0, 200.0, 300.0, 80.0);
        let seg = segment(
            2,
            rect(100.0, 210.0, 30.0, 16.0),
            rect(100.0, 210.0, 30.0, 2.0),
        );

        let hit_rect = expand_hit_rect(&seg, visible).expect("expanded hit rect");
        assert!(
            (hit_rect.x - 100.0).abs() < f64::EPSILON,
            "expected left padding clipped to visible_frame.x: {hit_rect:?}"
        );
        assert!(
            (hit_rect.right() - (130.0 + HIT_PADDING_X)).abs() < f64::EPSILON,
            "expected right padding preserved inside visible frame: {hit_rect:?}"
        );

        // Inside underline bar
        let bar_hit = hit_test_segments(std::slice::from_ref(&seg), visible, 7, 115.0, 211.0)
            .expect("expected hit on underline bar");
        assert_eq!(bar_hit.field_id, 7, "expected matching field_id");
        assert_eq!(bar_hit.span_index, 2, "expected matching span_index");
        assert_eq!(
            bar_hit.anchor_rect,
            rect(100.0, 210.0, 30.0, 16.0),
            "expected anchor rect to be unpadded union"
        );

        // Inside word body above underline
        assert!(
            hit_test_segments(std::slice::from_ref(&seg), visible, 7, 115.0, 224.0).is_some(),
            "expected hit on underlined word body"
        );

        // Inside vertical slop below underline
        assert!(
            hit_test_segments(std::slice::from_ref(&seg), visible, 7, 115.0, 207.5).is_some(),
            "expected hit inside HIT_PADDING_Y below underline"
        );

        // Clipped outside visible frame on left
        assert!(
            hit_test_segments(std::slice::from_ref(&seg), visible, 7, 99.0, 215.0).is_none(),
            "expected point outside visible_frame not to hit"
        );

        // Non-finite coordinates never hit
        assert!(
            hit_test_segments(std::slice::from_ref(&seg), visible, 7, f64::NAN, 215.0).is_none(),
            "expected NaN point not to hit"
        );
    }

    #[test]
    fn prefers_exact_containment_then_nearest_center_for_overlapping_padding() {
        let visible = rect(0.0, 0.0, 500.0, 200.0);
        let left = segment(
            0,
            rect(100.0, 100.0, 30.0, 16.0),
            rect(100.0, 100.0, 30.0, 2.0),
        );
        let right = segment(
            1,
            rect(132.0, 100.0, 30.0, 16.0),
            rect(132.0, 100.0, 30.0, 2.0),
        );
        let segments = [left, right];

        // Exact hit on right span beats padded hit from left span.
        let exact =
            hit_test_segments(&segments, visible, 1, 132.0, 108.0).expect("expected exact hit");
        assert_eq!(exact.span_index, 1, "expected exact right span to win");

        // Midpoint between spans (131.0) is equally distant from centers 115.0 and 147.0;
        // lower span_index breaks ties deterministically.
        let tie = hit_test_segments(&segments, visible, 1, 131.0, 108.0).expect("expected tie hit");
        assert_eq!(tie.span_index, 0, "expected lower span_index on exact tie");

        // Slightly closer to right span wins via center distance.
        let near_right = hit_test_segments(&segments, visible, 1, 131.5, 108.0)
            .expect("expected near-right padded hit");
        assert_eq!(
            near_right.span_index, 1,
            "expected closer right span to win"
        );
    }

    #[test]
    fn state_emits_hover_transitions_clicks_and_clear_without_duplicates() {
        let visible = rect(0.0, 0.0, 400.0, 200.0);
        let first = segment(0, rect(20.0, 80.0, 30.0, 16.0), rect(20.0, 80.0, 30.0, 2.0));
        let second = segment(1, rect(80.0, 80.0, 40.0, 16.0), rect(80.0, 80.0, 40.0, 2.0));
        let segments = [first, second];
        let mut state = HitTestState::new();

        // Moving outside emits nothing.
        assert_eq!(
            state.on_mouse_moved(&segments, Some(visible), Some(3), 5.0, 5.0),
            None,
            "expected no hover event outside segments"
        );

        // Entering first span emits HoverChanged(Some(0)).
        let entered = state.on_mouse_moved(&segments, Some(visible), Some(3), 30.0, 85.0);
        assert!(
            matches!(
                entered,
                Some(HitTestEvent::HoverChanged(Some(ref hit))) if hit.span_index == 0
            ),
            "expected HoverChanged(Some(0)), got {entered:?}"
        );

        // Staying inside first span emits nothing.
        assert_eq!(
            state.on_mouse_moved(&segments, Some(visible), Some(3), 35.0, 88.0),
            None,
            "expected no duplicate hover event within same span"
        );

        // Moving to second span emits HoverChanged(Some(1)).
        let switched = state.on_mouse_moved(&segments, Some(visible), Some(3), 90.0, 85.0);
        assert!(
            matches!(
                switched,
                Some(HitTestEvent::HoverChanged(Some(ref hit))) if hit.span_index == 1
            ),
            "expected HoverChanged(Some(1)), got {switched:?}"
        );

        // Clicking miss emits None.
        assert_eq!(
            state.on_mouse_down(&segments, Some(visible), Some(3), 250.0, 150.0),
            None,
            "expected click outside segments to pass through"
        );

        // Clicking first span emits Clicked(0).
        let clicked = state.on_mouse_down(&segments, Some(visible), Some(3), 30.0, 81.0);
        assert!(
            matches!(
                clicked,
                Some(HitTestEvent::Clicked(ref hit)) if hit.span_index == 0
            ),
            "expected Clicked(0), got {clicked:?}"
        );
        assert_eq!(
            state.hovered().map(|h| h.span_index),
            Some(0),
            "expected hovered state synced to clicked span"
        );

        // Right-click miss emits None; right-click hit emits RightClicked(1).
        assert_eq!(
            state.on_right_mouse_down(&segments, Some(visible), Some(3), 250.0, 150.0),
            None,
            "expected right-click outside segments to pass through"
        );
        let right_clicked =
            state.on_right_mouse_down(&segments, Some(visible), Some(3), 90.0, 81.0);
        assert!(
            matches!(
                right_clicked,
                Some(HitTestEvent::RightClicked(ref hit)) if hit.span_index == 1
            ),
            "expected RightClicked(1), got {right_clicked:?}"
        );

        // Clearing while hovered emits HoverChanged(None) once.
        assert_eq!(
            state.clear(),
            Some(HitTestEvent::HoverChanged(None)),
            "expected HoverChanged(None) on clear"
        );
        assert_eq!(state.clear(), None, "expected second clear to be no-op");
    }
}
