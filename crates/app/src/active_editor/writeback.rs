//! Write-back planning and execution for plain and rich drafts (ADR 0001 & ADR 0006).
//!
//! Keeps pre-write checks (UTF-16 staleness, `>30%` word edit distance, draft
//! classification guards, and fallback reason mapping) pure and unit-testable
//! without Accessibility access.

use objc2_application_services::AXUIElement;
use slacker_ui::{FallbackReason, FixPanelContent};

use crate::{
    active_editor::engine::DraftKind,
    ax::{
        AppInstance, AxError, CaretKeysConfig, CaretKeysOutcome, RichFallbackReason, WriteConfig,
        WriteOutcome, capture_rich_snapshot, equal_utf16, paragraphs_equal_utf16,
        paragraphs_to_text, read_ax_value, read_plain_paragraphs, split_paragraphs,
        write_plain_draft, write_rich_draft,
    },
    backend::{is_large_rewrite, word_edit_distance_percent},
};

/// Whether `plan_writeback` enforces the `>30%` word-edit-distance guardrail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RewriteGuard {
    /// Enforce `>30%` word edit distance (for unreviewed whole-draft rewrites).
    CheckLargeRewrite,
    /// Skip `>30%` rejection because the user explicitly previewed and confirmed the fix in `FixPanel`.
    UserConfirmed,
}

/// Verified target editor state required to apply a localized edit or draft fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WritebackRequest {
    pub(crate) app: AppInstance,
    pub(crate) field_id: u64,
    pub(crate) kind: DraftKind,
    pub(crate) checked_text: String,
    pub(crate) corrected_text: String,
    pub(crate) rewrite_guard: RewriteGuard,
}

/// Live draft state re-read from Accessibility immediately before writing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LiveDraftState {
    Plain(Vec<String>),
    Rich(String),
    Unreadable,
}

/// Pure write-back decision derived before mutating the target text field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WritebackPlan {
    Unchanged,
    ApplyPlain {
        expected_paragraphs: Vec<String>,
        corrected_text: String,
    },
    ApplyRich {
        bundle_id: String,
        checked_text: String,
        live_text: String,
        corrected_text: String,
    },
    Fallback(FixPanelContent),
}

/// Final outcome after planning and (when allowed) executing an in-place write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WritebackResult {
    Applied,
    Unchanged,
    Fallback(FixPanelContent),
}

