//! UI-independent macOS Accessibility layer for discovering focused text fields,
//! activating Electron/Chromium trees, reading Slack plain drafts, writing via
//! whole-`AXValue`, and computing clipped `AppKit` visible frames.

mod activation;
mod bounds;
mod browser;
mod caret_keys;
mod draft;
mod element;
mod error;
mod events;
mod focus;
mod geometry;
mod workspace;
mod writer;

pub(crate) use activation::{ActivationState, AppActivation, AppInstance, TextAreaPresence};
#[cfg(test)]
pub(crate) use bounds::BoundsSource;
pub(crate) use bounds::{
    BoundsOffsetMode, BoundsStrategy, RangeSpan, ResolvedSpanBounds, SpanBoundsResult, SpanKind,
    resolve_span_bounds, strategy_for_app,
};
pub(crate) use browser::read_active_browser_page;
pub(crate) use caret_keys::{
    CaretKeysConfig, CaretKeysOutcome, RichFallbackReason, capture_rich_snapshot, write_rich_draft,
};
pub(crate) use draft::{
    SurfaceOrigin, equal_utf16, inspect_placeholder_signals, is_placeholder_only_draft,
    joined_offset, locate_editor_offset, paragraph_lengths, paragraphs_equal_utf16,
    paragraphs_to_text, read_ax_value, read_plain_paragraphs, split_paragraphs, utf16_len,
    utf16_slice, word_edits,
};
pub(crate) use element::{app_element, copy_param, is_trusted, selected_range, text_attr};
pub(crate) use error::AxError;
#[cfg(test)]
pub(crate) use error::RichContentReason;
pub(crate) use events::{AxEventSubscription, AxFieldEvent};
pub(crate) use focus::{discover_focused_field, has_text_area, has_web_area_ancestor};
pub(crate) use geometry::{Rect, enclosing_clip_elements, visible_frame_appkit, visible_frame_cg};
pub(crate) use workspace::{
    RunningApp, frontmost_app, is_supported_browser_bundle, is_web_or_electron_app,
    primary_screen_height, running_regular_apps, voice_over_state,
};
pub(crate) use writer::{WriteConfig, WriteOutcome, write_plain_draft};
