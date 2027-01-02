//! Live, debounced active-editor monitoring for opted-in apps (ADR 0009).
//!
//! Splits the pure async checking loop ([`engine`]), the `AppKit`/AX frontmost-app
//! observer ([`observer`]), the click-through underline overlay ([`overlay`]),
//! write-back planning/execution ([`writeback`]), and the main-thread coordinator
//! ([`coordinator`]) so debouncing, cancellation, caching, hit-testing, write-back
//! guardrails, and state transitions are unit-tested without Accessibility access.

mod coordinator;
mod engine;
mod hit_test;
mod hotkey_mode;
mod observer;
mod overlay;
mod soft_ignore;
mod writeback;

pub(crate) use coordinator::ActiveEditorCoordinator;
pub(crate) use engine::{
    CachedParagraph, CheckFuture, CheckParagraphFuture, ParagraphSpan, SuggestionSource,
    TextChecker,
};
