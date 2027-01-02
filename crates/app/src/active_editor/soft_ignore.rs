//! Ephemeral soft-ignore tracking with exponential decaying backoff.
//!
//! When a user clicks `Ignore` (`fix_panel.ignore`) on a suggestion, the word or
//! insertion hides immediately and is suppressed for a growing cooldown window
//! (`5m -> 10m -> 20m -> ...`, capped at `24h`) without permanently altering any
//! dictionary. Closing via `[×]` (`fix_panel.dismiss`), `Escape`, or outside
//! click never records a soft-ignore signal.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use slacker_ui::SuggestionContent;

use crate::active_editor::engine::SuggestionSpan;

/// Initial suppression window after the first soft-ignore on a key (5 minutes).
pub(crate) const BASE_SOFT_IGNORE_COOLDOWN: Duration = Duration::from_mins(5);
/// Maximum suppression window so a soft-ignore never acts as a permanent mute (24 hours).
pub(crate) const MAX_SOFT_IGNORE_COOLDOWN: Duration = Duration::from_hours(24);

/// Normalized identity for a soft-ignored suggestion.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum IgnoreKey {
    /// Original flagged word or phrase (trimmed and lowercased).
    WordOrPhrase(String),
    /// Pure insertion with an empty original span (replacement trimmed and lowercased).
    Insertion(String),
}

impl IgnoreKey {
    /// Derives the normalized ignore key from an `(original, replacement)` pair.
    pub(crate) fn from_pair(original: &str, replacement: &str) -> Option<Self> {
        let orig = original.trim().to_lowercase();
        if !orig.is_empty() {
            return Some(Self::WordOrPhrase(orig));
        }
        let repl = replacement.trim().to_lowercase();
        if !repl.is_empty() {
            return Some(Self::Insertion(repl));
        }
        None
    }

    pub(crate) fn from_suggestion(suggestion: &SuggestionContent) -> Option<Self> {
        Self::from_pair(&suggestion.original, &suggestion.replacement)
    }

