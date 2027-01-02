//! UI-independent `caret-keys` writer for Slack and marker-capable rich drafts.
//!
//! Aligns `AXValue`/tree text to `AXStringForTextMarkerRange`, diffs corrected
//! text into minimal localized trimmed hunks, refuses hunks overlapping mention
//! nodes, embedded objects (`U+FFFC`), or structural boundaries, walks AX text
//! markers to each hunk's end, places a collapsed length-0
//! `AXSelectedTextMarkerRange`, waits for it to settle, sends `CGEvent`
//! backspaces and chunked Unicode text, and restores the prior caret.
//!
//! Blocked or failed edits return [`CaretKeysOutcome::Fallback`] with a typed
//! [`RichFallbackReason`] so callers can route them cleanly to the floating fix
//! panel (`slacker-540`) without touching the clipboard or flashing a selection.

use std::thread;
use std::time::{Duration, Instant};

use objc2_application_services::{AXError as RawAxError, AXTextMarkerRange, AXUIElement};
use objc2_core_foundation::{CFArray, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGKeyCode, CGPreflightPostEventAccess,
};

use crate::ax::draft::{
    TextEdit, first_utf16_diff, normalize_raw_value, same_text_ignoring_bom, utf16_len,
    utf16_slice, word_edits,
};
use crate::ax::element::{
    children, copy_attr, copy_param, error_name, is_settable, set_attr, text_attr,
};
use crate::ax::focus::NODE_BUDGET;
use crate::ax::workspace::is_frontmost_bundle;

/// Virtual key code for Backspace/Delete (`kVK_Delete`).
const KEY_BACKSPACE: CGKeyCode = 0x33;
/// Virtual key code for Forward Delete (`kVK_ForwardDelete`).
const KEY_FORWARD_DELETE: CGKeyCode = 0x75;
/// UTF-16 code unit for Chromium's embedded-object placeholder (`U+FFFC`).
const PLACEHOLDER_UNIT: u16 = 0xFFFC;
/// UTF-16 code unit for zero-width no-break space / BOM (`U+FEFF`).
const BOM_UNIT: u16 = 0xFEFF;
/// UTF-16 code unit for Unicode line separator (`U+2028`).
const LINE_SEPARATOR_UNIT: u16 = 0x2028;
/// UTF-16 code unit for newline (`\n`).
const NEWLINE_UNIT: u16 = 0x000A;
/// Maximum depth walked when scanning the composer subtree for mentions.
const MAX_MENTION_DEPTH: usize = 8;
/// Default maximum UTF-16 code units sent in one Unicode `CGEvent`.
const DEFAULT_UNICODE_CHUNK_UNITS: usize = 20;

/// Modifier flags that could still be held from a global hotkey chord.
const HOTKEY_MODIFIER_MASK: CGEventFlags = CGEventFlags::from_bits_retain(
    CGEventFlags::MaskShift.bits()
        | CGEventFlags::MaskControl.bits()
        | CGEventFlags::MaskAlternate.bits()
        | CGEventFlags::MaskCommand.bits(),
);

/// Timing and chunking configuration for [`write_rich_draft`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CaretKeysConfig {
    /// Maximum wait for a collapsed `AXSelectedTextMarkerRange` caret to settle.
    pub(crate) settle_timeout: Duration,
    /// Maximum wait for the composer's marker string to reflect an applied hunk.
    pub(crate) text_wait_timeout: Duration,
    /// Maximum wait for Shift/Control/Option/Command modifiers (from the hotkey) to be released.
    pub(crate) modifier_wait: Duration,
    /// Sleep interval while polling caret settle, text arrival, or modifiers.
    pub(crate) poll_interval: Duration,
    /// Maximum UTF-16 code units per synthesized Unicode `CGEvent`.
    pub(crate) unicode_chunk_units: usize,
}

impl Default for CaretKeysConfig {
    fn default() -> Self {
        Self {
            settle_timeout: Duration::from_millis(500),
            text_wait_timeout: Duration::from_secs(1),
            modifier_wait: Duration::from_secs(2),
            poll_interval: Duration::from_millis(10),
            unicode_chunk_units: DEFAULT_UNICODE_CHUNK_UNITS,
        }
    }
}

/// Reasons a rich-draft `caret-keys` edit could not be applied in place and should
/// be routed to the floating fix panel (`slacker-540`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RichFallbackReason {
    /// A hunk overlapped a mention node (e.g. `@user`).
    MentionGuard { range: (usize, usize) },
    /// A hunk overlapped or removed/introduced an embedded object (`U+FFFC`).
    EmbeddedObject { range: Option<(usize, usize)> },
    /// A hunk crossed a paragraph, line-break, or structural boundary.
    StructureGuard { detail: String },
    /// AX text-marker alignment, walking, caret settle, focus, permission, or verification failed.
    MarkerOrFocusFailed { detail: String },
    /// The composer text changed between reading the snapshot and writing.
    StaleText,
}

/// Outcome of a `caret-keys` rich-draft write attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CaretKeysOutcome {
    /// Corrected text produced no effective changes; nothing was sent.
    Unchanged,
    /// Every hunk was applied and verified in place without touching the clipboard.
    Applied {
        hunks_applied: usize,
        caret_restored: bool,
    },
    /// Edit was blocked or stopped before completion; route to the floating fix panel.
    Fallback {
        reason: RichFallbackReason,
        hunks_applied: usize,
        total_hunks: usize,
    },
}

/// Snapshot of a rich draft captured before issuing the LLM request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RichDraftSnapshot {
    /// Bundle ID of the target app that must remain frontmost while typing.
    pub(crate) bundle_id: String,
    /// Draft text sent to the LLM (`AXValue`, tree text, or marker string).
    pub(crate) source_text: String,
    /// Live `AXStringForTextMarkerRange` captured alongside `source_text`.
    pub(crate) marker_text: String,
    /// Optional raw `AXValue` captured for freshness verification.
    pub(crate) ax_value: Option<String>,
    /// Mention ranges in UTF-16 offsets of `marker_text`.
    pub(crate) mention_ranges: Vec<(usize, usize)>,
    /// Embedded-object (`U+FFFC`) ranges in UTF-16 offsets of `marker_text`.
    pub(crate) placeholder_ranges: Vec<(usize, usize)>,
    /// Structural boundary UTF-16 offsets in `marker_text` (e.g. paragraph breaks).
    pub(crate) structural_boundaries: Vec<usize>,
}

/// Mapping from UTF-16 offsets of `source_text` to raw UTF-16 offsets of `marker_text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AlignedText {
    /// For each UTF-16 unit index `i` in `source_text`, its raw UTF-16 index in `marker_text`.
    unit_to_marker: Vec<usize>,
    /// Raw UTF-16 offset immediately past the last matched non-BOM unit in `marker_text`.
    content_end: usize,
    /// Whether `source_text` omitted `U+FFFC` placeholders present in `marker_text`.
    pub(crate) omitted_placeholders: bool,
    /// Whether `marker_text` omitted structural line breaks present in `source_text`.
    pub(crate) omitted_line_breaks: bool,
    /// Sorted, deduplicated raw UTF-16 offsets in `marker_text` where one or more
    /// structural line breaks from `source_text` were skipped.
    omitted_break_marker_offsets: Vec<usize>,
}

impl AlignedText {
    /// Returns the raw UTF-16 marker offset for a `source_text` span `(start, end)`.
    ///
    /// Returns `Err(RichFallbackReason::EmbeddedObject)` when a pure insertion falls
    /// across an omitted `U+FFFC` placeholder gap whose side cannot be determined safely.
    pub(super) fn map_span(
        &self,
        start: usize,
        end: usize,
        marker_units: &[u16],
    ) -> Result<(usize, usize), RichFallbackReason> {
        if start < end {
            let Some(&marker_start) = self.unit_to_marker.get(start) else {
                return Err(RichFallbackReason::MarkerOrFocusFailed {
                    detail: format!("edit start {start} outside aligned source text"),
                });
            };
            let Some(&last_unit) = self.unit_to_marker.get(end - 1) else {
                return Err(RichFallbackReason::MarkerOrFocusFailed {
                    detail: format!("edit end {end} outside aligned source text"),
                });
            };
            return Ok((marker_start, last_unit + 1));
        }

        // Pure insertion (`start == end`).
        if start == 0 {
            let Some(&first) = self.unit_to_marker.first() else {
                return Ok((self.content_end, self.content_end));
            };
            if self.omitted_placeholders && contains_placeholder(marker_units, 0, first) {
                let pos = first_placeholder(marker_units, 0, first);
                return Err(RichFallbackReason::EmbeddedObject {
                    range: pos.map(|p| (p, p + 1)),
                });
            }
            return Ok((first, first));
        }
        if start >= self.unit_to_marker.len() {
            if self.omitted_line_breaks
                && self
                    .omitted_break_marker_offsets
                    .contains(&self.content_end)
            {
                return Err(RichFallbackReason::StructureGuard {
                    detail: format!(
                        "pure insertion after trailing omitted line break at marker offset {}",
                        self.content_end
                    ),
                });
            }
            return Ok((self.content_end, self.content_end));
        }
        let prev_end = self.unit_to_marker[start - 1] + 1;
        let next_start = self.unit_to_marker[start];
        if next_start < prev_end {
            if marker_units.get(next_start) == Some(&PLACEHOLDER_UNIT) {
                return Err(RichFallbackReason::EmbeddedObject {
                    range: Some((next_start, next_start + 1)),
                });
            }
            if self.omitted_line_breaks && self.omitted_break_marker_offsets.contains(&next_start) {
                return Err(RichFallbackReason::StructureGuard {
                    detail: format!(
                        "pure insertion at paragraph start (marker offset {next_start}) is ambiguous when line breaks are omitted"
                    ),
                });
            }
            return Ok((next_start, next_start));
        }
        if self.omitted_placeholders && contains_placeholder(marker_units, prev_end, next_start) {
            let pos = first_placeholder(marker_units, prev_end, next_start);
            return Err(RichFallbackReason::EmbeddedObject {
                range: pos.map(|p| (p, p + 1)),
            });
        }
        Ok((prev_end, prev_end))
    }
}

