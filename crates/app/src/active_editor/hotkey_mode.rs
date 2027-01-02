//! Keyboard-driven active-editor correction mode and inline AI rewrite scoping (ADR 0015).
//!
//! Keeps key classification, underline ordering, selection/last-paragraph rewrite
//! scoping, snapshot advancement, and state-machine transitions pure and unit-testable
//! without Accessibility access. Live key interception runs inside [`HotkeyKeyTap`]
//! only while hotkey-activated mode or an in-flight inline AI rewrite is active.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ffi::c_void,
    ptr::{self, NonNull},
    rc::{Rc, Weak},
    sync::atomic::{AtomicUsize, Ordering},
};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags};
use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType,
};
use slacker_ui::UnderlineSegment;

use crate::{
    active_editor::{
        engine::{DraftKind, SuggestionSnapshot, SuggestionSpan},
        hit_test::segment_anchor_rect,
    },
    ax::{Rect, joined_offset, locate_editor_offset, paragraph_lengths, utf16_len, utf16_slice},
    windows::PanelKeyAction,
};

const KEY_ESCAPE: u16 = 53;
const KEY_UP: u16 = 126;
const KEY_DOWN: u16 = 125;
const KEY_LEFT: u16 = 123;
const KEY_RIGHT: u16 = 124;
const KEY_RETURN: u16 = 36;
const KEY_KEYPAD_ENTER: u16 = 76;
const KEY_BACKSPACE: u16 = 51;
const KEY_FORWARD_DELETE: u16 = 117;

/// Keys intercepted while hotkey-activated mode is active (ADR 0015).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum HotkeyNavKey {
    Escape,
    Up,
    Down,
    Left,
    Right,
    Enter,
    Delete,
}

/// Which keys [`HotkeyKeyTap`] intercepts and consumes while active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum InterceptMode {
    /// Intercepts only `Escape` so users can cancel an in-flight AI rewrite.
    EscapeOnly,
    /// Intercepts all 7 ADR 0015 navigation/action keys without leaking to the editor.
    AllSevenKeys,
    /// Lets every key event pass through unmodified (used around synthetic write-back).
    #[default]
    Paused,
}

/// Classifies a macOS virtual key code and modifier mask into a [`HotkeyNavKey`].
///
/// Rejects `Shift`, `Control`, `Option`, and `Command` while explicitly allowing
/// `MaskNumericPad`, `MaskSecondaryFn`, and `MaskAlphaShift` because macOS sets
/// numeric/fn flags automatically on arrows, Forward Delete, and Keypad Enter.
pub(crate) fn classify_key_event(key_code: u16, flags: CGEventFlags) -> Option<HotkeyNavKey> {
    let disallowed = CGEventFlags::MaskShift
        | CGEventFlags::MaskControl
        | CGEventFlags::MaskAlternate
        | CGEventFlags::MaskCommand;
    if flags.intersects(disallowed) {
        return None;
    }
    match key_code {
        KEY_ESCAPE => Some(HotkeyNavKey::Escape),
        KEY_UP => Some(HotkeyNavKey::Up),
        KEY_DOWN => Some(HotkeyNavKey::Down),
        KEY_LEFT => Some(HotkeyNavKey::Left),
        KEY_RIGHT => Some(HotkeyNavKey::Right),
        KEY_RETURN | KEY_KEYPAD_ENTER => Some(HotkeyNavKey::Enter),
        KEY_BACKSPACE | KEY_FORWARD_DELETE => Some(HotkeyNavKey::Delete),
        _ => None,
    }
}

fn ns_flags_to_cg_flags(flags: NSEventModifierFlags) -> CGEventFlags {
    let mut out = CGEventFlags::empty();
    if flags.contains(NSEventModifierFlags::Shift) {
        out |= CGEventFlags::MaskShift;
    }
    if flags.contains(NSEventModifierFlags::Control) {
        out |= CGEventFlags::MaskControl;
    }
    if flags.contains(NSEventModifierFlags::Option) {
        out |= CGEventFlags::MaskAlternate;
    }
    if flags.contains(NSEventModifierFlags::Command) {
        out |= CGEventFlags::MaskCommand;
    }
    out
}

/// One deduplicated active visible underline ordered for keyboard stepping.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NavigableUnderline {
    pub(crate) field_id: u64,
    pub(crate) span_index: usize,
    pub(crate) start_utf16: usize,
    pub(crate) end_utf16: usize,
    pub(crate) anchor_rect: Rect,
}

/// Deduplicates soft-wrapped multi-segment spans and orders them in document order.
pub(crate) fn build_navigable_underlines(
    field_id: u64,
    segments: &[UnderlineSegment],
    suggestions: &[SuggestionSpan],
) -> Vec<NavigableUnderline> {
    let mut by_span: HashMap<usize, Rect> = HashMap::new();
    for segment in segments {
        by_span
            .entry(segment.span_index)
            .or_insert_with(|| segment_anchor_rect(segment));
    }
    let mut items: Vec<NavigableUnderline> = by_span
        .into_iter()
        .filter_map(|(span_index, anchor_rect)| {
            let suggestion = suggestions.get(span_index)?;
            Some(NavigableUnderline {
                field_id,
                span_index,
                start_utf16: suggestion.start_utf16,
                end_utf16: suggestion.end_utf16,
                anchor_rect,
            })
        })
        .collect();
    items.sort_by_key(|item| (item.start_utf16, item.end_utf16, item.span_index));
    items
}

/// Resolved non-empty text selection anchored in UTF-16 offsets of `live_text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SelectionSpan {
    pub(crate) paragraph_index: usize,
    pub(crate) start_utf16: usize,
    pub(crate) end_utf16: usize,
    pub(crate) text: String,
}

