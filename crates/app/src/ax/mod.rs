//! UI-independent macOS Accessibility layer for discovering focused text fields,
//! activating Electron/Chromium trees, reading Slack plain drafts, writing via
//! whole-`AXValue`, and computing clipped `AppKit` visible frames.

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
#[cfg(test)]
pub(crate) use bounds::BoundsSource;
pub(crate) use bounds::{
    BoundsOffsetMode, BoundsStrategy, RangeSpan, ResolvedSpanBounds, SpanBoundsResult, SpanKind,
    resolve_span_bounds, strategy_for_app,
};
pub(crate) use caret_keys::{
    CaretKeysConfig, CaretKeysOutcome, RichFallbackReason, capture_rich_snapshot, write_rich_draft,
};
pub(crate) use draft::{
    equal_utf16, joined_offset, paragraph_lengths, paragraphs_equal_utf16, paragraphs_to_text,
    read_ax_value, read_plain_paragraphs, split_paragraphs, utf16_slice, word_edits,
};
pub(crate) use element::{app_element, copy_param, is_trusted};
pub(crate) use error::AxError;
#[cfg(test)]
pub(crate) use error::RichContentReason;
pub(crate) use events::{AxEventSubscription, AxFieldEvent};
pub(crate) use focus::{discover_focused_field, has_text_area};
pub(crate) use geometry::{Rect, enclosing_clip_elements, visible_frame_appkit, visible_frame_cg};
pub(crate) use workspace::{frontmost_app, primary_screen_height, voice_over_state};
pub(crate) use writer::{WriteConfig, WriteOutcome, write_plain_draft};
