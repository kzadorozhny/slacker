//! Live, debounced active-editor monitoring for opted-in apps (ADR 0009).
//!
//! Splits the pure async checking loop ([`engine`]), the `AppKit`/AX frontmost-app
//! observer ([`observer`]), and the click-through underline overlay ([`overlay`]) so
//! debouncing, cancellation, caching, diff-to-suggestion mapping, and overlay lifecycle
//! transitions are unit-tested without Accessibility access.

#![expect(
    dead_code,
    unused_imports,
    reason = "wired into overlay and write-back in slacker-0zr / slacker-y9x"
)]

mod engine;
mod hit_test;
mod observer;
mod overlay;

pub(crate) use engine::{
    ActiveEditorEngine, DEFAULT_DEBOUNCE, DraftKind, DraftSnapshot, ObserverEvent, ParagraphCache,
    SuggestionSnapshot, SuggestionSpan, TextChecker, diff_paragraph_suggestions,
};
pub(crate) use hit_test::{
    HIT_PADDING_X, HIT_PADDING_Y, HitTestEvent, HitTestState, UnderlineHit, expand_hit_rect,
    hit_test_segments, segment_anchor_rect,
};
pub(crate) use observer::ActiveEditorObserver;
pub(crate) use overlay::{
    OverlayAction, OverlayState, UNDERLINE_HEIGHT, UnderlineOverlay, UnderlineSegment,
    build_underline_segments, compute_overlay_frame, compute_underline_rect,
    offset_mode_for_snapshot, suggestion_range_spans, to_panel_local_rect,
};
