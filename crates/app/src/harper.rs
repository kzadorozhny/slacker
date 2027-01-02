//! Local offline spell and grammar checker powered by `harper-core` (ADR 0016).
//!
//! Active by default when no AI backend (`aiBackend`) is selected in preferences.

use std::collections::HashSet;
use std::fmt;
use std::sync::Mutex;

use harper_core::linting::{LintGroup, LintKind, Linter as _, Suggestion};
use harper_core::spell::FstDictionary;
use harper_core::{Dialect, Document};
use slacker_ui::{MAX_DICTIONARY_CHOICES, UnderlineCategory};

use crate::active_editor::{
    CachedParagraph, CheckFuture, CheckParagraphFuture, ParagraphSpan, SuggestionSource,
    TextChecker,
};
use crate::backend::Correction;

/// Offline `harper-core` checker implementing [`TextChecker`].
pub(crate) struct HarperChecker {
    linter: Mutex<LintGroup>,
}

impl fmt::Debug for HarperChecker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HarperChecker").finish_non_exhaustive()
    }
}

impl Default for HarperChecker {
    fn default() -> Self {
        Self::new()
    }
}

impl HarperChecker {
    /// Creates a new offline checker using Harper's curated dictionary and American English rules.
    pub(crate) fn new() -> Self {
        let dictionary = FstDictionary::curated();
        let linter = LintGroup::new_curated(dictionary, Dialect::American);
        Self {
            linter: Mutex::new(linter),
        }
    }

    /// Lints a single paragraph synchronously and returns non-overlapping UTF-16 spans.
    pub(crate) fn check_paragraph_sync(&self, paragraph: &str) -> Vec<ParagraphSpan> {
        if paragraph.trim().is_empty() {
            return Vec::new();
        }
        let document = Document::new_plain_english_curated(paragraph);
        let lints = {
            let Ok(mut linter) = self.linter.lock() else {
                return Vec::new();
            };
            linter.lint(&document)
        };
        if lints.is_empty() {
            return Vec::new();
        }

        let chars: Vec<char> = paragraph.chars().collect();
        let mut char_to_utf16 = Vec::with_capacity(chars.len() + 1);
        let mut utf16_pos = 0_usize;
        char_to_utf16.push(0);
        for &ch in &chars {
            utf16_pos += ch.len_utf16();
            char_to_utf16.push(utf16_pos);
        }

        let mut spans: Vec<ParagraphSpan> = lints
            .into_iter()
            .filter_map(|lint| {
                convert_lint(
                    &chars,
                    &char_to_utf16,
                    lint.span,
                    lint.lint_kind,
                    lint.suggestions,
                )
            })
            .collect();

        spans.sort_by_key(|span| (span.start_utf16, span.end_utf16));
        filter_overlapping_spans(spans)
    }
}

impl TextChecker for HarperChecker {
    fn check<'a>(&'a self, text: &'a str) -> CheckFuture<'a> {
        let text = text.to_owned();
        Box::pin(async move {
            Ok(Correction {
                text,
                large_rewrite: false,
            })
        })
    }

    fn check_paragraph<'a>(&'a self, text: &'a str) -> CheckParagraphFuture<'a> {
        let spans = self.check_paragraph_sync(text);
        Box::pin(async move {
            Ok(CachedParagraph {
                spans,
                large_rewrite: None,
            })
        })
    }
}