/// Resolves an active non-empty text selection in UTF-16 offsets of `live_text`.
///
/// Maps Slack plain-draft editor offsets through `locate_editor_offset` -> `joined_offset`
/// and falls back to locating `selected_text` when `AXSelectedTextRange` is absent or drifted.
pub(crate) fn resolve_selection_span(
    live_text: &str,
    kind: DraftKind,
    bundle_id: &str,
    raw_range: Option<(usize, usize)>,
    selected_text: Option<&str>,
) -> Option<SelectionSpan> {
    let units: Vec<u16> = live_text.encode_utf16().collect();
    let paragraphs: Vec<String> = live_text.split('\n').map(str::to_owned).collect();
    let lengths = paragraph_lengths(&paragraphs);
    let is_slack_plain = kind == DraftKind::Plain && bundle_id == "com.tinyspeck.slackmacgap";

    if let Some((raw_start, raw_len)) = raw_range
        && raw_len > 0
    {
        let mapped = if is_slack_plain {
            let start = locate_editor_offset(&lengths, raw_start)
                .map(|(p, w)| (p, joined_offset(&lengths, p, w)));
            start.and_then(|(start_p, start_u)| {
                let (end_p, end_w) =
                    locate_editor_offset(&lengths, raw_start.saturating_add(raw_len))?;
                let end_u = joined_offset(&lengths, end_p, end_w);
                Some((start_p, start_u, end_u))
            })
        } else {
            let end_u = raw_start.saturating_add(raw_len);
            let start_p = locate_paragraph_index(&lengths, raw_start);
            Some((start_p, raw_start, end_u))
        };

        if let Some((paragraph_index, start_utf16, end_utf16)) = mapped
            && end_utf16 > start_utf16
            && end_utf16 <= units.len()
        {
            let sliced = utf16_slice(&units, start_utf16, end_utf16);
            if !sliced.trim().is_empty() {
                let matches_reported = selected_text
                    .map(str::trim)
                    .is_none_or(|rep| rep.is_empty() || rep == sliced.trim());
                if matches_reported {
                    return Some(SelectionSpan {
                        paragraph_index,
                        start_utf16,
                        end_utf16,
                        text: sliced,
                    });
                }
            }
        }
    }

    let sel = selected_text?.trim();
    if sel.is_empty() {
        return None;
    }
    let byte_start = live_text.find(sel)?;
    let start_utf16 = utf16_len(&live_text[..byte_start]);
    let end_utf16 = start_utf16 + utf16_len(sel);
    Some(SelectionSpan {
        paragraph_index: locate_paragraph_index(&lengths, start_utf16),
        start_utf16,
        end_utf16,
        text: sel.to_owned(),
    })
}

/// Text slice selected for inline AI rewrite when no selection or active underline exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RewriteScope {
    pub(crate) paragraph_index: usize,
    pub(crate) start_utf16: usize,
    pub(crate) end_utf16: usize,
    pub(crate) text: String,
    pub(crate) is_whole_field: bool,
}

/// Chooses the whole editor field when within `max_chars`, or otherwise the last
/// paragraph (up to `max_chars`) ending at the cursor position.
pub(crate) fn select_field_rewrite_scope(
    text: &str,
    cursor_utf16: usize,
    max_chars: usize,
) -> Option<RewriteScope> {
    if text.trim().is_empty() || max_chars == 0 {
        return None;
    }
    if text.chars().count() <= max_chars {
        return Some(RewriteScope {
            paragraph_index: 0,
            start_utf16: 0,
            end_utf16: utf16_len(text),
            text: text.to_owned(),
            is_whole_field: true,
        });
    }

    let cursor_byte = utf16_offset_to_byte(text, cursor_utf16);
    let paragraphs = split_paragraph_byte_ranges(text);
    let current_idx = paragraphs
        .iter()
        .position(|&(start, end)| cursor_byte >= start && cursor_byte <= end)
        .unwrap_or_else(|| paragraphs.len().saturating_sub(1));

    let (para_idx, slice_start, slice_end) = {
        let (start, _) = paragraphs[current_idx];
        let upto_cursor = &text[start..cursor_byte];
        if !upto_cursor.trim().is_empty() {
            (current_idx, start, cursor_byte)
        } else if let Some(prev) = (0..current_idx)
            .rev()
            .find(|&idx| !text[paragraphs[idx].0..paragraphs[idx].1].trim().is_empty())
        {
            (prev, paragraphs[prev].0, paragraphs[prev].1)
        } else {
            let first = (0..paragraphs.len())
                .find(|&idx| !text[paragraphs[idx].0..paragraphs[idx].1].trim().is_empty())?;
            (first, paragraphs[first].0, paragraphs[first].1)
        }
    };

    let candidate = &text[slice_start..slice_end];
    let trimmed_start_rel = trim_left_to_max_chars(candidate, max_chars);
    let final_start = slice_start + trimmed_start_rel;
    let final_text = &text[final_start..slice_end];
    if final_text.trim().is_empty() {
        return None;
    }

    Some(RewriteScope {
        paragraph_index: para_idx,
        start_utf16: utf16_len(&text[..final_start]),
        end_utf16: utf16_len(&text[..slice_end]),
        text: final_text.to_owned(),
        is_whole_field: false,
    })
}

fn split_paragraph_byte_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for (idx, ch) in text.char_indices() {
        if ch == '\n' {
            ranges.push((start, idx));
            start = idx + 1;
        }
    }
    ranges.push((start, text.len()));
    ranges
}

fn utf16_offset_to_byte(text: &str, target_utf16: usize) -> usize {
    let mut seen = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        let next = seen + ch.len_utf16();
        if next > target_utf16 {
            return byte_idx;
        }
        seen = next;
    }
    text.len()
}

fn trim_left_to_max_chars(slice: &str, max_chars: usize) -> usize {
    let total_chars = slice.chars().count();
    if total_chars <= max_chars {
        return 0;
    }
    let drop_chars = total_chars - max_chars;
    let raw_start = slice
        .char_indices()
        .nth(drop_chars)
        .map_or(slice.len(), |(idx, _)| idx);
    // Prefer starting on a word boundary when one falls inside the bounded suffix.
    if raw_start > 0
        && !slice[..raw_start].ends_with(char::is_whitespace)
        && let Some(ws_rel) = slice[raw_start..].find(char::is_whitespace)
    {
        let after_ws = raw_start + ws_rel;
        if let Some(non_ws_rel) = slice[after_ws..].find(|ch: char| !ch.is_whitespace()) {
            return after_ws + non_ws_rel;
        }
    }
    raw_start
}