    pub(crate) fn from_span(span: &SuggestionSpan) -> Option<Self> {
        Self::from_pair(&span.original, &span.replacement)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IgnoreEntry {
    count: u32,
    last_cooldown: Duration,
    suppressed_until: Instant,
}

/// Computes `BASE_SOFT_IGNORE_COOLDOWN * 2^(count - 1)`, capped at `MAX_SOFT_IGNORE_COOLDOWN`.
pub(crate) fn cooldown_for_count(count: u32) -> Duration {
    if count == 0 {
        return Duration::ZERO;
    }
    let shift = count.saturating_sub(1).min(31);
    let factor = 1_u32.checked_shl(shift).unwrap_or(u32::MAX);
    BASE_SOFT_IGNORE_COOLDOWN
        .saturating_mul(factor)
        .min(MAX_SOFT_IGNORE_COOLDOWN)
}

/// Tracks soft-ignored words and insertions with decaying exponential backoff.
#[derive(Debug, Default)]
pub(crate) struct SoftIgnoreTracker {
    entries: HashMap<IgnoreKey, IgnoreEntry>,
}

impl SoftIgnoreTracker {
    pub(crate) fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    /// Records a soft-ignore signal for `suggestion` at `now` and returns the
    /// applied suppression cooldown.
    ///
    /// If the previous cooldown expired and stayed quiet for at least one full
    /// additional cooldown interval, the backoff count decays down by 1 before
    /// incrementing so old ignores naturally fade over time.
    pub(crate) fn record_ignore(
        &mut self,
        suggestion: &SuggestionContent,
        now: Instant,
    ) -> Option<Duration> {
        let key = IgnoreKey::from_suggestion(suggestion)?;
        let count = match self.entries.get(&key) {
            None => 1,
            Some(prev) => {
                let quiet = prev
                    .suppressed_until
                    .checked_add(prev.last_cooldown)
                    .is_some_and(|threshold| now >= threshold);
                let decayed = if quiet {
                    prev.count.saturating_sub(1)
                } else {
                    prev.count
                };
                decayed.saturating_add(1)
            }
        };
        let cooldown = cooldown_for_count(count);
        let suppressed_until = now.checked_add(cooldown)?;
        self.entries.insert(
            key,
            IgnoreEntry {
                count,
                last_cooldown: cooldown,
                suppressed_until,
            },
        );
        Some(cooldown)
    }

    /// Returns `true` if `key` is still inside its active suppression window at `now`.
    #[cfg_attr(not(test), expect(dead_code, reason = "used by unit tests"))]
    pub(crate) fn is_key_suppressed(&self, key: &IgnoreKey, now: Instant) -> bool {
        self.entries
            .get(key)
            .is_some_and(|entry| now < entry.suppressed_until)
    }

    /// Returns `true` if `span` matches an actively soft-ignored key at `now`.
    pub(crate) fn is_span_suppressed(&self, span: &SuggestionSpan, now: Instant) -> bool {
        IgnoreKey::from_span(span)
            .and_then(|key| self.entries.get(&key))
            .is_some_and(|entry| now < entry.suppressed_until)
    }

    /// Filters out spans that are currently soft-ignored at `now`.
    pub(crate) fn filter_suggestions(
        &self,
        suggestions: Vec<SuggestionSpan>,
        now: Instant,
    ) -> Vec<SuggestionSpan> {
        suggestions
            .into_iter()
            .filter(|span| !self.is_span_suppressed(span, now))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn suggestion(original: &str, replacement: &str) -> SuggestionContent {
        SuggestionContent {
            paragraph_index: 0,
            span_index: 0,
            start_utf16: 0,
            end_utf16: original.encode_utf16().count(),
            original: original.to_owned(),
            replacement: replacement.to_owned(),
            explanation: SuggestionContent::default_explanation(original, replacement),
            detail: None,
        }
    }

    fn span(original: &str, replacement: &str) -> SuggestionSpan {
        SuggestionSpan {
            paragraph_index: 0,
            start_utf16: 0,
            end_utf16: original.encode_utf16().count(),
            original: original.to_owned(),
            replacement: replacement.to_owned(),
            alternatives: Vec::new(),
            category: slacker_ui::UnderlineCategory::Spelling,
            source: crate::active_editor::SuggestionSource::Harper,
        }
    }

    #[test]
    fn exponential_backoff_grows_and_caps_at_max_cooldown() {
        assert_eq!(cooldown_for_count(0), Duration::ZERO);
        assert_eq!(cooldown_for_count(1), BASE_SOFT_IGNORE_COOLDOWN);
        assert_eq!(cooldown_for_count(2), BASE_SOFT_IGNORE_COOLDOWN * 2);
        assert_eq!(cooldown_for_count(3), BASE_SOFT_IGNORE_COOLDOWN * 4);
        assert_eq!(cooldown_for_count(100), MAX_SOFT_IGNORE_COOLDOWN);
    }

    #[test]
    fn suppresses_case_insensitively_and_expires_after_cooldown() {
        let mut tracker = SoftIgnoreTracker::new();
        let t0 = Instant::now();
        let first = tracker
            .record_ignore(&suggestion("  Teh ", "the"), t0)
            .expect("cooldown recorded");
        assert_eq!(first, BASE_SOFT_IGNORE_COOLDOWN);

        let teh_span = span("teh", "the");
        let other_span = span("adn", "and");
        assert!(tracker.is_span_suppressed(&teh_span, t0));
        let before_expiry = (t0 + first)
            .checked_sub(Duration::from_secs(1))
            .expect("cooldown expiry minus 1s should stay valid");
        assert!(tracker.is_span_suppressed(&teh_span, before_expiry));
        assert!(!tracker.is_span_suppressed(&teh_span, t0 + first));
        assert!(!tracker.is_span_suppressed(&other_span, t0));

        let filtered = tracker.filter_suggestions(vec![teh_span, other_span.clone()], t0);
        assert_eq!(filtered, vec![other_span], "ignored span filtered out");

        // Second ignore shortly after expiry doubles cooldown.
        let t1 = t0 + first + Duration::from_secs(10);
        let second = tracker
            .record_ignore(&suggestion("teh", "ten"), t1)
            .expect("second cooldown");
        assert_eq!(second, BASE_SOFT_IGNORE_COOLDOWN * 2);
    }

    #[test]
    fn decays_backoff_after_quiet_period_and_handles_pure_insertions() {
        let mut tracker = SoftIgnoreTracker::new();
        let t0 = Instant::now();
        let c1 = tracker
            .record_ignore(&suggestion("jargon", "jordan"), t0)
            .expect("first cooldown");
        let c2 = tracker
            .record_ignore(&suggestion("jargon", "jordan"), t0 + Duration::from_secs(5))
            .expect("second cooldown");
        assert_eq!(c2, c1 * 2);

        // Wait past suppressed_until + last_cooldown so backoff count decays by 1.
        let t_later = t0 + Duration::from_secs(5) + c2 + c2;
        let c3 = tracker
            .record_ignore(&suggestion("jargon", "jordan"), t_later)
            .expect("decayed cooldown");
        assert_eq!(
            c3, c2,
            "decayed from count=2 to 1, then incremented back to 2"
        );

        // Pure insertions key on normalized replacement text.
        let ins_key = IgnoreKey::from_pair("", "Very").expect("insertion key");
        assert_eq!(
            tracker.record_ignore(&suggestion("", "very"), t0),
            Some(BASE_SOFT_IGNORE_COOLDOWN)
        );
        assert!(tracker.is_key_suppressed(&ins_key, t0));
        assert_eq!(
            IgnoreKey::from_pair("   ", "  "),
            None,
            "blank pair has no ignore key"
        );
    }
}
