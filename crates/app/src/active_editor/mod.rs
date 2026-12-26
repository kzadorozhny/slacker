//! Live, debounced active-editor monitoring for opted-in apps (ADR 0009).
//!
//! Splits the pure async checking loop ([`engine`]) from the `AppKit`/AX
//! frontmost-app observer ([`observer`]) so debouncing, cancellation, caching,
//! and diff-to-suggestion mapping are unit-tested without Accessibility access.

#![expect(
    dead_code,
    unused_imports,
    reason = "wired into overlay and write-back in slacker-0zr / slacker-y9x"
)]

mod engine;
mod observer;

pub(crate) use engine::{
    ActiveEditorEngine, DEFAULT_DEBOUNCE, DraftKind, DraftSnapshot, ObserverEvent, ParagraphCache,
    SuggestionSnapshot, SuggestionSpan, TextChecker, diff_paragraph_suggestions,
};
pub(crate) use observer::ActiveEditorObserver;