fn locate_paragraph_index(lengths: &[usize], offset_utf16: usize) -> usize {
    let mut start = 0;
    for (index, &len) in lengths.iter().enumerate() {
        if offset_utf16 <= start + len {
            return index;
        }
        start += len + 1;
    }
    lengths.len().saturating_sub(1)
}

/// Removes `applied` (and any overlapping spans) from `snapshot` and shifts
/// following spans' UTF-16 offsets by the replacement length delta.
pub(crate) fn advance_snapshot_after_apply(
    snapshot: &SuggestionSnapshot,
    applied_start: usize,
    applied_end: usize,
    replacement: &str,
    corrected_text: String,
) -> SuggestionSnapshot {
    let old_len = applied_end.saturating_sub(applied_start);
    let new_len = utf16_len(replacement);

    let suggestions = snapshot
        .suggestions
        .iter()
        .filter_map(|span| {
            let overlaps = if span.start_utf16 == span.end_utf16 && applied_start == applied_end {
                span.start_utf16 == applied_start
            } else {
                span.start_utf16 < applied_end && applied_start < span.end_utf16
                    || (span.start_utf16 == applied_start && span.end_utf16 == applied_end)
            };
            if overlaps {
                return None;
            }
            if span.start_utf16 >= applied_end {
                let start = span
                    .start_utf16
                    .checked_sub(old_len)?
                    .checked_add(new_len)?;
                let end = span.end_utf16.checked_sub(old_len)?.checked_add(new_len)?;
                Some(SuggestionSpan {
                    paragraph_index: span.paragraph_index,
                    start_utf16: start,
                    end_utf16: end,
                    original: span.original.clone(),
                    replacement: span.replacement.clone(),
                    alternatives: span.alternatives.clone(),
                    category: span.category,
                })
            } else {
                Some(span.clone())
            }
        })
        .collect();

    SuggestionSnapshot {
        app: snapshot.app.clone(),
        field_id: snapshot.field_id,
        checked_text: corrected_text,
        kind: snapshot.kind,
        suggestions,
        large_rewrite: None,
    }
}

/// Picks the next underline index after removing the span at `pivot_utf16`.
///
/// Selects the first remaining underline at or after `pivot_utf16`, wrapping to
/// `Some(0)` when only earlier underlines remain, or `None` when empty.
pub(crate) fn next_underline_index_after_removal(
    underlines: &[NavigableUnderline],
    pivot_utf16: usize,
) -> Option<usize> {
    if underlines.is_empty() {
        return None;
    }
    underlines
        .iter()
        .position(|item| item.start_utf16 >= pivot_utf16)
        .or(Some(0))
}

/// Commands emitted by [`HotkeySession::handle_key`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HotkeyCommand {
    None,
    ClosePanel,
    StepVariant(i32),
    FocusUnderline(NavigableUnderline),
    TriggerAction(PanelKeyAction),
}

/// Outcome of reconciling an active underlines session against refreshed overlay spans.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum UnderlinesRefreshOutcome {
    Exit,
    KeepActive(NavigableUnderline),
    FocusUnderline(NavigableUnderline),
}

/// Current mode of the ADR 0015 keyboard-driven workflow.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum HotkeyModeState {
    #[default]
    Inactive,
    PendingAiRewrite {
        generation: u64,
        field_id: u64,
    },
    Underlines {
        field_id: u64,
        underlines: Vec<NavigableUnderline>,
        active_index: usize,
        awaiting_action: bool,
    },
    AiRewrite {
        field_id: u64,
        awaiting_action: bool,
    },
    Fallback {
        field_id: u64,
    },
}

/// Pure state machine driving ADR 0015 keyboard navigation and interception mode.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct HotkeySession {
    state: HotkeyModeState,
}

impl HotkeySession {
    pub(crate) const fn new() -> Self {
        Self {
            state: HotkeyModeState::Inactive,
        }
    }