/// Which side of a hunk the caret is placed on and which delete key is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeleteDirection {
    /// Place caret at `hunk.end` and send Backspace (`kVK_Delete`, `0x33`).
    Backward,
    /// Place caret at `hunk.start` and send Forward Delete (`kVK_ForwardDelete`, `0x75`).
    Forward,
}

/// One minimal localized edit hunk in raw UTF-16 offsets of `marker_text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CaretKeysHunk {
    /// Start UTF-16 offset in `marker_text`.
    pub(crate) start: usize,
    /// End UTF-16 offset in `marker_text`.
    pub(crate) end: usize,
    /// Number of delete presses needed to remove `marker_text[start..end]`.
    pub(crate) delete_chars: usize,
    /// Minimal replacement text typed after deleting.
    pub(crate) replacement: String,
    /// Caret anchor side and delete key direction for this hunk.
    pub(crate) delete_direction: DeleteDirection,
}

/// Result of verifying `AXValue`/tree text against `marker_text` during a live write.
#[derive(Clone, Debug, PartialEq, Eq)]
enum MarkerCheck {
    Fresh,
    Stale,
}

/// Aligns `source_text` (`AXValue` or tree text) to `marker_text` (`AXStringForTextMarkerRange`).
///
/// Ignores `U+FEFF` (which Slack can drop or keep across edits) and treats `U+2028` and `\n`
/// as equivalent 1-unit line breaks. If strict alignment fails and `marker_text` contains
/// `U+FFFC` placeholders omitted from `source_text`, retries allowing those placeholders
/// to be skipped while keeping raw marker offsets intact.
///
/// # Errors
///
/// Returns [`RichFallbackReason::MarkerOrFocusFailed`] if `source_text` cannot be aligned
/// unambiguously to `marker_text`.
pub(crate) fn align_text_to_marker(
    source_text: &str,
    marker_text: &str,
) -> Result<AlignedText, RichFallbackReason> {
    let normalized_source = if marker_text.is_empty() {
        normalize_raw_value(source_text)
    } else {
        source_text
    };
    let source_units: Vec<u16> = normalized_source.encode_utf16().collect();
    let marker_units: Vec<u16> = marker_text.encode_utf16().collect();

    if let Some(aligned) = try_align(&source_units, &marker_units, PlaceholderMode::Match) {
        return Ok(aligned);
    }
    if marker_units.contains(&PLACEHOLDER_UNIT) {
        if let Some(aligned) =
            try_align(&source_units, &marker_units, PlaceholderMode::AllowOmitted)
        {
            return Ok(aligned);
        }
        if let Some(aligned) = try_align(
            &source_units,
            &marker_units,
            PlaceholderMode::AllowLineBreakSubstituted,
        ) {
            return Ok(aligned);
        }
    }

    let source_breaks = source_units
        .iter()
        .filter(|&&unit| is_structural_unit(unit))
        .count();
    let marker_breaks = marker_units
        .iter()
        .filter(|&&unit| is_structural_unit(unit))
        .count();
    if source_breaks > marker_breaks
        && let Some(aligned) = try_align(
            &source_units,
            &marker_units,
            PlaceholderMode::AllowOmittedLineBreaks,
        )
    {
        return Ok(aligned);
    }

    let diff = first_utf16_diff(&source_units, &marker_units);
    let src_unit = diff
        .and_then(|idx| source_units.get(idx))
        .map(|u| format!("0x{u:04X}"));
    let mrk_unit = diff
        .and_then(|idx| marker_units.get(idx))
        .map(|u| format!("0x{u:04X}"));
    Err(RichFallbackReason::MarkerOrFocusFailed {
        detail: format!(
            "source text ({} units) does not align to marker string ({} units, first diff: {diff:?}, src: {src_unit:?}, mrk: {mrk_unit:?})",
            source_units.len(),
            marker_units.len()
        ),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaceholderMode {
    Match,
    AllowOmitted,
    AllowLineBreakSubstituted,
    AllowOmittedLineBreaks,
}

fn count_leading_structural(units: &[u16], start: usize) -> usize {
    units
        .get(start..)
        .unwrap_or_default()
        .iter()
        .take_while(|&&unit| is_structural_unit(unit))
        .count()
}

fn try_align(
    source_units: &[u16],
    marker_units: &[u16],
    mode: PlaceholderMode,
) -> Option<AlignedText> {
    let mut unit_to_marker = Vec::with_capacity(source_units.len());
    let mut si = 0;
    let mut mi = 0;
    let mut content_end = 0;
    let mut skipped_placeholder = false;
    let mut omitted_line_breaks = false;
    let mut omitted_break_marker_offsets: Vec<usize> = Vec::new();

    loop {
        while source_units.get(si) == Some(&BOM_UNIT) {
            // Map BOM units to the current marker position so indices stay dense.
            unit_to_marker.push(mi);
            si += 1;
        }
        while marker_units.get(mi) == Some(&BOM_UNIT) {
            mi += 1;
        }
        if mode == PlaceholderMode::AllowOmitted {
            while marker_units.get(mi) == Some(&PLACEHOLDER_UNIT) {
                skipped_placeholder = true;
                mi += 1;
            }
        } else if mode == PlaceholderMode::AllowOmittedLineBreaks {
            if marker_units.get(mi) == Some(&PLACEHOLDER_UNIT) {
                skipped_placeholder = true;
                mi += 1;
                continue;
            }
            if source_units
                .get(si)
                .is_some_and(|&unit| is_structural_unit(unit))
                && !marker_units
                    .get(mi)
                    .is_some_and(|&unit| is_structural_unit(unit))
            {
                omitted_line_breaks = true;
                if omitted_break_marker_offsets.last() != Some(&mi) {
                    omitted_break_marker_offsets.push(mi);
                }
                unit_to_marker.push(mi);
                si += 1;
                continue;
            }
        } else if mode == PlaceholderMode::AllowLineBreakSubstituted
            && marker_units.get(mi) == Some(&PLACEHOLDER_UNIT)
        {
            let ph_mi = mi;
            skipped_placeholder = true;
            while matches!(marker_units.get(mi), Some(&(PLACEHOLDER_UNIT | BOM_UNIT))) {
                mi += 1;
            }
            let marker_breaks = count_leading_structural(marker_units, mi);
            let source_breaks = count_leading_structural(source_units, si);
            let consumed = source_breaks.saturating_sub(marker_breaks);
            for _ in 0..consumed {
                unit_to_marker.push(ph_mi);
                si += 1;
            }
            if consumed > 0 {
                content_end = mi;
            }
            continue;
        }

        match (source_units.get(si), marker_units.get(mi)) {
            (Some(&src), Some(&mrk)) if units_align_equal(src, mrk) => {
                unit_to_marker.push(mi);
                content_end = mi + 1;
                si += 1;
                mi += 1;
            }
            (None, None) => {
                return Some(AlignedText {
                    unit_to_marker,
                    content_end,
                    omitted_placeholders: skipped_placeholder,
                    omitted_line_breaks,
                    omitted_break_marker_offsets,
                });
            }
            _ => return None,
        }
    }
}

fn units_align_equal(left: u16, right: u16) -> bool {
    left == right
        || (left == LINE_SEPARATOR_UNIT && right == NEWLINE_UNIT)
        || (left == NEWLINE_UNIT && right == LINE_SEPARATOR_UNIT)
}

/// Returns one-unit protected ranges for every `U+FFFC` in `text` (UTF-16 offsets).
pub(crate) fn collect_placeholder_ranges(text: &str) -> Vec<(usize, usize)> {
    text.encode_utf16()
        .enumerate()
        .filter(|&(_, unit)| unit == PLACEHOLDER_UNIT)
        .map(|(index, _)| (index, index + 1))
        .collect()
}

/// Verifies that the live marker string and optional `AXValue` still match `snapshot`.
///
/// # Errors
///
/// Returns [`RichFallbackReason::StaleText`] on any mismatch (ignoring `U+FEFF`).
pub(crate) fn verify_snapshot_freshness(
    snapshot: &RichDraftSnapshot,
    live_marker_text: &str,
    live_ax_value: Option<&str>,
) -> Result<(), RichFallbackReason> {
    if !same_text_ignoring_bom(live_marker_text, &snapshot.marker_text) {
        return Err(RichFallbackReason::StaleText);
    }
    if let (Some(expected_ax), Some(live_ax)) = (snapshot.ax_value.as_deref(), live_ax_value)
        && !same_text_ignoring_bom(live_ax, expected_ax)
    {
        return Err(RichFallbackReason::StaleText);
    }
    Ok(())
}

/// Trims any common UTF-16 prefix and suffix between `orig_units[edit.start..edit.end]`
/// and `edit.replacement` without splitting UTF-16 surrogate pairs.
///
/// Returns `None` if trimming reduces the edit to a no-op.
pub(crate) fn trim_hunk(orig_units: &[u16], edit: &TextEdit) -> Option<CaretKeysHunk> {
    let orig = orig_units.get(edit.start..edit.end)?;
    let repl: Vec<u16> = edit.replacement.encode_utf16().collect();

    let mut prefix = 0;
    while prefix < orig.len() && prefix < repl.len() && orig[prefix] == repl[prefix] {
        prefix += 1;
    }
    if prefix > 0 && is_high_surrogate(orig[prefix - 1]) {
        prefix -= 1;
    }

    let mut suffix = 0;
    let remaining_orig = orig.len() - prefix;
    let remaining_repl = repl.len() - prefix;
    while suffix < remaining_orig
        && suffix < remaining_repl
        && orig[orig.len() - 1 - suffix] == repl[repl.len() - 1 - suffix]
    {
        suffix += 1;
    }
    if suffix > 0 && is_low_surrogate(orig[orig.len() - suffix]) {
        suffix -= 1;
    }

    let start = edit.start + prefix;
    let end = edit.end - suffix;
    let replacement = String::from_utf16_lossy(&repl[prefix..repl.len() - suffix]);
    if start == end && replacement.is_empty() {
        return None;
    }
    let delete_chars = utf16_slice(orig_units, start, end).chars().count();
    Some(CaretKeysHunk {
        start,
        end,
        delete_chars,
        replacement,
        delete_direction: DeleteDirection::Backward,
    })
}

/// Computes minimal localized, trimmed, guard-checked hunks in raw `marker_text` offsets.
///
/// # Errors
///
/// Returns [`RichFallbackReason`] if alignment fails, structural boundaries or line breaks
/// change, or any hunk overlaps a mention node or embedded object (`U+FFFC`).
pub(crate) fn plan_caret_keys_hunks(
    snapshot: &RichDraftSnapshot,
    corrected: &str,
) -> Result<Vec<CaretKeysHunk>, RichFallbackReason> {
    let aligned = align_text_to_marker(&snapshot.source_text, &snapshot.marker_text)?;
    let source_text = if snapshot.marker_text.is_empty() {
        normalize_raw_value(&snapshot.source_text)
    } else {
        snapshot.source_text.as_str()
    };
    let marker_units: Vec<u16> = snapshot.marker_text.encode_utf16().collect();
    let source_units: Vec<u16> = source_text.encode_utf16().collect();

    if same_text_ignoring_bom(source_text, corrected) {
        return Ok(Vec::new());
    }

    // Refuse structural line-break changes before diffing.
    let source_breaks = line_break_count(source_text);
    let corrected_breaks = line_break_count(corrected);
    if source_breaks != corrected_breaks {
        return Err(RichFallbackReason::StructureGuard {
            detail: format!("line break count changed from {source_breaks} to {corrected_breaks}"),
        });
    }

    // Whole-draft deletion is unsafe for in-place caret-keys.
    if !source_text.is_empty() && corrected.is_empty() {
        return Err(RichFallbackReason::StructureGuard {
            detail: "corrected text cleared the entire draft".to_owned(),
        });
    }

    // `word_edits` treats U+FFFC as a word break, so detect added/dropped placeholders directly.
    let corrected_placeholders = count_placeholders(corrected);
    if aligned.omitted_placeholders {
        if corrected_placeholders > 0 {
            return Err(RichFallbackReason::EmbeddedObject { range: None });
        }
    } else {
        let source_placeholders = count_placeholders(source_text);
        if source_placeholders != corrected_placeholders {
            return Err(RichFallbackReason::EmbeddedObject {
                range: snapshot.placeholder_ranges.first().copied(),
            });
        }
    }

    let raw_edits = word_edits(source_text, corrected);
    let mut hunks = Vec::with_capacity(raw_edits.len());
    for raw in raw_edits {
        let (raw_marker_start, raw_marker_end) =
            aligned.map_span(raw.start, raw.end, &marker_units)?;
        let Some(trimmed_source) = trim_hunk(&source_units, &raw) else {
            continue;
        };
        let (start, end) =
            aligned.map_span(trimmed_source.start, trimmed_source.end, &marker_units)?;
        if aligned.omitted_line_breaks
            && source_units
                .get(trimmed_source.start..trimmed_source.end)
                .is_some_and(|slice| slice.iter().any(|&unit| is_structural_unit(unit)))
        {
            return Err(RichFallbackReason::StructureGuard {
                detail: format!("hunk {start}..{end} crosses an omitted line break"),
            });
        }
        let (start, end, replacement, delete_direction) =
            if aligned.omitted_line_breaks && aligned.omitted_break_marker_offsets.contains(&end) {
                adjust_hunk_for_omitted_breaks(
                    &aligned,
                    &source_units,
                    &marker_units,
                    &trimmed_source,
                    start,
                    end,
                )?
            } else {
                (
                    start,
                    end,
                    trimmed_source.replacement,
                    DeleteDirection::Backward,
                )
            };
        let deleted = utf16_slice(&marker_units, start, end);
        // Never send a delete solely to strip an invisible U+FEFF BOM.
        if replacement.is_empty()
            && !deleted.is_empty()
            && deleted.encode_utf16().all(|unit| unit == BOM_UNIT)
        {
            continue;
        }
        let hunk = CaretKeysHunk {
            start,
            end,
            delete_chars: deleted.chars().count(),
            replacement,
            delete_direction,
        };
        if hunk.start == hunk.end && hunk.replacement.is_empty() {
            continue;
        }
        check_hunk_guards(
            &hunk,
            (raw_marker_start, raw_marker_end),
            &marker_units,
            snapshot,
        )?;
        hunks.push(hunk);
    }

    Ok(hunks)
}

/// Avoids placing a collapsed caret on an omitted-break marker offset where Chromium
/// anchors to the next paragraph's start (`<p2>, offset 0`).
fn adjust_hunk_for_omitted_breaks(
    aligned: &AlignedText,
    source_units: &[u16],
    marker_units: &[u16],
    trimmed_source: &CaretKeysHunk,
    mut start: usize,
    end: usize,
) -> Result<(usize, usize, String, DeleteDirection), RichFallbackReason> {
    let mut replacement = trimmed_source.replacement.clone();
    if start == end {
        // Pure insertion right before an omitted break: widen 1 scalar left and use
        // Forward Delete from strictly inside this paragraph.
        let mut prev_start = trimmed_source.start.saturating_sub(1);
        if prev_start < trimmed_source.start
            && prev_start > 0
            && source_units
                .get(prev_start)
                .copied()
                .is_some_and(is_low_surrogate)
            && source_units
                .get(prev_start - 1)
                .copied()
                .is_some_and(is_high_surrogate)
        {
            prev_start -= 1;
        }
        let can_widen = prev_start < trimmed_source.start
            && source_units
                .get(prev_start..trimmed_source.start)
                .is_some_and(|slice| {
                    !slice.is_empty() && !slice.iter().any(|&unit| is_structural_unit(unit))
                });
        if !can_widen {
            return Err(RichFallbackReason::StructureGuard {
                detail: format!(
                    "pure insertion before omitted line break at marker offset {end} cannot widen left"
                ),
            });
        }
        let (widened_start, _) = aligned.map_span(prev_start, trimmed_source.end, marker_units)?;
        let prefix_text = utf16_slice(source_units, prev_start, trimmed_source.start);
        start = widened_start;
        replacement.insert_str(0, &prefix_text);
    }
    if aligned.omitted_break_marker_offsets.contains(&start) {
        return Err(RichFallbackReason::StructureGuard {
            detail: format!(
                "hunk {start}..{end} spans an entire paragraph between omitted line breaks"
            ),
        });
    }
    Ok((start, end, replacement, DeleteDirection::Forward))
}

fn check_hunk_guards(
    hunk: &CaretKeysHunk,
    raw_range: (usize, usize),
    marker_units: &[u16],
    snapshot: &RichDraftSnapshot,
) -> Result<(), RichFallbackReason> {
    if contains_structural_break(&hunk.replacement) {
        return Err(RichFallbackReason::StructureGuard {
            detail: format!(
                "replacement at {}..{} contains a line break",
                hunk.start, hunk.end
            ),
        });
    }
    let deleted = utf16_slice(marker_units, hunk.start, hunk.end);
    if contains_structural_break(&deleted) {
        return Err(RichFallbackReason::StructureGuard {
            detail: format!("hunk {}..{} crosses a line break", hunk.start, hunk.end),
        });
    }
    if hunk
        .replacement
        .encode_utf16()
        .any(|u| u == PLACEHOLDER_UNIT)
    {
        return Err(RichFallbackReason::EmbeddedObject {
            range: Some((hunk.start, hunk.end)),
        });
    }
    if let Some(&range) = snapshot
        .mention_ranges
        .iter()
        .find(|&&protected| hunk_overlaps(hunk, raw_range, protected))
    {
        return Err(RichFallbackReason::MentionGuard { range });
    }
    if let Some(&range) = snapshot
        .placeholder_ranges
        .iter()
        .find(|&&protected| hunk_overlaps(hunk, raw_range, protected))
    {
        return Err(RichFallbackReason::EmbeddedObject { range: Some(range) });
    }
    if hunk.start < hunk.end
        && snapshot
            .structural_boundaries
            .iter()
            .any(|&boundary| hunk.start <= boundary && boundary < hunk.end)
    {
        return Err(RichFallbackReason::StructureGuard {
            detail: format!(
                "hunk {}..{} crosses a structural boundary",
                hunk.start, hunk.end
            ),
        });
    }
    Ok(())
}

/// Returns `true` when `hunk` overlaps `protected` (or inserts at a protected node's
/// interior or at an edge belonging to an overlapping raw word edit).
fn hunk_overlaps(
    hunk: &CaretKeysHunk,
    raw_range: (usize, usize),
    protected: (usize, usize),
) -> bool {
    let (from, to) = protected;
    if hunk.start < hunk.end {
        return hunk.start < to && from < hunk.end;
    }
    let pos = hunk.start;
    let strictly_inside = pos > from && pos < to;
    let raw_overlaps = raw_range.0 < to && from < raw_range.1;
    let at_edge_of_overlapping_raw = raw_overlaps && (pos == from || pos == to);
    strictly_inside || at_edge_of_overlapping_raw
}

/// Adjusts a pre-edit UTF-16 caret offset for ascending, non-overlapping `hunks`
/// applied from last to first.
pub(crate) fn adjust_caret_offset(mut caret: usize, hunks: &[CaretKeysHunk]) -> usize {
    for hunk in hunks.iter().rev() {
        let repl_len = utf16_len(&hunk.replacement);
        if caret >= hunk.end {
            caret = caret.saturating_sub(hunk.end.saturating_sub(hunk.start)) + repl_len;
        } else if caret > hunk.start {
            caret = hunk.start + repl_len;
        }
    }
    caret
}

/// Splits `text` into UTF-16 chunks of at most `max_units` code units without
/// splitting surrogate pairs.
pub(crate) fn utf16_chunks(text: &str, max_units: usize) -> Vec<Vec<u16>> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.is_empty() {
        return Vec::new();
    }
    let limit = max_units.max(2);
    let mut chunks = Vec::new();
    let mut offset = 0;
    while offset < units.len() {
        let mut end = (offset + limit).min(units.len());
        if end < units.len() && is_high_surrogate(units[end - 1]) {
            end -= 1;
        }
        chunks.push(units[offset..end].to_vec());
        offset = end;
    }
    chunks
}

/// Captures a [`RichDraftSnapshot`] from a live composer element.
///
/// # Errors
///
/// Returns [`RichFallbackReason::MarkerOrFocusFailed`] if text markers are unreadable
/// or `AXSelectedTextMarkerRange` is not settable, or if `source_text` cannot align
/// to the marker string.
pub(crate) fn capture_rich_snapshot(
    composer: &AXUIElement,
    bundle_id: &str,
    source_text: &str,
    ax_value: Option<String>,
) -> Result<RichDraftSnapshot, RichFallbackReason> {
    if is_settable(composer, "AXSelectedTextMarkerRange") != Ok(true) {
        return Err(RichFallbackReason::MarkerOrFocusFailed {
            detail: "AXSelectedTextMarkerRange is not settable".to_owned(),
        });
    }
    let marker_text =
        read_marker_text(composer).ok_or_else(|| RichFallbackReason::MarkerOrFocusFailed {
            detail: "AXStringForTextMarkerRange is unreadable".to_owned(),
        })?;
    let _ = align_text_to_marker(source_text, &marker_text)?;
    let placeholder_ranges = collect_placeholder_ranges(&marker_text);
    let mention_ranges = collect_mention_ranges(composer, &marker_text);
    let structural_boundaries = collect_structural_boundaries(&marker_text);
    Ok(RichDraftSnapshot {
        bundle_id: bundle_id.to_owned(),
        source_text: source_text.to_owned(),
        marker_text,
        ax_value,
        mention_ranges,
        placeholder_ranges,
        structural_boundaries,
    })
}

/// Applies a corrected draft to a live rich composer via `caret-keys`.
///
/// Verifies snapshot freshness, computes minimal trimmed hunks, refuses any hunk
/// overlapping mentions, `U+FFFC` placeholders, or structural boundaries, checks
/// each hunk via `AXStringForTextMarkerRange` without selecting, walks markers to
/// each hunk's end, sets a length-0 collapsed caret, waits for it to settle, sends
/// `CGEvent` backspaces and chunked Unicode text, and restores the prior caret.
pub(crate) fn write_rich_draft(
    composer: &AXUIElement,
    snapshot: &RichDraftSnapshot,
    corrected: &str,
    config: CaretKeysConfig,
) -> CaretKeysOutcome {
    let hunks = match prepare_write_plan(composer, snapshot, corrected) {
        Ok(hunks) if hunks.is_empty() => return CaretKeysOutcome::Unchanged,
        Ok(hunks) => hunks,
        Err(reason) => {
            return CaretKeysOutcome::Fallback {
                reason,
                hunks_applied: 0,
                total_hunks: 0,
            };
        }
    };
    let total_hunks = hunks.len();

    let mut expected_units: Vec<u16> = snapshot.marker_text.encode_utf16().collect();
    let initial_table = match verify_hunks_via_markers(composer, &hunks, &expected_units) {
        Ok(table) => table,
        Err(reason) => {
            return CaretKeysOutcome::Fallback {
                reason,
                hunks_applied: 0,
                total_hunks,
            };
        }
    };

    let initial_caret = current_marker_caret(composer, &initial_table);
    let _global_hotkey_pause = crate::hotkey::GlobalHotkeyPauseGuard::pause_all();
    let mut applied = 0;

    for (step, hunk) in hunks.iter().rev().enumerate() {
        let table_hint = (step == 0).then_some(initial_table.as_slice());
        if let Err(reason) = apply_single_hunk(
            composer,
            snapshot,
            hunk,
            &mut expected_units,
            table_hint,
            config,
        ) {
            return CaretKeysOutcome::Fallback {
                reason,
                hunks_applied: applied,
                total_hunks,
            };
        }
        applied += 1;
    }

    let caret_restored = restore_marker_caret(
        composer,
        initial_caret,
        &hunks,
        expected_units.len(),
        config,
    );
    CaretKeysOutcome::Applied {
        hunks_applied: applied,
        caret_restored,
    }
}

fn prepare_write_plan(
    composer: &AXUIElement,
    snapshot: &RichDraftSnapshot,
    corrected: &str,
) -> Result<Vec<CaretKeysHunk>, RichFallbackReason> {
    let Some(live_marker) = read_marker_text(composer) else {
        return Err(RichFallbackReason::MarkerOrFocusFailed {
            detail: "AXStringForTextMarkerRange is unreadable".to_owned(),
        });
    };
    let live_ax = snapshot
        .ax_value
        .as_ref()
        .and_then(|_| text_attr(composer, "AXValue"));
    verify_snapshot_freshness(snapshot, &live_marker, live_ax.as_deref())?;
    let hunks = plan_caret_keys_hunks(snapshot, corrected)?;
    if hunks.is_empty() {
        return Ok(hunks);
    }
    if !CGPreflightPostEventAccess() {
        return Err(RichFallbackReason::MarkerOrFocusFailed {
            detail: "Accessibility event-posting permission unavailable".to_owned(),
        });
    }
    if is_settable(composer, "AXSelectedTextMarkerRange") != Ok(true) {
        return Err(RichFallbackReason::MarkerOrFocusFailed {
            detail: "AXSelectedTextMarkerRange is not settable".to_owned(),
        });
    }
    Ok(hunks)
}

/// Pass 1 (flash-free): builds the initial marker table and verifies every hunk's
/// marker slice via `AXStringForTextMarkerRange` without selecting anything.
fn verify_hunks_via_markers(
    composer: &AXUIElement,
    hunks: &[CaretKeysHunk],
    expected_units: &[u16],
) -> Result<MarkerTable, RichFallbackReason> {
    let table = build_marker_table(composer, expected_units.len())
        .map_err(|detail| RichFallbackReason::MarkerOrFocusFailed { detail })?;
    for hunk in hunks.iter().rev() {
        let expected_slice = utf16_slice(expected_units, hunk.start, hunk.end);
        match marker_span_text(composer, &table, hunk.start, hunk.end) {
            Ok(actual) if same_text_ignoring_bom(&actual, &expected_slice) => {}
            Ok(actual) => {
                return Err(RichFallbackReason::MarkerOrFocusFailed {
                    detail: format!(
                        "marker span {}..{} read {actual:?}, expected {expected_slice:?}",
                        hunk.start, hunk.end
                    ),
                });
            }
            Err(status) => {
                return Err(RichFallbackReason::MarkerOrFocusFailed {
                    detail: format!(
                        "marker verify {}..{} failed: {}",
                        hunk.start,
                        hunk.end,
                        error_name(status)
                    ),
                });
            }
        }
    }
    Ok(table)
}

fn apply_single_hunk(
    composer: &AXUIElement,
    snapshot: &RichDraftSnapshot,
    hunk: &CaretKeysHunk,
    expected_units: &mut Vec<u16>,
    table_hint: Option<&[Option<CFRetained<CFType>>]>,
    config: CaretKeysConfig,
) -> Result<(), RichFallbackReason> {
    if !is_frontmost_bundle(&snapshot.bundle_id) {
        return Err(RichFallbackReason::MarkerOrFocusFailed {
            detail: format!("{} is no longer frontmost", snapshot.bundle_id),
        });
    }
    let expected_now = String::from_utf16_lossy(expected_units);
    if verify_live_marker(composer, &expected_now) == MarkerCheck::Stale {
        return Err(RichFallbackReason::StaleText);
    }

    let caret_offset = match hunk.delete_direction {
        DeleteDirection::Backward => hunk.end,
        DeleteDirection::Forward => hunk.start,
    };

    // Reuse the pre-mutation table for the first hunk; walk fresh markers after
    // each DOM edit so Chromium opaque node IDs never go stale.
    let marker_pair = match table_hint {
        Some(table) => doc_start_from_table(table)
            .and_then(|start| table_marker(table, caret_offset).map(|end| (start, end))),
        None => walk_marker_to_offset(composer, caret_offset, expected_units.len()),
    };
    let (doc_start, caret_marker) =
        marker_pair.map_err(|detail| RichFallbackReason::MarkerOrFocusFailed { detail })?;

    set_collapsed_caret(
        composer,
        &doc_start,
        &caret_marker,
        caret_offset,
        config.settle_timeout,
        config.poll_interval,
    )
    .map_err(|detail| RichFallbackReason::MarkerOrFocusFailed { detail })?;

    post_deletes_and_unicode(
        &snapshot.bundle_id,
        hunk.delete_chars,
        hunk.delete_direction,
        &hunk.replacement,
        config,
    )
    .map_err(|detail| RichFallbackReason::MarkerOrFocusFailed { detail })?;

    let repl_units: Vec<u16> = hunk.replacement.encode_utf16().collect();
    let end = hunk.end.min(expected_units.len());
    let start = hunk.start.min(end);
    expected_units.splice(start..end, repl_units);
    let expected_after = String::from_utf16_lossy(expected_units);

    if !poll_marker_text(
        composer,
        &expected_after,
        config.text_wait_timeout,
        config.poll_interval,
    ) {
        let live_units = read_marker_text(composer).as_deref().map(utf16_len);
        return Err(RichFallbackReason::MarkerOrFocusFailed {
            detail: format!(
                "composer text did not reflect hunk {}..{} within {:?} (expected {} units, live {:?} units)",
                hunk.start,
                hunk.end,
                config.text_wait_timeout,
                expected_units.len(),
                live_units
            ),
        });
    }
    Ok(())
}

fn restore_marker_caret(
    composer: &AXUIElement,
    initial_caret: Option<usize>,
    hunks: &[CaretKeysHunk],
    max_length: usize,
    config: CaretKeysConfig,
) -> bool {
    let Some(orig_caret) = initial_caret else {
        return false;
    };
    let target = adjust_caret_offset(orig_caret, hunks);
    walk_marker_to_offset(composer, target, max_length)
        .and_then(|(doc_start, marker)| {
            set_collapsed_caret(
                composer,
                &doc_start,
                &marker,
                target,
                config.settle_timeout,
                config.poll_interval,
            )
        })
        .is_ok()
}

/// Reads the composer's text as exposed by `AXStringForTextMarkerRange`.
pub(crate) fn read_marker_text(composer: &AXUIElement) -> Option<String> {
    let whole = copy_param(composer, "AXTextMarkerRangeForUIElement", composer).ok()?;
    copy_param(composer, "AXStringForTextMarkerRange", &whole)
        .ok()?
        .downcast::<CFString>()
        .ok()
        .map(|text| text.to_string())
}

fn verify_live_marker(composer: &AXUIElement, expected: &str) -> MarkerCheck {
    match read_marker_text(composer) {
        Some(live) if same_text_ignoring_bom(&live, expected) => MarkerCheck::Fresh,
        _ => MarkerCheck::Stale,
    }
}

fn poll_marker_text(
    composer: &AXUIElement,
    expected: &str,
    timeout: Duration,
    poll_interval: Duration,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if verify_live_marker(composer, expected) == MarkerCheck::Fresh {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(poll_interval);
    }
}

type MarkerTable = Vec<Option<CFRetained<CFType>>>;

fn doc_start_from_table(
    table: &[Option<CFRetained<CFType>>],
) -> Result<CFRetained<CFType>, String> {
    table
        .first()
        .and_then(Option::as_ref)
        .cloned()
        .ok_or_else(|| "missing start text marker".to_owned())
}

fn table_marker(
    table: &[Option<CFRetained<CFType>>],
    offset: usize,
) -> Result<CFRetained<CFType>, String> {
    table
        .get(offset)
        .and_then(Option::as_ref)
        .cloned()
        .ok_or_else(|| format!("missing text marker for offset {offset}"))
}

pub(super) fn doc_start_marker(composer: &AXUIElement) -> Result<CFRetained<CFType>, RawAxError> {
    let whole = copy_param(composer, "AXTextMarkerRangeForUIElement", composer)?
        .downcast::<AXTextMarkerRange>()
        .map_err(|_| RawAxError::NoValue)?;
    // SAFETY: `whole` is a live `AXTextMarkerRange` retained by `CFRetained`.
    let start = unsafe { whole.start_marker() };
    Ok(start.into())
}

/// Walks from the composer's start marker via `AXNextTextMarkerForTextMarker` to build
/// a marker lookup table indexed by UTF-16 offset in the marker string.
fn build_marker_table(composer: &AXUIElement, length: usize) -> Result<MarkerTable, String> {
    let start = doc_start_marker(composer)
        .map_err(|status| format!("start marker unavailable: {}", error_name(status)))?;
    let mut table: MarkerTable = vec![None; length + 1];
    let mut current = start.clone();
    for _ in 0..=length.saturating_mul(2).saturating_add(8) {
        let Some(covered) = marker_offset(composer, &start, &current) else {
            break;
        };
        if covered > length {
            break;
        }
        if table[covered].is_none() {
            table[covered] = Some(current.clone());
        }
        if covered == length {
            break;
        }
        let Ok(next) = copy_param(composer, "AXNextTextMarkerForTextMarker", &current) else {
            break;
        };
        current = next;
    }
    Ok(table)
}

/// Walks from the composer's start marker until reaching `target_offset` UTF-16 units.
fn walk_marker_to_offset(
    composer: &AXUIElement,
    target_offset: usize,
    max_length: usize,
) -> Result<(CFRetained<CFType>, CFRetained<CFType>), String> {
    let start = doc_start_marker(composer)
        .map_err(|status| format!("start marker unavailable: {}", error_name(status)))?;
    let mut current = start.clone();
    for _ in 0..=max_length.saturating_mul(2).saturating_add(8) {
        let Some(covered) = marker_offset(composer, &start, &current) else {
            break;
        };
        if covered == target_offset {
            return Ok((start, current));
        }
        if covered > target_offset || covered > max_length {
            break;
        }
        let Ok(next) = copy_param(composer, "AXNextTextMarkerForTextMarker", &current) else {
            break;
        };
        current = next;
    }
    Err(format!(
        "could not walk text marker to offset {target_offset}"
    ))
}

fn marker_span_text(
    composer: &AXUIElement,
    table: &[Option<CFRetained<CFType>>],
    start: usize,
    end: usize,
) -> Result<String, RawAxError> {
    let from = table
        .get(start)
        .and_then(Option::as_ref)
        .ok_or(RawAxError::NoValue)?;
    let to = table
        .get(end)
        .and_then(Option::as_ref)
        .ok_or(RawAxError::NoValue)?;
    let pair = CFArray::<CFType>::from_objects(&[&**from, &**to]);
    let range = copy_param(composer, "AXTextMarkerRangeForUnorderedTextMarkers", &pair)?;
    copy_param(composer, "AXStringForTextMarkerRange", &range)?
        .downcast::<CFString>()
        .map(|text| text.to_string())
        .map_err(|_| RawAxError::NoValue)
}

pub(super) fn marker_offset(
    composer: &AXUIElement,
    doc_start: &CFType,
    marker: &CFType,
) -> Option<usize> {
    let pair = CFArray::<CFType>::from_objects(&[doc_start, marker]);
    let range = copy_param(composer, "AXTextMarkerRangeForUnorderedTextMarkers", &pair).ok()?;
    let text = copy_param(composer, "AXStringForTextMarkerRange", &range).ok()?;
    let string = text.downcast::<CFString>().ok()?;
    Some(utf16_len(&string.to_string()))
}

fn current_marker_caret(
    composer: &AXUIElement,
    table: &[Option<CFRetained<CFType>>],
) -> Option<usize> {
    let doc_start = doc_start_from_table(table).ok()?;
    let current = copy_attr(composer, "AXSelectedTextMarkerRange")
        .ok()?
        .downcast::<AXTextMarkerRange>()
        .ok()?;
    // SAFETY: `current` is a live `AXTextMarkerRange` retained by `CFRetained`.
    let cur_start: CFRetained<CFType> = unsafe { current.start_marker() }.into();
    // SAFETY: `current` is a live `AXTextMarkerRange` retained by `CFRetained`.
    let cur_end: CFRetained<CFType> = unsafe { current.end_marker() }.into();
    let start_off = marker_offset(composer, &doc_start, &cur_start)?;
    let end_off = marker_offset(composer, &doc_start, &cur_end)?;
    (start_off == end_off).then_some(start_off)
}

fn set_collapsed_caret(
    composer: &AXUIElement,
    doc_start: &CFType,
    target_marker: &CFType,
    pos: usize,
    settle_timeout: Duration,
    poll_interval: Duration,
) -> Result<(), String> {
    let pair = CFArray::<CFType>::from_objects(&[target_marker, target_marker]);
    let collapsed = copy_param(composer, "AXTextMarkerRangeForUnorderedTextMarkers", &pair)
        .map_err(|status| format!("collapsed marker {pos}..{pos}: {}", error_name(status)))?;
    let status = set_attr(composer, "AXSelectedTextMarkerRange", &collapsed);
    if status != RawAxError::Success {
        return Err(format!(
            "set AXSelectedTextMarkerRange {pos}..{pos}: {}",
            error_name(status)
        ));
    }

    let deadline = Instant::now() + settle_timeout;
    loop {
        if let Ok(current) = copy_attr(composer, "AXSelectedTextMarkerRange")
            && let Ok(range) = current.downcast::<AXTextMarkerRange>()
        {
            // SAFETY: `range` is a live `AXTextMarkerRange` retained by `CFRetained`.
            let cur_start: CFRetained<CFType> = unsafe { range.start_marker() }.into();
            // SAFETY: `range` is a live `AXTextMarkerRange` retained by `CFRetained`.
            let cur_end: CFRetained<CFType> = unsafe { range.end_marker() }.into();
            if marker_offset(composer, doc_start, &cur_start) == Some(pos)
                && marker_offset(composer, doc_start, &cur_end) == Some(pos)
            {
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "collapsed caret did not settle at {pos} within {settle_timeout:?}"
            ));
        }
        thread::sleep(poll_interval);
    }
}

fn wait_for_modifiers_released(timeout: Duration, poll_interval: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        let flags = CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState);
        if !flags.intersects(HOTKEY_MODIFIER_MASK) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "modifier keys still held after {timeout:?}; not posting keys"
            ));
        }
        thread::sleep(poll_interval);
    }
}