/// Applies a replacement spanning UTF-16 code units `start_utf16..end_utf16` of `text`.
///
/// Returns `None` if the range is out of bounds, inverted, or splits a surrogate pair.
pub(crate) fn apply_utf16_replacement(
    text: &str,
    start_utf16: usize,
    end_utf16: usize,
    replacement: &str,
) -> Option<String> {
    if end_utf16 < start_utf16 {
        return None;
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    if end_utf16 > units.len() {
        return None;
    }
    let prefix = String::from_utf16(units.get(..start_utf16)?).ok()?;
    let suffix = String::from_utf16(units.get(end_utf16..)?).ok()?;
    let mut out = String::with_capacity(prefix.len() + replacement.len() + suffix.len());
    out.push_str(&prefix);
    out.push_str(replacement);
    out.push_str(&suffix);
    Some(out)
}

/// Builds the non-activating fix-panel fallback payload for a `>30%` word edit rewrite.
///
/// Prefers the whole-draft edit percentage when it exceeds 30%; otherwise checks each
/// matching paragraph (since `ActiveEditorEngine` flags `large_rewrite` per paragraph)
/// and returns `None` rather than ever displaying a misleading `<= 30%` figure.
pub(crate) fn large_rewrite_fallback(original: &str, corrected: &str) -> FixPanelContent {
    let whole_pct = word_edit_distance_percent(original, corrected);
    let distance_percent = if whole_pct > 30 {
        Some(whole_pct)
    } else {
        let orig_paragraphs = split_paragraphs(original);
        let corr_paragraphs = split_paragraphs(corrected);
        (orig_paragraphs.len() == corr_paragraphs.len())
            .then(|| {
                orig_paragraphs
                    .iter()
                    .zip(&corr_paragraphs)
                    .map(|(orig, corr)| word_edit_distance_percent(orig, corr))
                    .max()
                    .filter(|&pct| pct > 30)
            })
            .flatten()
    };
    FixPanelContent {
        reason: FallbackReason::LargeRewrite { distance_percent },
        suggested_text: corrected.to_owned(),
        detail: None,
    }
}

/// Builds a stale-text fallback payload without touching the clipboard.
pub(crate) fn stale_text_fallback(suggested_text: &str, detail: Option<String>) -> FixPanelContent {
    FixPanelContent {
        reason: FallbackReason::StaleText,
        suggested_text: suggested_text.to_owned(),
        detail,
    }
}

/// Decides whether to apply a plain write, apply a rich `caret-keys` write, skip as
/// unchanged, or route to the non-activating floating fix panel.
pub(crate) fn plan_writeback(request: &WritebackRequest, live: &LiveDraftState) -> WritebackPlan {
    if equal_utf16(&request.checked_text, &request.corrected_text) {
        return WritebackPlan::Unchanged;
    }

    let expected_paragraphs = split_paragraphs(&request.checked_text);
    let live_paragraphs_or_text = match live {
        LiveDraftState::Unreadable => {
            return WritebackPlan::Fallback(stale_text_fallback(
                &request.corrected_text,
                Some(String::from("Focused field could not be re-read.")),
            ));
        }
        LiveDraftState::Plain(paragraphs) => {
            if !paragraphs_equal_utf16(paragraphs, &expected_paragraphs) {
                return WritebackPlan::Fallback(stale_text_fallback(&request.corrected_text, None));
            }
            LiveMatch::Plain(paragraphs.clone())
        }
        LiveDraftState::Rich(live_text) => {
            if !equal_utf16(live_text, &request.checked_text) {
                return WritebackPlan::Fallback(stale_text_fallback(&request.corrected_text, None));
            }
            LiveMatch::Rich(live_text.clone())
        }
    };

    if request.rewrite_guard == RewriteGuard::CheckLargeRewrite
        && is_large_rewrite(&request.checked_text, &request.corrected_text)
    {
        return WritebackPlan::Fallback(large_rewrite_fallback(
            &request.checked_text,
            &request.corrected_text,
        ));
    }

    match (request.kind, live_paragraphs_or_text) {
        (DraftKind::Plain, LiveMatch::Plain(paragraphs)) => {
            let wanted_count = split_paragraphs(&request.corrected_text).len();
            if wanted_count != paragraphs.len() {
                return WritebackPlan::Fallback(FixPanelContent {
                    reason: FallbackReason::RichDraftStructureGuard,
                    suggested_text: request.corrected_text.clone(),
                    detail: Some(String::from(
                        "Suggestion changes the paragraph count; copy to apply.",
                    )),
                });
            }
            WritebackPlan::ApplyPlain {
                expected_paragraphs: paragraphs,
                corrected_text: request.corrected_text.clone(),
            }
        }
        (DraftKind::Rich, LiveMatch::Rich(live_text)) => WritebackPlan::ApplyRich {
            bundle_id: request.app.bundle_id.clone(),
            checked_text: request.checked_text.clone(),
            live_text,
            corrected_text: request.corrected_text.clone(),
        },
        (DraftKind::Plain, LiveMatch::Rich(_)) | (DraftKind::Rich, LiveMatch::Plain(_)) => {
            WritebackPlan::Fallback(FixPanelContent {
                reason: FallbackReason::RichDraftStructureGuard,
                suggested_text: request.corrected_text.clone(),
                detail: Some(String::from(
                    "Draft formatting changed since it was checked.",
                )),
            })
        }
    }
}

enum LiveMatch {
    Plain(Vec<String>),
    Rich(String),
}

/// Maps the result of [`write_plain_draft`] to a [`WritebackResult`].
pub(crate) fn map_plain_write_result(
    result: Result<WriteOutcome, AxError>,
    corrected_text: &str,
) -> WritebackResult {
    match result {
        Ok(WriteOutcome::Unchanged) => WritebackResult::Unchanged,
        Ok(WriteOutcome::Written { .. }) => WritebackResult::Applied,
        Err(AxError::StaleText) => {
            WritebackResult::Fallback(stale_text_fallback(corrected_text, None))
        }
        Err(AxError::RichDraft(reason)) => WritebackResult::Fallback(FixPanelContent {
            reason: FallbackReason::RichDraftStructureGuard,
            suggested_text: corrected_text.to_owned(),
            detail: Some(reason.to_string()),
        }),
        Err(err) => WritebackResult::Fallback(FixPanelContent {
            reason: FallbackReason::RichDraftMarkerOrFocusFailed,
            suggested_text: corrected_text.to_owned(),
            detail: Some(err.to_string()),
        }),
    }
}

/// Maps a [`RichFallbackReason`] (and partial-apply counts) into the fix panel reason and detail.
pub(crate) fn map_rich_fallback_reason(
    reason: RichFallbackReason,
    hunks_applied: usize,
    total_hunks: usize,
) -> (FallbackReason, Option<String>) {
    let (mapped, mut detail) = match reason {
        RichFallbackReason::MentionGuard { .. } => (FallbackReason::RichDraftMentionGuard, None),
        RichFallbackReason::EmbeddedObject { .. } => {
            (FallbackReason::RichDraftEmbeddedObject, None)
        }
        RichFallbackReason::StructureGuard { detail } => {
            (FallbackReason::RichDraftStructureGuard, Some(detail))
        }
        RichFallbackReason::MarkerOrFocusFailed { detail } => {
            (FallbackReason::RichDraftMarkerOrFocusFailed, Some(detail))
        }
        RichFallbackReason::StaleText => (FallbackReason::StaleText, None),
    };
    if hunks_applied > 0 {
        let partial = format!("Applied {hunks_applied} of {total_hunks} edits before stopping.");
        detail = Some(match detail {
            Some(existing) => format!("{existing} {partial}"),
            None => partial,
        });
    }
    (mapped, detail)
}

/// Maps the outcome of [`write_rich_draft`] to a [`WritebackResult`].
pub(crate) fn map_rich_write_outcome(
    outcome: CaretKeysOutcome,
    corrected_text: &str,
) -> WritebackResult {
    match outcome {
        CaretKeysOutcome::Unchanged => WritebackResult::Unchanged,
        CaretKeysOutcome::Applied { .. } => WritebackResult::Applied,
        CaretKeysOutcome::Fallback {
            reason,
            hunks_applied,
            total_hunks,
        } => {
            let (mapped, detail) = map_rich_fallback_reason(reason, hunks_applied, total_hunks);
            WritebackResult::Fallback(FixPanelContent {
                reason: mapped,
                suggested_text: corrected_text.to_owned(),
                detail,
            })
        }
    }
}

/// Reads the live draft state from `field` without modifying selection or clipboard.
pub(crate) fn read_live_draft_state(field: &AXUIElement) -> LiveDraftState {
    if let Ok(paragraphs) = read_plain_paragraphs(field)
        && !paragraphs.is_empty()
    {
        return LiveDraftState::Plain(paragraphs);
    }
    match read_ax_value(field) {
        Some(raw) => LiveDraftState::Rich(paragraphs_to_text(&split_paragraphs(&raw))),
        None => LiveDraftState::Unreadable,
    }
}

/// Re-reads the live field, runs all safety guardrails, and performs the appropriate
/// in-place write (`write_plain_draft` or `write_rich_draft`) or returns a fix-panel fallback.
pub(crate) fn execute_writeback(
    field: &AXUIElement,
    request: &WritebackRequest,
) -> WritebackResult {
    let live = read_live_draft_state(field);
    match plan_writeback(request, &live) {
        WritebackPlan::Unchanged => WritebackResult::Unchanged,
        WritebackPlan::Fallback(content) => WritebackResult::Fallback(content),
        WritebackPlan::ApplyPlain {
            expected_paragraphs,
            corrected_text,
        } => {
            let outcome = write_plain_draft(
                field,
                &expected_paragraphs,
                &corrected_text,
                WriteConfig::default(),
            );
            map_plain_write_result(outcome, &corrected_text)
        }
        WritebackPlan::ApplyRich {
            bundle_id,
            checked_text,
            live_text,
            corrected_text,
        } => {
            let snapshot =
                match capture_rich_snapshot(field, &bundle_id, &checked_text, Some(live_text)) {
                    Ok(snapshot) => snapshot,
                    Err(reason) => {
                        let (mapped, detail) = map_rich_fallback_reason(reason, 0, 0);
                        return WritebackResult::Fallback(FixPanelContent {
                            reason: mapped,
                            suggested_text: corrected_text,
                            detail,
                        });
                    }
                };
            let outcome = write_rich_draft(
                field,
                &snapshot,
                &corrected_text,
                CaretKeysConfig::default(),
            );
            map_rich_write_outcome(outcome, &corrected_text)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::ax::RichContentReason;

    use super::*;

    fn slack_instance() -> AppInstance {
        AppInstance {
            pid: 42,
            bundle_id: String::from("com.tinyspeck.slackmacgap"),
        }
    }

    fn request(kind: DraftKind, checked: &str, corrected: &str) -> WritebackRequest {
        WritebackRequest {
            app: slack_instance(),
            field_id: 7,
            kind,
            checked_text: checked.to_owned(),
            corrected_text: corrected.to_owned(),
            rewrite_guard: RewriteGuard::CheckLargeRewrite,
        }
    }

    #[test]
    fn applies_utf16_replacement_with_emoji_and_rejects_bad_ranges() {
        assert_eq!(
            apply_utf16_replacement("hi 😀 teh cat", 6, 9, "the"),
            Some(String::from("hi 😀 the cat")),
            "surrogate pair counts as 2 UTF-16 code units"
        );
        assert_eq!(
            apply_utf16_replacement("hello", 5, 5, "!"),
            Some(String::from("hello!")),
            "pure insertion at end succeeds"
        );
        assert_eq!(
            apply_utf16_replacement("hi 😀", 3, 4, "x"),
            None,
            "splitting a UTF-16 surrogate pair must fail"
        );
        assert_eq!(
            apply_utf16_replacement("hi", 2, 1, "x"),
            None,
            "inverted range must fail"
        );
        assert_eq!(
            apply_utf16_replacement("hi", 0, 3, "x"),
            None,
            "out-of-bounds range must fail"
        );
    }

    #[test]
    fn plans_plain_apply_and_maps_outcomes() {
        let req = request(
            DraftKind::Plain,
            "Helo world\n\nteh doc",
            "Hello world\n\nteh doc",
        );
        let live = LiveDraftState::Plain(vec![
            String::from("Helo world"),
            String::new(),
            String::from("teh doc"),
        ]);
        let plan = plan_writeback(&req, &live);
        assert_eq!(
            plan,
            WritebackPlan::ApplyPlain {
                expected_paragraphs: vec![
                    String::from("Helo world"),
                    String::new(),
                    String::from("teh doc"),
                ],
                corrected_text: String::from("Hello world\n\nteh doc"),
            },
            "matching plain draft should use write_plain_draft"
        );

        let written = map_plain_write_result(
            Ok(WriteOutcome::Written {
                settle_elapsed: Duration::from_millis(12),
                widest_selection: 0,
                caret_target: Some(5),
                caret_status: None,
            }),
            "Hello world\n\nteh doc",
        );
        assert_eq!(written, WritebackResult::Applied, "written maps to Applied");

        let rich_err = map_plain_write_result(
            Err(AxError::RichDraft(RichContentReason::BlockQuote {
                index: 0,
                level: 1,
            })),
            "Hello world",
        );
        assert!(
            matches!(
                rich_err,
                WritebackResult::Fallback(FixPanelContent {
                    reason: FallbackReason::RichDraftStructureGuard,
                    ..
                })
            ),
            "RichDraft error must fall back to structure guard, got {rich_err:?}"
        );
    }

    #[test]
    fn plans_rich_apply_and_refuses_plain_write_on_rich_live_field() {
        let req = request(
            DraftKind::Rich,
            "Hey @alice, teh draft is ready for review today.",
            "Hey @alice, the draft is ready for review today.",
        );
        let live = LiveDraftState::Rich(String::from(
            "Hey @alice, teh draft is ready for review today.",
        ));
        assert_eq!(
            plan_writeback(&req, &live),
            WritebackPlan::ApplyRich {
                bundle_id: String::from("com.tinyspeck.slackmacgap"),
                checked_text: req.checked_text.clone(),
                live_text: req.checked_text.clone(),
                corrected_text: req.corrected_text.clone(),
            },
            "matching rich draft should use caret-keys write_rich_draft"
        );

        let plain_req = request(
            DraftKind::Plain,
            "Hey @alice, teh draft is ready",
            "Hey @alice, the draft is ready",
        );
        let plan = plan_writeback(
            &plain_req,
            &LiveDraftState::Rich(plain_req.checked_text.clone()),
        );
        assert!(
            matches!(
                plan,
                WritebackPlan::Fallback(FixPanelContent {
                    reason: FallbackReason::RichDraftStructureGuard,
                    ..
                })
            ),
            "plain request must never write whole-AXValue to a live rich draft, got {plan:?}"
        );
    }

    #[test]
    fn detects_stale_text_via_utf16_including_bom_and_unreadable() {
        let req = request(DraftKind::Plain, "hi 😀 teh", "hi 😀 the");
        let mutated_live = LiveDraftState::Plain(vec![String::from("hi 😀 teh!")]);
        assert!(
            matches!(
                plan_writeback(&req, &mutated_live),
                WritebackPlan::Fallback(FixPanelContent {
                    reason: FallbackReason::StaleText,
                    ..
                })
            ),
            "live text mutation must produce StaleText fallback"
        );

        let bom_live = LiveDraftState::Rich(String::from("hi 😀\u{FEFF} teh"));
        let rich_req = request(DraftKind::Rich, "hi 😀 teh", "hi 😀 the");
        assert!(
            matches!(
                plan_writeback(&rich_req, &bom_live),
                WritebackPlan::Fallback(FixPanelContent {
                    reason: FallbackReason::StaleText,
                    ..
                })
            ),
            "UTF-16 difference (including BOM) must produce StaleText fallback"
        );

        assert!(
            matches!(
                plan_writeback(&req, &LiveDraftState::Unreadable),
                WritebackPlan::Fallback(FixPanelContent {
                    reason: FallbackReason::StaleText,
                    ..
                })
            ),
            "unreadable live field must produce StaleText fallback"
        );
    }

    #[test]
    fn routes_large_rewrite_over_30_percent_to_fallback_panel() {
        let original = "one two three four five six seven eight nine ten";
        let rewritten = "one two three four five six SEVEN EIGHT NINE TEN";
        let req = request(DraftKind::Plain, original, rewritten);
        let live = LiveDraftState::Plain(vec![original.to_owned()]);
        match plan_writeback(&req, &live) {
            WritebackPlan::Fallback(FixPanelContent {
                reason:
                    FallbackReason::LargeRewrite {
                        distance_percent: Some(pct),
                    },
                suggested_text,
                ..
            }) => {
                assert_eq!(pct, 40, "4/10 words changed should report 40%");
                assert_eq!(suggested_text, rewritten, "suggested text preserved");
            }
            other => panic!("expected LargeRewrite fallback, got {other:?}"),
        }

        // Exact 30% boundary (3/10 words) is still allowed to apply in place.
        let boundary = "one two three four five six seven EIGHT NINE TEN";
        let boundary_req = request(DraftKind::Plain, original, boundary);
        assert!(
            matches!(
                plan_writeback(&boundary_req, &live),
                WritebackPlan::ApplyPlain { .. }
            ),
            "exact 30% word edit distance must still apply in place"
        );
    }

    #[test]
    fn user_confirmed_apply_bypasses_large_rewrite_guard_on_short_drafts() {
        let two_word_req = WritebackRequest {
            rewrite_guard: RewriteGuard::UserConfirmed,
            ..request(DraftKind::Plain, "type smthing", "type something")
        };
        let two_word_live = LiveDraftState::Plain(vec![String::from("type smthing")]);
        assert!(
            matches!(
                plan_writeback(&two_word_req, &two_word_live),
                WritebackPlan::ApplyPlain { .. }
            ),
            "50% user-confirmed single-word fix on a 2-word draft must apply in place"
        );

        let one_word_req = WritebackRequest {
            rewrite_guard: RewriteGuard::UserConfirmed,
            ..request(DraftKind::Plain, "smthing", "something")
        };
        let one_word_live = LiveDraftState::Plain(vec![String::from("smthing")]);
        assert!(
            matches!(
                plan_writeback(&one_word_req, &one_word_live),
                WritebackPlan::ApplyPlain { .. }
            ),
            "100% user-confirmed fix on a 1-word draft must apply in place"
        );
    }

    #[test]
    fn maps_blocked_rich_edit_reasons_and_partial_apply_details() {
        let cases = [
            (
                RichFallbackReason::MentionGuard { range: (4, 10) },
                FallbackReason::RichDraftMentionGuard,
            ),
            (
                RichFallbackReason::EmbeddedObject {
                    range: Some((8, 9)),
                },
                FallbackReason::RichDraftEmbeddedObject,
            ),
            (
                RichFallbackReason::StructureGuard {
                    detail: String::from("crossed paragraph"),
                },
                FallbackReason::RichDraftStructureGuard,
            ),
            (
                RichFallbackReason::MarkerOrFocusFailed {
                    detail: String::from("marker drifted"),
                },
                FallbackReason::RichDraftMarkerOrFocusFailed,
            ),
            (RichFallbackReason::StaleText, FallbackReason::StaleText),
        ];

        for (raw, expected) in cases {
            let result = map_rich_write_outcome(
                CaretKeysOutcome::Fallback {
                    reason: raw,
                    hunks_applied: 1,
                    total_hunks: 3,
                },
                "corrected text",
            );
            match result {
                WritebackResult::Fallback(content) => {
                    assert_eq!(content.reason, expected, "mapped fallback reason mismatch");
                    assert_eq!(
                        content.suggested_text, "corrected text",
                        "suggested text preserved for Copy"
                    );
                    assert!(
                        content
                            .detail
                            .as_deref()
                            .is_some_and(|d| d.contains("Applied 1 of 3")),
                        "partial apply progress should be included in detail: {:?}",
                        content.detail
                    );
                }
                other => panic!("expected Fallback, got {other:?}"),
            }
        }

        assert_eq!(
            map_rich_write_outcome(
                CaretKeysOutcome::Applied {
                    hunks_applied: 2,
                    caret_restored: true,
                },
                "corrected",
            ),
            WritebackResult::Applied,
            "successful rich apply maps to Applied"
        );
    }
}