    pub(crate) const fn is_active(&self) -> bool {
        !matches!(self.state, HotkeyModeState::Inactive)
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "verified by HotkeySession unit tests")
    )]
    pub(crate) const fn intercept_mode(&self) -> InterceptMode {
        match self.state {
            HotkeyModeState::Inactive => InterceptMode::Paused,
            HotkeyModeState::PendingAiRewrite { .. } => InterceptMode::EscapeOnly,
            HotkeyModeState::Underlines { .. }
            | HotkeyModeState::AiRewrite { .. }
            | HotkeyModeState::Fallback { .. } => InterceptMode::AllSevenKeys,
        }
    }

    pub(crate) const fn is_underlines_mode(&self) -> bool {
        matches!(self.state, HotkeyModeState::Underlines { .. })
    }

    pub(crate) fn active_underline(&self) -> Option<&NavigableUnderline> {
        match &self.state {
            HotkeyModeState::Underlines {
                underlines,
                active_index,
                ..
            } => underlines.get(*active_index),
            HotkeyModeState::Inactive
            | HotkeyModeState::PendingAiRewrite { .. }
            | HotkeyModeState::AiRewrite { .. }
            | HotkeyModeState::Fallback { .. } => None,
        }
    }

    pub(crate) const fn active_field_id(&self) -> Option<u64> {
        match self.state {
            HotkeyModeState::Inactive => None,
            HotkeyModeState::PendingAiRewrite { field_id, .. }
            | HotkeyModeState::Underlines { field_id, .. }
            | HotkeyModeState::AiRewrite { field_id, .. }
            | HotkeyModeState::Fallback { field_id } => Some(field_id),
        }
    }

    pub(crate) fn start_pending_ai_rewrite(&mut self, generation: u64, field_id: u64) {
        self.state = HotkeyModeState::PendingAiRewrite {
            generation,
            field_id,
        };
    }

    pub(crate) fn start_underlines(
        &mut self,
        field_id: u64,
        underlines: Vec<NavigableUnderline>,
    ) -> Option<NavigableUnderline> {
        let first = underlines.first()?.clone();
        self.state = HotkeyModeState::Underlines {
            field_id,
            underlines,
            active_index: 0,
            awaiting_action: false,
        };
        Some(first)
    }

    pub(crate) fn enter_ai_rewrite(&mut self, field_id: u64) {
        self.state = HotkeyModeState::AiRewrite {
            field_id,
            awaiting_action: false,
        };
    }

    pub(crate) fn enter_fallback(&mut self, field_id: u64) {
        self.state = HotkeyModeState::Fallback { field_id };
    }

    pub(crate) fn replace_underlines(
        &mut self,
        field_id: u64,
        underlines: Vec<NavigableUnderline>,
        active_index: usize,
    ) -> Option<NavigableUnderline> {
        let clamped = active_index.min(underlines.len().checked_sub(1)?);
        let target = underlines[clamped].clone();
        self.state = HotkeyModeState::Underlines {
            field_id,
            underlines,
            active_index: clamped,
            awaiting_action: false,
        };
        Some(target)
    }

    /// Reconciles an active underlines session against a refreshed set of overlay underlines.
    pub(crate) fn reconcile_underlines(
        &mut self,
        field_id: u64,
        underlines: Vec<NavigableUnderline>,
    ) -> UnderlinesRefreshOutcome {
        let HotkeyModeState::Underlines {
            field_id: active_field_id,
            underlines: prev_underlines,
            active_index: prev_index,
            awaiting_action,
        } = &mut self.state
        else {
            self.exit();
            return UnderlinesRefreshOutcome::Exit;
        };
        if *active_field_id != field_id || underlines.is_empty() {
            self.exit();
            return UnderlinesRefreshOutcome::Exit;
        }
        let Some(prev_active) = prev_underlines.get(*prev_index) else {
            self.exit();
            return UnderlinesRefreshOutcome::Exit;
        };
        if let Some(matched_idx) = underlines.iter().position(|item| {
            item.start_utf16 == prev_active.start_utf16 && item.end_utf16 == prev_active.end_utf16
        }) {
            let target = underlines[matched_idx].clone();
            *prev_underlines = underlines;
            *prev_index = matched_idx;
            return UnderlinesRefreshOutcome::KeepActive(target);
        }
        let next_idx =
            next_underline_index_after_removal(&underlines, prev_active.start_utf16).unwrap_or(0);
        let target = underlines[next_idx].clone();
        *prev_underlines = underlines;
        *prev_index = next_idx;
        *awaiting_action = false;
        UnderlinesRefreshOutcome::FocusUnderline(target)
    }

    pub(crate) fn clear_awaiting(&mut self) {
        match &mut self.state {
            HotkeyModeState::Underlines {
                awaiting_action, ..
            }
            | HotkeyModeState::AiRewrite {
                awaiting_action, ..
            } => *awaiting_action = false,
            HotkeyModeState::Inactive
            | HotkeyModeState::PendingAiRewrite { .. }
            | HotkeyModeState::Fallback { .. } => {}
        }
    }

    pub(crate) fn exit(&mut self) {
        self.state = HotkeyModeState::Inactive;
    }

    pub(crate) fn handle_key(&mut self, key: HotkeyNavKey) -> HotkeyCommand {
        if matches!(self.state, HotkeyModeState::Inactive) {
            return HotkeyCommand::None;
        }
        if key == HotkeyNavKey::Escape {
            self.state = HotkeyModeState::Inactive;
            return HotkeyCommand::ClosePanel;
        }
        match &mut self.state {
            HotkeyModeState::Inactive | HotkeyModeState::PendingAiRewrite { .. } => {
                HotkeyCommand::None
            }
            HotkeyModeState::Underlines {
                underlines,
                active_index,
                awaiting_action,
                ..
            } => handle_underlines_key(underlines, active_index, awaiting_action, key),
            HotkeyModeState::AiRewrite {
                awaiting_action, ..
            } => handle_action_or_variant_key(awaiting_action, key),
            HotkeyModeState::Fallback { .. } => {
                if key == HotkeyNavKey::Enter {
                    self.state = HotkeyModeState::Inactive;
                    HotkeyCommand::TriggerAction(PanelKeyAction::Apply)
                } else {
                    HotkeyCommand::None
                }
            }
        }
    }
}

fn handle_underlines_key(
    underlines: &[NavigableUnderline],
    active_index: &mut usize,
    awaiting_action: &mut bool,
    key: HotkeyNavKey,
) -> HotkeyCommand {
    if *awaiting_action {
        return HotkeyCommand::None;
    }
    match key {
        HotkeyNavKey::Left | HotkeyNavKey::Right if underlines.len() > 1 => {
            let len = underlines.len();
            *active_index = if key == HotkeyNavKey::Left {
                (*active_index + len - 1) % len
            } else {
                (*active_index + 1) % len
            };
            HotkeyCommand::FocusUnderline(underlines[*active_index].clone())
        }
        HotkeyNavKey::Left | HotkeyNavKey::Right => HotkeyCommand::None,
        _ => handle_action_or_variant_key(awaiting_action, key),
    }
}

fn handle_action_or_variant_key(awaiting_action: &mut bool, key: HotkeyNavKey) -> HotkeyCommand {
    if *awaiting_action {
        return HotkeyCommand::None;
    }
    match key {
        HotkeyNavKey::Up => HotkeyCommand::StepVariant(-1),
        HotkeyNavKey::Down => HotkeyCommand::StepVariant(1),
        HotkeyNavKey::Enter => {
            *awaiting_action = true;
            HotkeyCommand::TriggerAction(PanelKeyAction::Apply)
        }
        HotkeyNavKey::Delete => {
            *awaiting_action = true;
            HotkeyCommand::TriggerAction(PanelKeyAction::Ignore)
        }
        HotkeyNavKey::Escape | HotkeyNavKey::Left | HotkeyNavKey::Right => HotkeyCommand::None,
    }
}