fn post_deletes_and_unicode(
    bundle_id: &str,
    delete_chars: usize,
    delete_direction: DeleteDirection,
    replacement: &str,
    config: CaretKeysConfig,
) -> Result<(), String> {
    wait_for_modifiers_released(config.modifier_wait, config.poll_interval)?;
    if !is_frontmost_bundle(bundle_id) {
        return Err(format!("{bundle_id} is no longer frontmost; not typing"));
    }
    let (delete_key, key_label) = match delete_direction {
        DeleteDirection::Backward => (KEY_BACKSPACE, "Backspace"),
        DeleteDirection::Forward => (KEY_FORWARD_DELETE, "Forward Delete"),
    };
    let source = CGEventSource::new(CGEventSourceStateID::Private);
    for _ in 0..delete_chars {
        for key_down in [true, false] {
            let event = CGEvent::new_keyboard_event(source.as_deref(), delete_key, key_down)
                .ok_or_else(|| format!("CGEventCreateKeyboardEvent failed for {key_label}"))?;
            CGEvent::set_flags(Some(&event), CGEventFlags::empty());
            CGEvent::set_integer_value_field(
                Some(&event),
                CGEventField::EventSourceUserData,
                crate::hotkey::SYNTHETIC_EVENT_TAG,
            );
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        }
    }
    for chunk in utf16_chunks(replacement, config.unicode_chunk_units) {
        let len = u64::try_from(chunk.len()).map_err(|err| err.to_string())?;
        for key_down in [true, false] {
            let event = CGEvent::new_keyboard_event(source.as_deref(), 0, key_down)
                .ok_or_else(|| "CGEventCreateKeyboardEvent failed for Unicode".to_owned())?;
            CGEvent::set_flags(Some(&event), CGEventFlags::empty());
            CGEvent::set_integer_value_field(
                Some(&event),
                CGEventField::EventSourceUserData,
                crate::hotkey::SYNTHETIC_EVENT_TAG,
            );
            // SAFETY: `chunk` holds `len` valid UTF-16 code units for the duration of the call.
            unsafe {
                CGEvent::keyboard_set_unicode_string(Some(&event), len, chunk.as_ptr());
            }
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        }
    }
    Ok(())
}

