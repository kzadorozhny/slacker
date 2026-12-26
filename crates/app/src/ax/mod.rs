//! UI-independent macOS Accessibility layer for discovering focused text fields,
//! activating Electron/Chromium trees, reading Slack plain drafts, writing via
//! whole-`AXValue`, and computing clipped `AppKit` visible frames.

#![expect(
    dead_code,
    unused_imports,
    reason = "AX layer is wired into the hotkey flow in slacker-y9x and caret-keys in slacker-y3p"
)]

mod activation;
mod bounds;
mod caret_keys;
mod draft;
mod element;
mod error;
mod events;
mod focus;
mod geometry;
mod workspace;
mod writer;

pub(crate) use activation::{ActivationState, AppActivation, AppInstance};
pub(crate) use bounds::{
    BoundsOffsetMode, BoundsSource, BoundsStrategy, INSERTION_INDICATOR_WIDTH, MIN_UNDERLINE_WIDTH,
    RangeSpan, ResolvedSpanBounds, SpanBoundsResult, SpanKind, clamp_utf16_boundary,
    clip_spans_to_visible_frame, is_wrapped_rect, lines_are_vertically_separated,
    map_span_for_range_api, merge_same_line_rects, normalize_raw_bounds_cg, resolve_span_bounds,
    strategy_for_app,
};
pub(crate) use caret_keys::{
    AlignedText, CaretKeysConfig, CaretKeysHunk, CaretKeysOutcome, RichDraftSnapshot,
    RichFallbackReason, adjust_caret_offset, align_text_to_marker, capture_rich_snapshot,
    collect_placeholder_ranges, plan_caret_keys_hunks, read_marker_text, trim_hunk, utf16_chunks,
    verify_snapshot_freshness, write_rich_draft,
};
pub(crate) use draft::{
    ParagraphChild, ParagraphNode, TextEdit, classify_plain_paragraphs, compute_restored_caret,
    editor_offset, equal_utf16, first_utf16_diff, is_empty_composer, is_empty_draft, joined_offset,
    locate_editor_offset, locate_joined_offset, normalize_raw_value, paragraph_lengths,
    paragraphs_equal_utf16, paragraphs_to_ax_value, paragraphs_to_text, read_ax_value,
    read_plain_paragraphs, same_text_ignoring_bom, split_paragraphs, utf16_len, utf16_slice,
    word_edits,
};
pub(crate) use element::{
    app_element, bool_attr, children, copy_attr, copy_param, element_attr, element_frame,
    error_name, is_settable, is_trusted, parent, prompt_for_trust, select_range, selected_range,
    set_attr, text_attr,
};
pub(crate) use error::{AxError, RefusalReason, RichContentReason};
pub(crate) use events::{AxEventSubscription, AxFieldEvent, classify_ax_notification};
pub(crate) use focus::{
    FieldInfo, NODE_BUDGET, PROBE_DEPTH, TEXT_ROLES, WALK_DEPTH, check_field_safety,
    discover_focused_field, find_text_input, has_text_area, is_in_toolbar, read_field_info,
};
pub(crate) use geometry::{
    Rect, clip_to_ancestors, enclosing_clip_elements, visible_frame_appkit, visible_frame_cg,
};
pub(crate) use workspace::{
    RunningApp, VoiceOverState, frontmost_app, is_chromium_browser, is_electron_app,
    is_electron_bundle, is_frontmost_bundle, is_voice_over_enabled, primary_screen_height,
    running_apps_with_bundle_id, voice_over_state,
};
pub(crate) use writer::{WriteConfig, WriteOutcome, write_plain_draft};