/// Maps Harper's [`LintKind`] into Slacker's three-color underline palette
/// (`docs/specs/ui/active-editor-overlay.md`).
pub(crate) const fn map_lint_kind(kind: LintKind) -> UnderlineCategory {
    match kind {
        LintKind::Spelling
        | LintKind::Typo
        | LintKind::BoundaryError
        | LintKind::Malapropism
        | LintKind::Eggcorn => UnderlineCategory::Spelling,
        LintKind::Style
        | LintKind::Readability
        | LintKind::Redundancy
        | LintKind::Repetition
        | LintKind::WordChoice
        | LintKind::Enhancement => UnderlineCategory::Clarity,
        LintKind::Grammar
        | LintKind::Agreement
        | LintKind::Punctuation
        | LintKind::Capitalization
        | LintKind::Formatting
        | LintKind::Usage
        | LintKind::WordOrder
        | LintKind::Nonstandard
        | LintKind::Regionalism
        | LintKind::Miscellaneous => UnderlineCategory::Grammar,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SuggestionMode {
    InsertAfter,
    ReplaceOrRemove,
}

fn convert_lint(
    chars: &[char],
    char_to_utf16: &[usize],
    span: harper_core::Span<char>,
    lint_kind: LintKind,
    suggestions: Vec<Suggestion>,
) -> Option<ParagraphSpan> {
    if suggestions.is_empty() || span.start > span.end || span.end > chars.len() {
        return None;
    }
    let start_utf16 = *char_to_utf16.get(span.start)?;
    let end_utf16 = *char_to_utf16.get(span.end)?;

    let first_mode = match suggestions.first()? {
        Suggestion::InsertAfter(_) => SuggestionMode::InsertAfter,
        Suggestion::ReplaceWith(_) | Suggestion::Remove => SuggestionMode::ReplaceOrRemove,
    };

    let (span_start, span_end, original) = match first_mode {
        SuggestionMode::InsertAfter => (end_utf16, end_utf16, String::new()),
        SuggestionMode::ReplaceOrRemove => {
            let slice = chars.get(span.start..span.end)?;
            (start_utf16, end_utf16, slice.iter().collect())
        }
    };

    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    for suggestion in suggestions {
        let candidate = match (first_mode, suggestion) {
            (SuggestionMode::InsertAfter, Suggestion::InsertAfter(added)) => {
                added.into_iter().collect::<String>()
            }
            (SuggestionMode::ReplaceOrRemove, Suggestion::ReplaceWith(replacement)) => {
                replacement.into_iter().collect::<String>()
            }
            (SuggestionMode::ReplaceOrRemove, Suggestion::Remove) => String::new(),
            _ => continue,
        };
        if candidate == original || !seen.insert(candidate.clone()) {
            continue;
        }
        candidates.push(candidate);
        if candidates.len() >= MAX_DICTIONARY_CHOICES {
            break;
        }
    }

    let mut iter = candidates.into_iter();
    let replacement = iter.next()?;
    let alternatives = iter.collect();

    Some(ParagraphSpan {
        start_utf16: span_start,
        end_utf16: span_end,
        original,
        replacement,
        alternatives,
        category: map_lint_kind(lint_kind),
        source: SuggestionSource::Harper,
    })
}

fn filter_overlapping_spans(spans: Vec<ParagraphSpan>) -> Vec<ParagraphSpan> {
    let mut accepted: Vec<ParagraphSpan> = Vec::with_capacity(spans.len());
    for span in spans {
        if let Some(prev) = accepted.last() {
            let same_insertion = span.start_utf16 == span.end_utf16
                && prev.start_utf16 == prev.end_utf16
                && span.start_utf16 == prev.start_utf16;
            if same_insertion || span.start_utf16 < prev.end_utf16 {
                continue;
            }
        }
        accepted.push(span);
    }
    accepted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_misspelled_word_as_spelling_with_alternatives() {
        let checker = HarperChecker::new();
        let spans = checker.check_paragraph_sync("teh cat");
        assert!(!spans.is_empty(), "expected spelling span for 'teh'");
        let first = &spans[0];
        assert_eq!(
            first.category,
            UnderlineCategory::Spelling,
            "spelling category"
        );
        assert_eq!(first.original, "teh", "flagged original word");
        assert_eq!(first.start_utf16, 0, "start offset");
        assert_eq!(first.end_utf16, 3, "end offset");
        assert!(
            first.replacement.eq_ignore_ascii_case("the")
                || first
                    .alternatives
                    .iter()
                    .any(|alt| alt.eq_ignore_ascii_case("the")),
            "expected 'the' among suggestions: {first:?}"
        );

        let multi = checker.check_paragraph_sync("speling");
        assert!(!multi.is_empty(), "expected spelling span for 'speling'");
        let multi_first = &multi[0];
        assert_eq!(
            multi_first.category,
            UnderlineCategory::Spelling,
            "spelling category"
        );
        assert!(
            multi_first.replacement == "spelling"
                || multi_first.alternatives.iter().any(|alt| alt == "spelling"),
            "expected 'spelling' among suggestions: {multi_first:?}"
        );
    }

    #[test]
    fn detects_grammar_error_a_vs_an() {
        let checker = HarperChecker::new();
        let spans = checker.check_paragraph_sync("This is an test.");
        let an_span = spans
            .iter()
            .find(|span| span.original == "an")
            .expect("expected grammar span for 'an'");
        assert_eq!(
            an_span.category,
            UnderlineCategory::Grammar,
            "grammar category"
        );
        assert_eq!(an_span.replacement, "a", "expected replacement 'a'");
    }

    #[test]
    fn maps_utf16_offsets_accurately_after_non_bmp_emoji() {
        let checker = HarperChecker::new();
        let spans = checker.check_paragraph_sync("🚀 teh cat");
        let teh = spans
            .iter()
            .find(|span| span.original == "teh")
            .expect("expected spelling span for 'teh'");
        // "🚀" is 2 UTF-16 code units, space is 1 -> "teh" is 3..6.
        assert_eq!(teh.start_utf16, 3, "start_utf16 after surrogate pair");
        assert_eq!(teh.end_utf16, 6, "end_utf16 after surrogate pair");
    }

    #[test]
    fn returns_no_spans_for_clean_or_blank_text() {
        let checker = HarperChecker::new();
        assert!(
            checker
                .check_paragraph_sync("The quick brown fox jumps over the lazy dog.")
                .is_empty(),
            "clean sentence should have no lints"
        );
        assert!(
            checker.check_paragraph_sync("   \t  ").is_empty(),
            "whitespace-only paragraph should have no lints"
        );
    }

    #[test]
    fn maps_lint_kinds_to_expected_underline_categories() {
        for kind in [
            LintKind::Spelling,
            LintKind::Typo,
            LintKind::BoundaryError,
            LintKind::Malapropism,
            LintKind::Eggcorn,
        ] {
            assert_eq!(
                map_lint_kind(kind),
                UnderlineCategory::Spelling,
                "{kind:?} should map to Spelling"
            );
        }
        for kind in [
            LintKind::Style,
            LintKind::Readability,
            LintKind::Redundancy,
            LintKind::Repetition,
            LintKind::WordChoice,
            LintKind::Enhancement,
        ] {
            assert_eq!(
                map_lint_kind(kind),
                UnderlineCategory::Clarity,
                "{kind:?} should map to Clarity"
            );
        }
        for kind in [
            LintKind::Grammar,
            LintKind::Agreement,
            LintKind::Punctuation,
            LintKind::Capitalization,
            LintKind::Formatting,
            LintKind::Usage,
            LintKind::WordOrder,
            LintKind::Nonstandard,
            LintKind::Regionalism,
            LintKind::Miscellaneous,
        ] {
            assert_eq!(
                map_lint_kind(kind),
                UnderlineCategory::Grammar,
                "{kind:?} should map to Grammar"
            );
        }
    }
}