/// Collects protected UTF-16 ranges in `marker_text` for mention nodes in the AX tree.
///
/// Unlike a unique-only lookup, records every matching occurrence when a mention string
/// appears more than once so duplicate mentions are never left unprotected.
fn collect_mention_ranges(root: &AXUIElement, marker_text: &str) -> Vec<(usize, usize)> {
    let units: Vec<u16> = marker_text.encode_utf16().collect();
    let mut ranges = Vec::new();
    let mut budget = NODE_BUDGET;
    walk_mentions(root, &units, &mut ranges, MAX_MENTION_DEPTH, &mut budget);
    ranges.sort_unstable();
    ranges.dedup();
    ranges
}

fn walk_mentions(
    element: &AXUIElement,
    haystack: &[u16],
    ranges: &mut Vec<(usize, usize)>,
    depth: usize,
    budget: &mut usize,
) {
    if *budget == 0 {
        return;
    }
    *budget -= 1;
    let role = text_attr(element, "AXRole").unwrap_or_default();
    if matches!(role.as_str(), "AXStaticText" | "AXButton")
        && let Some(text) = text_attr(element, "AXValue")
            .filter(|s| !s.is_empty())
            .or_else(|| text_attr(element, "AXTitle"))
        && is_mention_text(&text)
    {
        let needle: Vec<u16> = text.encode_utf16().collect();
        ranges.extend(find_all_units(haystack, &needle));
    }
    if depth > 0 {
        for child in children(element) {
            walk_mentions(&child, haystack, ranges, depth - 1, budget);
        }
    }
}