type KeyCallback = Rc<dyn Fn(HotkeyNavKey)>;

static NEXT_HOTKEY_TAP_ID: AtomicUsize = AtomicUsize::new(1);

thread_local! {
    static HOTKEY_TAP_REGISTRY: RefCell<HashMap<usize, Weak<RefCell<HotkeyTapInner>>>> =
        RefCell::new(HashMap::new());
}

struct HotkeyTapInner {
    mode: InterceptMode,
    suppressed_keycodes: HashSet<u16>,
    on_key: KeyCallback,
    port: Option<CFRetained<CFMachPort>>,
    source: Option<CFRetained<CFRunLoopSource>>,
    fallback_monitor: Option<Retained<AnyObject>>,
}

/// Active key-interception tap enabled only during hotkey-activated mode (ADR 0015).
pub(crate) struct HotkeyKeyTap {
    id: usize,
    inner: Rc<RefCell<HotkeyTapInner>>,
}

impl std::fmt::Debug for HotkeyKeyTap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mode = self.inner.borrow().mode;
        f.debug_struct("HotkeyKeyTap")
            .field("id", &self.id)
            .field("mode", &mode)
            .finish_non_exhaustive()
    }
}

const fn event_mask_for_type(event_type: CGEventType) -> CGEventMask {
    1_u64 << event_type.0
}

unsafe extern "C-unwind" fn hotkey_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    let tap_id = user_info.addr();
    let Some(inner_rc) =
        HOTKEY_TAP_REGISTRY.with_borrow(|registry| registry.get(&tap_id).and_then(Weak::upgrade))
    else {
        return event.as_ptr();
    };

    if event_type == CGEventType::TapDisabledByTimeout
        || event_type == CGEventType::TapDisabledByUserInput
    {
        if let Ok(inner) = inner_rc.try_borrow()
            && let Some(port) = inner.port.as_ref()
        {
            CGEvent::tap_enable(port, true);
        }
        return event.as_ptr();
    }

    // SAFETY: CoreGraphics passes a valid `CGEvent` pointer for the duration of the callback.
    let event_ref = unsafe { event.as_ref() };
    let raw_code =
        CGEvent::integer_value_field(Some(event_ref), CGEventField::KeyboardEventKeycode);
    let Ok(key_code) = u16::try_from(raw_code) else {
        return event.as_ptr();
    };

    if event_type == CGEventType::KeyUp {
        let suppress = inner_rc
            .try_borrow_mut()
            .is_ok_and(|mut inner| inner.suppressed_keycodes.remove(&key_code));
        return if suppress {
            ptr::null_mut()
        } else {
            event.as_ptr()
        };
    }

    if event_type != CGEventType::KeyDown {
        return event.as_ptr();
    }

    let flags = CGEvent::flags(Some(event_ref));
    let Some(nav_key) = classify_key_event(key_code, flags) else {
        return event.as_ptr();
    };

    let should_intercept = {
        let Ok(mut inner) = inner_rc.try_borrow_mut() else {
            return event.as_ptr();
        };
        let intercept = match inner.mode {
            InterceptMode::Paused => false,
            InterceptMode::EscapeOnly => nav_key == HotkeyNavKey::Escape,
            InterceptMode::AllSevenKeys => true,
        };
        if intercept {
            inner.suppressed_keycodes.insert(key_code);
        }
        intercept
    };

    if !should_intercept {
        return event.as_ptr();
    }

    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        DispatchQueue::main().exec_async(move || {
            let cb = HOTKEY_TAP_REGISTRY.with_borrow(|registry| {
                registry
                    .get(&tap_id)
                    .and_then(Weak::upgrade)
                    .and_then(|rc| rc.try_borrow().ok().map(|inner| Rc::clone(&inner.on_key)))
            });
            if let Some(cb) = cb {
                cb(nav_key);
            }
        });
    }));
    ptr::null_mut()
}

impl HotkeyKeyTap {
    /// Installs a `CGEventTap` for `KeyDown`/`KeyUp` interception (falling back to a
    /// passive `NSEvent` monitor if CoreGraphics refuses tap creation).
    pub(crate) fn install(mode: InterceptMode, on_key: impl Fn(HotkeyNavKey) + 'static) -> Self {
        let id = NEXT_HOTKEY_TAP_ID.fetch_add(1, Ordering::Relaxed);
        let inner = Rc::new(RefCell::new(HotkeyTapInner {
            mode,
            suppressed_keycodes: HashSet::new(),
            on_key: Rc::new(on_key),
            port: None,
            source: None,
            fallback_monitor: None,
        }));
        HOTKEY_TAP_REGISTRY.with_borrow_mut(|registry| {
            registry.insert(id, Rc::downgrade(&inner));
        });

        let mask =
            event_mask_for_type(CGEventType::KeyDown) | event_mask_for_type(CGEventType::KeyUp);
        // SAFETY: `SessionEventTap` with `Default` is a public CoreGraphics API that
        // requires Accessibility trust (already held for active-editor monitoring).
        // `id` is a strict-provenance integer key looked up in `HOTKEY_TAP_REGISTRY`,
        // and `Drop` removes it before invalidating the port.
        let port = unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                mask,
                Some(hotkey_tap_callback),
                ptr::without_provenance_mut(id),
            )
        };
        if let Some(port) = port {
            if let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0)
                && let Some(run_loop) = CFRunLoop::main()
            {
                // SAFETY: `kCFRunLoopCommonModes` is an immutable CoreFoundation constant.
                let common_modes = unsafe { kCFRunLoopCommonModes };
                run_loop.add_source(Some(&source), common_modes);
                CGEvent::tap_enable(&port, true);
                let mut guard = inner.borrow_mut();
                guard.port = Some(port);
                guard.source = Some(source);
                drop(guard);
                return Self { id, inner };
            }
            port.invalidate();
        }

        log::warn!(
            "CGEventTap unavailable for hotkey-activated mode; falling back to passive monitor"
        );
        let weak = Rc::downgrade(&inner);
        let block = RcBlock::new(move |event_ptr: NonNull<NSEvent>| {
            let Some(inner_rc) = weak.upgrade() else {
                return;
            };
            // SAFETY: AppKit passes a valid `NSEvent` pointer for the duration of the callback.
            let event = unsafe { event_ptr.as_ref() };
            let flags = ns_flags_to_cg_flags(event.modifierFlags());
            let Some(nav_key) = classify_key_event(event.keyCode(), flags) else {
                return;
            };
            let cb = {
                let guard = inner_rc.borrow();
                let intercept = match guard.mode {
                    InterceptMode::Paused => false,
                    InterceptMode::EscapeOnly => nav_key == HotkeyNavKey::Escape,
                    InterceptMode::AllSevenKeys => true,
                };
                intercept.then(|| Rc::clone(&guard.on_key))
            };
            if let Some(cb) = cb {
                cb(nav_key);
            }
        });
        let monitor =
            NSEvent::addGlobalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &block);
        inner.borrow_mut().fallback_monitor = monitor;
        Self { id, inner }
    }

    /// Updates which keys are intercepted (use [`InterceptMode::Paused`] around synthetic write-back).
    pub(crate) fn set_intercept_mode(&self, mode: InterceptMode) {
        let mut inner = self.inner.borrow_mut();
        inner.mode = mode;
        if mode == InterceptMode::Paused {
            inner.suppressed_keycodes.clear();
        }
        if let Some(port) = inner.port.as_ref() {
            CGEvent::tap_enable(port, mode != InterceptMode::Paused);
        }
    }
}