fn is_mention_text(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('@') else {
        return false;
    };
    rest.chars().next().is_some_and(|ch| !ch.is_whitespace())
}

fn find_all_units(haystack: &[u16], needle: &[u16]) -> Vec<(usize, usize)> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut index = 0;
    while index + needle.len() <= haystack.len() {
        if haystack[index..index + needle.len()] == *needle {
            found.push((index, index + needle.len()));
            index += needle.len();
        } else {
            index += 1;
        }
    }
    found
}

fn collect_structural_boundaries(marker_text: &str) -> Vec<usize> {
    marker_text
        .encode_utf16()
        .enumerate()
        .filter(|&(_, unit)| is_structural_unit(unit))
        .map(|(index, _)| index)
        .collect()
}

fn is_structural_unit(unit: u16) -> bool {
    matches!(unit, 0x000A | 0x000D | 0x2028 | 0x2029)
}

fn contains_structural_break(text: &str) -> bool {
    text.encode_utf16().any(is_structural_unit)
}

fn line_break_count(text: &str) -> usize {
    text.encode_utf16()
        .filter(|&unit| is_structural_unit(unit))
        .count()
}

fn count_placeholders(text: &str) -> usize {
    text.encode_utf16()
        .filter(|&unit| unit == PLACEHOLDER_UNIT)
        .count()
}

fn contains_placeholder(units: &[u16], start: usize, end: usize) -> bool {
    units
        .get(start..end)
        .is_some_and(|slice| slice.contains(&PLACEHOLDER_UNIT))
}

fn first_placeholder(units: &[u16], start: usize, end: usize) -> Option<usize> {
    units
        .get(start..end)?
        .iter()
        .position(|&unit| unit == PLACEHOLDER_UNIT)
        .map(|offset| start + offset)
}

fn is_high_surrogate(unit: u16) -> bool {
    (0xD800..=0xDBFF).contains(&unit)
}

fn is_low_surrogate(unit: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot_of(source_text: &str, marker_text: &str) -> RichDraftSnapshot {
        RichDraftSnapshot {
            bundle_id: "com.tinyspeck.slackmacgap".to_owned(),
            source_text: source_text.to_owned(),
            marker_text: marker_text.to_owned(),
            ax_value: Some(source_text.to_owned()),
            mention_ranges: Vec::new(),
            placeholder_ranges: collect_placeholder_ranges(marker_text),
            structural_boundaries: collect_structural_boundaries(marker_text),
        }
    }

    #[test]
    fn aligns_identical_bom_and_line_separator_text() {
        let aligned = align_text_to_marker("helo\u{2028}wrold", "helo\nwrold\u{FEFF}")
            .expect("U+2028 and trailing U+FEFF should align");
        let marker_units: Vec<u16> = "helo\nwrold\u{FEFF}".encode_utf16().collect();
        assert!(!aligned.omitted_placeholders, "no placeholders skipped");
        assert_eq!(
            aligned.map_span(0, 4, &marker_units),
            Ok((0, 4)),
            "first word stays at 0..4"
        );
        assert_eq!(
            aligned.map_span(5, 10, &marker_units),
            Ok((5, 10)),
            "second word stays at 5..10 before trailing BOM"
        );
    }

    #[test]
    fn aligns_source_text_that_omits_placeholders_and_preserves_marker_offsets() {
        let marker = "teh\u{FFFC} wrold";
        let aligned =
            align_text_to_marker("teh wrold", marker).expect("omitted U+FFFC should align");
        let marker_units: Vec<u16> = marker.encode_utf16().collect();
        assert!(aligned.omitted_placeholders, "should note omitted U+FFFC");
        assert_eq!(aligned.map_span(0, 3, &marker_units), Ok((0, 3)));
        assert_eq!(aligned.map_span(4, 9, &marker_units), Ok((5, 10)));

        // Insertion inside a gap that hides an omitted U+FFFC must be refused.
        let hidden = "ab\u{FFFC}cd";
        let hidden_units: Vec<u16> = hidden.encode_utf16().collect();
        let aligned_hidden =
            align_text_to_marker("abcd", hidden).expect("omitted inline U+FFFC aligns");
        assert!(
            matches!(
                aligned_hidden.map_span(2, 2, &hidden_units),
                Err(RichFallbackReason::EmbeddedObject {
                    range: Some((2, 3))
                })
            ),
            "insertion across hidden placeholder gap must fail closed"
        );
    }

    #[test]
    fn rejects_unaligned_marker_strings() {
        let err = align_text_to_marker("hello world", "goodbye world")
            .expect_err("divergent text must fail alignment");
        assert!(
            matches!(err, RichFallbackReason::MarkerOrFocusFailed { .. }),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn freshness_check_accepts_bom_variance_and_rejects_changes() {
        let snap = snapshot_of("helo wrold", "helo wrold");
        assert_eq!(
            verify_snapshot_freshness(&snap, "helo wrold\u{FEFF}", Some("helo wrold")),
            Ok(())
        );
        assert_eq!(
            verify_snapshot_freshness(&snap, "helo world", Some("helo wrold")),
            Err(RichFallbackReason::StaleText)
        );
        assert_eq!(
            verify_snapshot_freshness(&snap, "helo wrold", Some("helo world")),
            Err(RichFallbackReason::StaleText)
        );
    }

    #[test]
    fn diffs_into_minimal_trimmed_hunks_and_skips_identical_text() {
        let snap = snapshot_of("helo wrold teh doc", "helo wrold teh doc");
        assert_eq!(
            plan_caret_keys_hunks(&snap, "helo wrold teh doc"),
            Ok(Vec::new())
        );

        let hunks = plan_caret_keys_hunks(&snap, "hello world the doc")
            .expect("plain typos should produce trimmed hunks");
        assert_eq!(
            hunks,
            vec![
                // "helo" -> "hello" trims prefix "hel" and suffix "o" -> pure insert at 3..3.
                CaretKeysHunk {
                    start: 3,
                    end: 3,
                    delete_chars: 0,
                    replacement: "l".to_owned(),
                    delete_direction: DeleteDirection::Backward,
                },
                // "wrold" -> "world" trims "w" and "ld" -> replace "ro" at 6..8 with "or".
                CaretKeysHunk {
                    start: 6,
                    end: 8,
                    delete_chars: 2,
                    replacement: "or".to_owned(),
                    delete_direction: DeleteDirection::Backward,
                },
                // "teh" -> "the" trims "t" -> replace "eh" at 12..14 with "he".
                CaretKeysHunk {
                    start: 12,
                    end: 14,
                    delete_chars: 2,
                    replacement: "he".to_owned(),
                    delete_direction: DeleteDirection::Backward,
                },
            ]
        );
    }

    #[test]
    fn trim_hunk_never_splits_utf16_surrogate_pairs() {
        let text = "😀a";
        let units: Vec<u16> = text.encode_utf16().collect();
        let edit = TextEdit {
            start: 0,
            end: 3,
            replacement: "😃a".to_owned(),
        };
        let hunk = trim_hunk(&units, &edit).expect("different emoji produces a hunk");
        assert_eq!(hunk.start, 0, "must not split leading high surrogate");
        assert_eq!(hunk.end, 2, "keeps full surrogate pair for 😀");
        assert_eq!(hunk.delete_chars, 1, "one Backspace deletes one emoji");
        assert_eq!(hunk.replacement, "😃");
    }

    #[test]
    fn refuses_hunks_overlapping_mentions_and_allows_unrelated_edits() {
        let mut snap = snapshot_of("hi @alice teh doc", "hi @alice teh doc");
        snap.mention_ranges = vec![(3, 9)];

        // Unrelated fix succeeds.
        let ok = plan_caret_keys_hunks(&snap, "hi @alice the doc")
            .expect("edit away from mention should succeed");
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].start, 11);
        assert_eq!(ok[0].end, 13);

        // Edit overlapping mention is refused.
        let err = plan_caret_keys_hunks(&snap, "hi @alicia the doc")
            .expect_err("edit overlapping mention must be refused");
        assert_eq!(err, RichFallbackReason::MentionGuard { range: (3, 9) });

        // Edge insertion from an overlapping raw edit on the mention is also refused.
        let edge_err = plan_caret_keys_hunks(&snap, "hi @alicee teh doc")
            .expect_err("appending directly to mention token must be refused");
        assert_eq!(edge_err, RichFallbackReason::MentionGuard { range: (3, 9) });

        // Punctuation replacement outside the mention node itself succeeds.
        let mut punct = snapshot_of("hi @alice, teh", "hi @alice, teh");
        punct.mention_ranges = vec![(3, 9)];
        let punct_ok = plan_caret_keys_hunks(&punct, "hi @alice. the")
            .expect("punctuation outside mention span should be allowed");
        assert_eq!(punct_ok[0].start, 9);
        assert_eq!(punct_ok[0].end, 10);
        assert_eq!(punct_ok[0].replacement, ".");
    }

    #[test]
    fn duplicate_mention_occurrences_are_all_protected() {
        let haystack: Vec<u16> = "hi @bob and @bob".encode_utf16().collect();
        let needle: Vec<u16> = "@bob".encode_utf16().collect();
        assert_eq!(find_all_units(&haystack, &needle), vec![(3, 7), (12, 16)]);
    }

    #[test]
    fn refuses_embedded_object_removal_addition_or_overlap() {
        let snap = snapshot_of("teh\u{FFFC} wrold", "teh\u{FFFC} wrold");

        // Safe edits on both sides of U+FFFC succeed.
        let hunks = plan_caret_keys_hunks(&snap, "the\u{FFFC} world")
            .expect("edits around U+FFFC should succeed");
        assert_eq!(hunks.len(), 2);
        assert!(
            hunks.iter().all(|h| h.end <= 3 || h.start >= 4),
            "hunks must stay outside U+FFFC at 3..4"
        );

        // Removing U+FFFC is refused even though word_edits treats it as a break.
        let removed =
            plan_caret_keys_hunks(&snap, "the world").expect_err("removing U+FFFC must be refused");
        assert_eq!(
            removed,
            RichFallbackReason::EmbeddedObject {
                range: Some((3, 4))
            }
        );

        // Introducing a new U+FFFC is refused.
        let added = plan_caret_keys_hunks(&snap, "the\u{FFFC}\u{FFFC} world")
            .expect_err("adding U+FFFC must be refused");
        assert!(
            matches!(added, RichFallbackReason::EmbeddedObject { .. }),
            "unexpected error: {added:?}"
        );
    }

    #[test]
    fn refuses_structural_boundary_and_paragraph_changes() {
        let snap = snapshot_of("helo\nwrold", "helo\nwrold");

        // Same-paragraph fixes succeed.
        let ok =
            plan_caret_keys_hunks(&snap, "hello\nworld").expect("same-paragraph fixes should pass");
        assert_eq!(ok.len(), 2);

        // Merged paragraph is refused.
        let merged = plan_caret_keys_hunks(&snap, "hello world")
            .expect_err("merging paragraphs must fail structure guard");
        assert!(
            matches!(merged, RichFallbackReason::StructureGuard { .. }),
            "unexpected error: {merged:?}"
        );

        // Whole-draft deletion is refused.
        let cleared =
            plan_caret_keys_hunks(&snap, "").expect_err("clearing draft must fail structure guard");
        assert!(
            matches!(cleared, RichFallbackReason::StructureGuard { .. }),
            "unexpected error: {cleared:?}"
        );

        // Custom structural boundary inside a hunk is refused.
        let mut bounded = snapshot_of("foobar", "foobar");
        bounded.structural_boundaries = vec![3];
        let crossed = plan_caret_keys_hunks(&bounded, "bazqux")
            .expect_err("crossing structural boundary must fail structure guard");
        assert!(
            matches!(crossed, RichFallbackReason::StructureGuard { .. }),
            "unexpected error: {crossed:?}"
        );
    }

    #[test]
    fn adjusts_caret_offset_and_chunks_unicode_without_splitting_surrogates() {
        let hunks = vec![
            CaretKeysHunk {
                start: 3,
                end: 3,
                delete_chars: 0,
                replacement: "l".to_owned(),
                delete_direction: DeleteDirection::Backward,
            },
            CaretKeysHunk {
                start: 6,
                end: 8,
                delete_chars: 2,
                replacement: "or!".to_owned(),
                delete_direction: DeleteDirection::Backward,
            },
        ];
        // Before first hunk stays unchanged; after both shifts by +1 +1 = +2.
        assert_eq!(adjust_caret_offset(1, &hunks), 1);
        assert_eq!(adjust_caret_offset(10, &hunks), 12);
        // Inside second hunk (6..8 -> "or!") clamps to end of replacement (9),
        // then shifts by +1 from the earlier pure insertion at 3..3 -> 10.
        assert_eq!(adjust_caret_offset(7, &hunks), 10);

        let emoji_run = "a😀😀"; // 1 + 2 + 2 = 5 UTF-16 units
        let chunks = utf16_chunks(emoji_run, 2);
        assert_eq!(chunks.len(), 3, "should not split surrogate pairs");
        for chunk in chunks {
            assert!(
                String::from_utf16(&chunk).is_ok(),
                "every chunk must be valid UTF-16"
            );
        }
        assert_eq!(utf16_chunks("", 20), Vec::<Vec<u16>>::new());
    }

    #[test]
    fn aligns_empty_slack_ax_value_newline_with_empty_marker_text() {
        let aligned = align_text_to_marker("\n", "").expect("empty Slack composer aligns");
        assert_eq!(aligned.content_end, 0);
        let snap = snapshot_of("\n", "");
        assert_eq!(plan_caret_keys_hunks(&snap, ""), Ok(Vec::new()));
    }

    #[test]
    fn skips_bom_only_deletions_and_filters_lone_at_signs() {
        let snap = snapshot_of("hi\u{FEFF} teh", "hi\u{FEFF} teh");
        let hunks = plan_caret_keys_hunks(&snap, "hi the")
            .expect("dropping BOM should not produce a backspace hunk");
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].replacement, "he");

        assert!(is_mention_text("@alice"));
        assert!(!is_mention_text("@"));
        assert!(!is_mention_text("@ alice"));
        assert!(!is_mention_text("alice"));
    }

    #[test]
    fn refuses_omitted_placeholder_edits_and_allows_edits_around_them() {
        // AXValue omitted U+FFFC while marker string kept it.
        let snap = RichDraftSnapshot {
            bundle_id: "com.tinyspeck.slackmacgap".to_owned(),
            source_text: "teh wrold".to_owned(),
            marker_text: "teh\u{FFFC} wrold".to_owned(),
            ax_value: Some("teh wrold".to_owned()),
            mention_ranges: Vec::new(),
            placeholder_ranges: collect_placeholder_ranges("teh\u{FFFC} wrold"),
            structural_boundaries: Vec::new(),
        };
        let ok = plan_caret_keys_hunks(&snap, "the world")
            .expect("edits on either side of omitted U+FFFC map cleanly");
        assert_eq!(ok.len(), 2);
        assert_eq!(ok[0].start, 1);
        assert_eq!(ok[0].end, 3);
        assert_eq!(ok[1].start, 6);
        assert_eq!(ok[1].end, 8);

        let bridging = RichDraftSnapshot {
            bundle_id: "com.tinyspeck.slackmacgap".to_owned(),
            source_text: "tehwrold".to_owned(),
            marker_text: "teh\u{FFFC}wrold".to_owned(),
            ax_value: Some("tehwrold".to_owned()),
            mention_ranges: Vec::new(),
            placeholder_ranges: collect_placeholder_ranges("teh\u{FFFC}wrold"),
            structural_boundaries: Vec::new(),
        };
        let err = plan_caret_keys_hunks(&bridging, "theworld")
            .expect_err("edit bridging across omitted U+FFFC must be refused");
        assert_eq!(
            err,
            RichFallbackReason::EmbeddedObject {
                range: Some((3, 4))
            }
        );
    }

    #[test]
    fn aligns_and_plans_edits_when_ax_value_substitutes_line_breaks_for_emoji() {
        for marker in [
            "type somthing \u{FFFC} cute",
            "type somthing \u{FEFF}\u{FFFC}\u{FEFF} cute",
        ] {
            let source = "type somthing \n\n cute";
            let aligned = align_text_to_marker(source, marker)
                .expect("synthetic \\n\\n around U+FFFC should align");
            assert!(aligned.omitted_placeholders);

            let snap = RichDraftSnapshot {
                bundle_id: "com.tinyspeck.slackmacgap".to_owned(),
                source_text: source.to_owned(),
                marker_text: marker.to_owned(),
                ax_value: Some(source.to_owned()),
                mention_ranges: Vec::new(),
                placeholder_ranges: collect_placeholder_ranges(marker),
                structural_boundaries: collect_structural_boundaries(marker),
            };

            let before = plan_caret_keys_hunks(&snap, "type something \n\n cute")
                .expect("edit before emoji should succeed");
            assert_eq!(before.len(), 1);
            assert_eq!(before[0].start, 8);
            assert_eq!(before[0].end, 8);
            assert_eq!(before[0].delete_chars, 0);
            assert_eq!(before[0].replacement, "e");

            let after_marker_offset = marker.encode_utf16().count() - 4;
            let after_snap = RichDraftSnapshot {
                source_text: "type somthing \n\n cuet".to_owned(),
                marker_text: marker.replace("cute", "cuet"),
                ax_value: Some("type somthing \n\n cuet".to_owned()),
                placeholder_ranges: collect_placeholder_ranges(&marker.replace("cute", "cuet")),
                structural_boundaries: collect_structural_boundaries(
                    &marker.replace("cute", "cuet"),
                ),
                ..snap
            };
            let after = plan_caret_keys_hunks(&after_snap, "type somthing \n\n cute")
                .expect("edit after emoji should map past U+FFFC");
            assert_eq!(after.len(), 1);
            assert_eq!(after[0].start, after_marker_offset + 2);
            assert_eq!(after[0].end, after_marker_offset + 4);
            assert_eq!(after[0].delete_chars, 2);
            assert_eq!(after[0].replacement, "te");
        }
    }

    #[test]
    fn aligns_emoji_before_real_paragraph_break_and_trailing_emoji() {
        let marker_para = "hi \u{FFFC}\nhello";
        let source_para = "hi \n\n\nhello";
        let aligned_para = align_text_to_marker(source_para, marker_para)
            .expect("emoji followed by real paragraph break should align");
        let para_units: Vec<u16> = marker_para.encode_utf16().collect();
        assert!(aligned_para.omitted_placeholders);
        assert_eq!(aligned_para.map_span(0, 2, &para_units), Ok((0, 2)));
        assert_eq!(aligned_para.map_span(6, 11, &para_units), Ok((5, 10)));

        let marker_trailing = "type somthing \u{FFFC}";
        let source_trailing = "type somthing \n\n";
        let aligned_trailing = align_text_to_marker(source_trailing, marker_trailing)
            .expect("trailing emoji should align");
        let trailing_units: Vec<u16> = marker_trailing.encode_utf16().collect();
        assert_eq!(
            aligned_trailing.map_span(
                source_trailing.len(),
                source_trailing.len(),
                &trailing_units
            ),
            Ok((trailing_units.len(), trailing_units.len())),
            "end-of-draft content_end must remain past trailing U+FFFC"
        );
    }

    #[test]
    fn refuses_edits_inside_substituted_placeholder_and_stray_line_breaks() {
        let source = "type somthing \n\n cute";
        let marker = "type somthing \u{FFFC} cute";
        let marker_units: Vec<u16> = marker.encode_utf16().collect();
        let aligned =
            align_text_to_marker(source, marker).expect("substituted \\n\\n should align");

        assert_eq!(
            aligned.map_span(15, 15, &marker_units),
            Err(RichFallbackReason::EmbeddedObject {
                range: Some((14, 15))
            }),
            "pure insertion inside substituted \\n\\n span must be refused"
        );
        assert_eq!(
            aligned.map_span(14, 16, &marker_units),
            Ok((14, 15)),
            "span covering substituted \\n\\n must map onto protected U+FFFC range"
        );

        let stray = align_text_to_marker("hello\n\nworld", "hello world")
            .expect_err("stray \\n mismatch without U+FFFC must fail alignment");
        assert!(
            matches!(stray, RichFallbackReason::MarkerOrFocusFailed { .. }),
            "unexpected error: {stray:?}"
        );
    }

    #[test]
    fn aligns_and_plans_edits_when_marker_string_omits_paragraph_line_breaks() {
        let source = concat!(
            "What spell checker activation hotkey will most likele nto conflict wiht exsitign\n",
            "Requirement:\n",
            "- must include `Comand`+<soemthig>\n",
            "- apps, Slack, Zed, Brave, Discord, Signal",
        );
        let marker = source.replace('\n', "");
        let aligned =
            align_text_to_marker(source, &marker).expect("omitted paragraph breaks should align");
        assert!(aligned.omitted_line_breaks);
        assert!(!aligned.omitted_placeholders);
        assert_eq!(source.find('\n'), Some(80));
        assert_eq!(utf16_len(source), utf16_len(&marker) + 3);
        assert_eq!(utf16_len(source), 171);
        assert_eq!(utf16_len(&marker), 168);

        let snap = RichDraftSnapshot {
            bundle_id: "com.brave.Browser".to_owned(),
            source_text: source.to_owned(),
            marker_text: marker.clone(),
            ax_value: Some(source.to_owned()),
            mention_ranges: Vec::new(),
            placeholder_ranges: collect_placeholder_ranges(&marker),
            structural_boundaries: collect_structural_boundaries(&marker),
        };

        let line1_hunks = plan_caret_keys_hunks(&snap, &source.replace("exsitign", "existing"))
            .expect("edit at end of line 1 should succeed");
        assert_eq!(line1_hunks.len(), 1);
        assert_eq!(line1_hunks[0].start, 74);
        assert_eq!(line1_hunks[0].end, 80);
        assert_eq!(line1_hunks[0].replacement, "isting");
        assert_eq!(line1_hunks[0].delete_direction, DeleteDirection::Forward);

        let comand_src_start = source.find("Comand").expect("Comand present");
        let comand_mrk_start = marker.find("Comand").expect("Comand present in marker");
        assert_eq!(comand_mrk_start, comand_src_start - 2);
        let comand_hunks = plan_caret_keys_hunks(&snap, &source.replace("Comand", "Command"))
            .expect("edit on line 3 should shift past two omitted breaks");
        assert_eq!(comand_hunks.len(), 1);
        assert_eq!(comand_hunks[0].start, comand_mrk_start + 3);
        assert_eq!(comand_hunks[0].end, comand_mrk_start + 3);
        assert_eq!(comand_hunks[0].delete_chars, 0);
        assert_eq!(comand_hunks[0].replacement, "m");
        assert_eq!(comand_hunks[0].delete_direction, DeleteDirection::Backward);

        let soemthig_mrk_start = marker.find("soemthig").expect("soemthig present in marker");
        let soemthig_hunks = plan_caret_keys_hunks(&snap, &source.replace("soemthig", "something"))
            .expect("second edit on line 3 should map accurately");
        assert_eq!(soemthig_hunks.len(), 1);
        assert_eq!(soemthig_hunks[0].start, soemthig_mrk_start + 2);
        assert_eq!(soemthig_hunks[0].end, soemthig_mrk_start + 7);
        assert_eq!(soemthig_hunks[0].replacement, "methin");
        assert_eq!(
            soemthig_hunks[0].delete_direction,
            DeleteDirection::Backward
        );
    }

    #[test]
    fn guards_pure_insertion_at_paragraph_start_and_cross_break_edits_when_line_breaks_omitted() {
        let source = "hello\nworld";
        let marker = "helloworld";
        let marker_units: Vec<u16> = marker.encode_utf16().collect();
        let aligned = align_text_to_marker(source, marker).expect("omitted break aligns");
        assert!(aligned.omitted_line_breaks);

        assert_eq!(
            aligned.map_span(5, 5, &marker_units),
            Ok((5, 5)),
            "pure insertion at end of line 1 (before omitted break) succeeds"
        );
        let para_start = aligned
            .map_span(6, 6, &marker_units)
            .expect_err("pure insertion at start of line 2 must be refused");
        assert!(
            matches!(para_start, RichFallbackReason::StructureGuard { .. }),
            "unexpected error: {para_start:?}"
        );

        let trailing_source = "hello\n";
        let trailing_marker = "hello";
        let trailing_units: Vec<u16> = trailing_marker.encode_utf16().collect();
        let trailing_aligned = align_text_to_marker(trailing_source, trailing_marker)
            .expect("trailing omitted break aligns");
        let trailing_insert = trailing_aligned
            .map_span(6, 6, &trailing_units)
            .expect_err("pure insertion after trailing omitted break must be refused");
        assert!(
            matches!(trailing_insert, RichFallbackReason::StructureGuard { .. }),
            "unexpected error: {trailing_insert:?}"
        );

        let snap = RichDraftSnapshot {
            bundle_id: "com.brave.Browser".to_owned(),
            source_text: source.to_owned(),
            marker_text: marker.to_owned(),
            ax_value: Some(source.to_owned()),
            mention_ranges: Vec::new(),
            placeholder_ranges: Vec::new(),
            structural_boundaries: Vec::new(),
        };
        let cross_break = plan_caret_keys_hunks(&snap, "alpha\nbeta gamma")
            .expect_err("hunk crossing omitted line break must be refused");
        assert!(
            matches!(cross_break, RichFallbackReason::StructureGuard { .. }),
            "unexpected error: {cross_break:?}"
        );

        let widened_insert = plan_caret_keys_hunks(&snap, "hellos\nworld")
            .expect("pure insertion at end of line 1 widens left with forward delete");
        assert_eq!(
            widened_insert,
            vec![CaretKeysHunk {
                start: 4,
                end: 5,
                delete_chars: 1,
                replacement: "os".to_owned(),
                delete_direction: DeleteDirection::Forward,
            }]
        );

        let middle_snap = RichDraftSnapshot {
            bundle_id: "com.brave.Browser".to_owned(),
            source_text: "a\nbad\nc".to_owned(),
            marker_text: "abadc".to_owned(),
            ax_value: Some("a\nbad\nc".to_owned()),
            mention_ranges: Vec::new(),
            placeholder_ranges: Vec::new(),
            structural_boundaries: Vec::new(),
        };
        let whole_para = plan_caret_keys_hunks(&middle_snap, "a\nxyz\nc")
            .expect_err("replacing an entire paragraph between omitted breaks must be refused");
        assert!(
            matches!(whole_para, RichFallbackReason::StructureGuard { .. }),
            "unexpected error: {whole_para:?}"
        );
    }
}