impl Drop for HotkeyKeyTap {
    fn drop(&mut self) {
        HOTKEY_TAP_REGISTRY.with_borrow_mut(|registry| {
            registry.remove(&self.id);
        });
        let (port, source, monitor) = {
            let mut inner = self.inner.borrow_mut();
            inner.suppressed_keycodes.clear();
            (
                inner.port.take(),
                inner.source.take(),
                inner.fallback_monitor.take(),
            )
        };
        if let Some(source) = source
            && let Some(run_loop) = CFRunLoop::main()
        {
            // SAFETY: `kCFRunLoopCommonModes` is an immutable CoreFoundation constant.
            let mode = unsafe { kCFRunLoopCommonModes };
            run_loop.remove_source(Some(&source), mode);
        }
        if let Some(port) = port {
            port.invalidate();
        }
        if let Some(monitor) = monitor {
            // SAFETY: `monitor` was returned by `NSEvent::addGlobalMonitorForEventsMatchingMask_handler`
            // and is removed exactly once.
            unsafe {
                NSEvent::removeMonitor(&monitor);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use slacker_ui::{OverlayRect, UnderlineCategory, UnderlineSpanKind};

    use super::*;
    use crate::ax::AppInstance;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn seg(span_index: usize, x: f64) -> UnderlineSegment {
        UnderlineSegment {
            span_index,
            screen_rect: OverlayRect::new(x, 100.0, 28.0, 16.0),
            draw_rect: OverlayRect::new(x, 100.0, 28.0, 2.0),
            kind: UnderlineSpanKind::Range,
            category: UnderlineCategory::Spelling,
        }
    }

    fn sug(start: usize, end: usize, orig: &str, repl: &str) -> SuggestionSpan {
        SuggestionSpan {
            paragraph_index: 0,
            start_utf16: start,
            end_utf16: end,
            original: orig.to_owned(),
            replacement: repl.to_owned(),
            alternatives: Vec::new(),
            category: UnderlineCategory::Spelling,
        }
    }

    #[test]
    fn classifies_seven_navigation_keys_allowing_fn_and_numpad_flags() {
        let arrow_flags = CGEventFlags::MaskNumericPad | CGEventFlags::MaskSecondaryFn;
        assert_eq!(
            classify_key_event(KEY_ESCAPE, CGEventFlags::empty()),
            Some(HotkeyNavKey::Escape)
        );
        assert_eq!(
            classify_key_event(KEY_UP, arrow_flags),
            Some(HotkeyNavKey::Up)
        );
        assert_eq!(
            classify_key_event(KEY_DOWN, arrow_flags),
            Some(HotkeyNavKey::Down)
        );
        assert_eq!(
            classify_key_event(KEY_LEFT, arrow_flags),
            Some(HotkeyNavKey::Left)
        );
        assert_eq!(
            classify_key_event(KEY_RIGHT, arrow_flags),
            Some(HotkeyNavKey::Right)
        );
        assert_eq!(
            classify_key_event(KEY_RETURN, CGEventFlags::empty()),
            Some(HotkeyNavKey::Enter)
        );
        assert_eq!(
            classify_key_event(KEY_KEYPAD_ENTER, CGEventFlags::MaskNumericPad),
            Some(HotkeyNavKey::Enter)
        );
        assert_eq!(
            classify_key_event(KEY_BACKSPACE, CGEventFlags::MaskAlphaShift),
            Some(HotkeyNavKey::Delete)
        );
        assert_eq!(
            classify_key_event(KEY_FORWARD_DELETE, CGEventFlags::MaskSecondaryFn),
            Some(HotkeyNavKey::Delete)
        );

        for modifier in [
            CGEventFlags::MaskShift,
            CGEventFlags::MaskControl,
            CGEventFlags::MaskAlternate,
            CGEventFlags::MaskCommand,
        ] {
            assert_eq!(
                classify_key_event(KEY_LEFT, modifier),
                None,
                "modified key {modifier:?} must pass through"
            );
        }
        assert_eq!(classify_key_event(0, CGEventFlags::empty()), None);
    }

    #[test]
    fn builds_deduplicated_document_ordered_underlines() {
        let segments = vec![seg(1, 180.0), seg(0, 40.0), seg(1, 20.0)];
        let suggestions = vec![sug(20, 23, "adn", "and"), sug(4, 7, "teh", "the")];
        let nav = build_navigable_underlines(9, &segments, &suggestions);
        assert_eq!(nav.len(), 2);
        assert_eq!(nav[0].span_index, 1, "lowest start_utf16 comes first");
        assert_eq!(nav[0].anchor_rect, rect(180.0, 100.0, 28.0, 16.0));
        assert_eq!(nav[1].span_index, 0);
    }

    #[test]
    fn resolves_selection_span_for_plain_slack_and_fallback_text() {
        let sel = resolve_selection_span(
            "Hello world",
            DraftKind::Plain,
            "com.apple.Notes",
            Some((6, 5)),
            Some("world"),
        )
        .expect("selection should resolve");
        assert_eq!(sel.start_utf16, 6);
        assert_eq!(sel.end_utf16, 11);
        assert_eq!(sel.text, "world");

        // Slack plain draft with blank line: editor offset 3 = paragraph 2 ("bye"), joined offset 4..7.
        let slack_sel = resolve_selection_span(
            "hi\n\nbye",
            DraftKind::Plain,
            "com.tinyspeck.slackmacgap",
            Some((3, 3)),
            None,
        )
        .expect("Slack selection should map through editor offsets");
        assert_eq!(slack_sel.paragraph_index, 2);
        assert_eq!(slack_sel.start_utf16, 4);
        assert_eq!(slack_sel.end_utf16, 7);
        assert_eq!(slack_sel.text, "bye");

        let slack_sel_with_text = resolve_selection_span(
            "hi\n\nbye",
            DraftKind::Plain,
            "com.tinyspeck.slackmacgap",
            Some((3, 3)),
            Some("bye"),
        )
        .expect("Slack selection should match reported AXSelectedText");
        assert_eq!(slack_sel_with_text.start_utf16, 4);
        assert_eq!(slack_sel_with_text.end_utf16, 7);

        // Fallback to locating AXSelectedText when range is missing.
        let fallback_sel = resolve_selection_span(
            "alpha beta gamma",
            DraftKind::Rich,
            "com.google.Chrome",
            None,
            Some("beta"),
        )
        .expect("fallback selection should locate text");
        assert_eq!(fallback_sel.start_utf16, 6);
        assert_eq!(fallback_sel.end_utf16, 10);

        // Whitespace-only selection is ignored.
        assert_eq!(
            resolve_selection_span(
                "alpha beta",
                DraftKind::Plain,
                "com.apple.Notes",
                Some((5, 1)),
                Some(" ")
            ),
            None
        );
    }

    #[test]
    fn selects_whole_field_or_cursor_bounded_last_paragraph() {
        let whole = select_field_rewrite_scope("short draft", 5, 100).expect("whole field");
        assert!(whole.is_whole_field);
        assert_eq!(whole.text, "short draft");

        let long = "First paragraph here.\nSecond paragraph with more text.\nThird paragraph tail.";
        // Cursor at end of paragraph 2 (byte 22..54 -> UTF-16 22..54).
        let cursor = utf16_len("First paragraph here.\nSecond paragraph");
        let bounded = select_field_rewrite_scope(long, cursor, 30).expect("bounded paragraph");
        assert!(!bounded.is_whole_field);
        assert_eq!(bounded.paragraph_index, 1);
        assert_eq!(bounded.text, "Second paragraph");
        assert_eq!(bounded.end_utf16, cursor);

        // Long single paragraph trims left to max_chars on a word boundary when possible.
        let very_long = "alpha beta gamma delta epsilon zeta";
        let trimmed =
            select_field_rewrite_scope(very_long, utf16_len(very_long), 15).expect("trimmed");
        assert!(!trimmed.is_whole_field);
        assert!(trimmed.text.chars().count() <= 15);
        assert!(very_long.ends_with(&trimmed.text));
    }

    #[test]
    fn advances_snapshot_offsets_and_picks_next_underline() {
        let snap = SuggestionSnapshot {
            app: AppInstance {
                pid: 1,
                bundle_id: String::from("com.apple.Notes"),
            },
            field_id: 7,
            checked_text: String::from("teh quick adn slow"),
            kind: DraftKind::Plain,
            suggestions: vec![sug(0, 3, "teh", "the"), sug(10, 13, "adn", "and")],
            large_rewrite: None,
        };
        let next = advance_snapshot_after_apply(
            &snap,
            0,
            3,
            "there",
            String::from("there quick adn slow"),
        );
        assert_eq!(next.suggestions.len(), 1);
        assert_eq!(
            next.suggestions[0].start_utf16, 12,
            "shifted by +2 UTF-16 units"
        );
        assert_eq!(next.suggestions[0].end_utf16, 15);

        let nav = vec![
            NavigableUnderline {
                field_id: 7,
                span_index: 0,
                start_utf16: 2,
                end_utf16: 5,
                anchor_rect: rect(10.0, 10.0, 20.0, 12.0),
            },
            NavigableUnderline {
                field_id: 7,
                span_index: 1,
                start_utf16: 20,
                end_utf16: 23,
                anchor_rect: rect(90.0, 10.0, 20.0, 12.0),
            },
        ];
        assert_eq!(next_underline_index_after_removal(&nav, 10), Some(1));
        assert_eq!(next_underline_index_after_removal(&nav, 50), Some(0));
        assert_eq!(next_underline_index_after_removal(&[], 0), None);
    }

    #[test]
    fn hotkey_session_handles_all_modes_and_double_fire_guards() {
        let first = NavigableUnderline {
            field_id: 1,
            span_index: 0,
            start_utf16: 0,
            end_utf16: 3,
            anchor_rect: rect(10.0, 10.0, 20.0, 12.0),
        };
        let second = NavigableUnderline {
            field_id: 1,
            span_index: 1,
            start_utf16: 10,
            end_utf16: 13,
            anchor_rect: rect(60.0, 10.0, 20.0, 12.0),
        };

        let mut session = HotkeySession::new();
        assert!(!session.is_active());
        assert_eq!(session.intercept_mode(), InterceptMode::Paused);
        assert_eq!(session.handle_key(HotkeyNavKey::Enter), HotkeyCommand::None);

        // Pending AI rewrite intercepts only Escape.
        session.start_pending_ai_rewrite(1, 7);
        assert_eq!(session.intercept_mode(), InterceptMode::EscapeOnly);
        assert_eq!(session.handle_key(HotkeyNavKey::Enter), HotkeyCommand::None);
        assert_eq!(
            session.handle_key(HotkeyNavKey::Escape),
            HotkeyCommand::ClosePanel
        );
        assert!(!session.is_active());

        // Underlines mode steps variants, wraps left/right, guards double-fire on Enter/Del.
        let _ = session.start_underlines(1, vec![first.clone(), second.clone()]);
        assert_eq!(session.intercept_mode(), InterceptMode::AllSevenKeys);
        assert_eq!(
            session.handle_key(HotkeyNavKey::Up),
            HotkeyCommand::StepVariant(-1)
        );
        assert_eq!(
            session.handle_key(HotkeyNavKey::Down),
            HotkeyCommand::StepVariant(1)
        );
        assert_eq!(
            session.handle_key(HotkeyNavKey::Left),
            HotkeyCommand::FocusUnderline(second)
        );
        assert_eq!(
            session.handle_key(HotkeyNavKey::Right),
            HotkeyCommand::FocusUnderline(first)
        );
        assert_eq!(
            session.handle_key(HotkeyNavKey::Enter),
            HotkeyCommand::TriggerAction(PanelKeyAction::Apply)
        );
        assert_eq!(
            session.handle_key(HotkeyNavKey::Enter),
            HotkeyCommand::None,
            "rapid duplicate Enter must be ignored while awaiting apply"
        );
        session.clear_awaiting();
        assert_eq!(
            session.handle_key(HotkeyNavKey::Delete),
            HotkeyCommand::TriggerAction(PanelKeyAction::Ignore)
        );

        // AI Rewrite mode ignores Left/Right; Fallback allows Enter (Copy) and ignores Del/arrows.
        session.enter_ai_rewrite(1);
        assert_eq!(session.handle_key(HotkeyNavKey::Left), HotkeyCommand::None);
        assert_eq!(
            session.handle_key(HotkeyNavKey::Down),
            HotkeyCommand::StepVariant(1)
        );
        session.enter_fallback(1);
        assert_eq!(
            session.handle_key(HotkeyNavKey::Delete),
            HotkeyCommand::None
        );
        assert_eq!(session.handle_key(HotkeyNavKey::Up), HotkeyCommand::None);
        assert_eq!(
            session.handle_key(HotkeyNavKey::Enter),
            HotkeyCommand::TriggerAction(PanelKeyAction::Apply)
        );
        assert!(!session.is_active());
    }

    #[test]
    fn reconcile_underlines_keeps_matching_focus_advances_missing_and_exits() {
        let first = NavigableUnderline {
            field_id: 1,
            span_index: 0,
            start_utf16: 0,
            end_utf16: 3,
            anchor_rect: rect(10.0, 10.0, 20.0, 12.0),
        };
        let second = NavigableUnderline {
            field_id: 1,
            span_index: 1,
            start_utf16: 10,
            end_utf16: 13,
            anchor_rect: rect(60.0, 10.0, 20.0, 12.0),
        };
        let second_renumbered = NavigableUnderline {
            field_id: 1,
            span_index: 0,
            start_utf16: 10,
            end_utf16: 13,
            anchor_rect: rect(62.0, 10.0, 20.0, 12.0),
        };
        let third = NavigableUnderline {
            field_id: 1,
            span_index: 1,
            start_utf16: 20,
            end_utf16: 24,
            anchor_rect: rect(100.0, 10.0, 24.0, 12.0),
        };

        // KeepActive preserves awaiting_action and updates span_index/list.
        let mut session = HotkeySession::new();
        let _ = session.start_underlines(1, vec![first.clone(), second.clone()]);
        assert_eq!(
            session.handle_key(HotkeyNavKey::Right),
            HotkeyCommand::FocusUnderline(second.clone())
        );
        assert_eq!(
            session.handle_key(HotkeyNavKey::Enter),
            HotkeyCommand::TriggerAction(PanelKeyAction::Apply)
        );
        assert_eq!(
            session.reconcile_underlines(1, vec![second_renumbered.clone(), third.clone()]),
            UnderlinesRefreshOutcome::KeepActive(second_renumbered)
        );
        assert_eq!(
            session.handle_key(HotkeyNavKey::Enter),
            HotkeyCommand::None,
            "awaiting_action must be preserved on KeepActive"
        );

        // FocusUnderline advances to the next underline when active disappeared and resets awaiting_action.
        assert_eq!(
            session.reconcile_underlines(1, vec![first.clone(), third.clone()]),
            UnderlinesRefreshOutcome::FocusUnderline(third.clone())
        );
        assert_eq!(
            session.handle_key(HotkeyNavKey::Enter),
            HotkeyCommand::TriggerAction(PanelKeyAction::Apply),
            "awaiting_action must be cleared on FocusUnderline"
        );

        // FocusUnderline wraps to index 0 when only earlier underlines remain.
        assert_eq!(
            session.reconcile_underlines(1, vec![first.clone()]),
            UnderlinesRefreshOutcome::FocusUnderline(first)
        );

        // Exit when refreshed underlines are empty.
        assert_eq!(
            session.reconcile_underlines(1, Vec::new()),
            UnderlinesRefreshOutcome::Exit
        );
        assert!(!session.is_active());

        // Exit when field_id mismatches.
        let _ = session.start_underlines(1, vec![second]);
        assert_eq!(
            session.reconcile_underlines(2, vec![third]),
            UnderlinesRefreshOutcome::Exit
        );
        assert!(!session.is_active());
    }
}
