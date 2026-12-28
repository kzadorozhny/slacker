//! Pure NSH view and payload types for the non-activating floating fix panel.

use nsh_base::{button, theme};
use nsh_core::{
    EllipsizeMode, LiveRegion,
    access::Capabilities,
    element::{AdaptiveColor, Signal},
    prelude::{
        AccessibilityRole, Accessible, ComponentBuilder, FontWeight, Interactive, IntoElement,
        ParentElement, Styled, component, dynamic, effect, host_post, on_host_event, px, signal,
        text, view, when,
    },
};
use serde_json::{Value as JsonValue, json};

use crate::typography::{DEFAULT_UI_FONT_SIZE, type_scale};

/// Default panel width in `AppKit` points.
pub const PANEL_WIDTH: f64 = 420.0;
/// Minimum panel height in `AppKit` points.
pub const MIN_PANEL_HEIGHT: f64 = 188.0;
/// Maximum panel height in `AppKit` points.
pub const MAX_PANEL_HEIGHT: f64 = 320.0;
/// Maximum number of dictionary quick-pick replacement pills rendered at once.
pub const MAX_DICTIONARY_CHOICES: usize = 5;
/// Maximum number of wrapped lines rendered in diff and fallback previews.
pub const MAX_PREVIEW_LINES: u32 = 4;

/// Estimated characters per wrapped line inside the preview body.
const APPROX_CHARS_PER_LINE: usize = 52;
/// Estimated characters per pill row before wrapping.
const APPROX_CHOICE_CHARS_PER_ROW: usize = 36;
/// Vertical chrome (header, status block, footer, padding, gaps) excluding body text.
const BASE_CHROME_HEIGHT: f64 = 168.0;
/// Vertical padding added when a secondary detail line is present.
const DETAIL_EXTRA_HEIGHT: f64 = 20.0;
/// Estimated line height of the body text in points.
const BODY_LINE_HEIGHT: f64 = 20.0;
/// Extra vertical padding inside the clickable diff button container.
const DIFF_BUTTON_PADDING_Y: f64 = 8.0;
/// Estimated row height of a dictionary quick-pick pill row including gap.
const PILL_ROW_HEIGHT: f64 = 34.0;
/// Safety cap on `orig_words.len() * repl_words.len()` for LCS word-level diffing.
const MAX_LCS_CELLS: usize = 25_000;

/// Host-to-NSH event updating the displayed suggestion or fallback/review payload.
pub const FIX_PANEL_EVENT_SHOW: &str = "fix_panel.show";
/// NSH-to-host post fired when the user applies a suggestion or dictionary pill.
pub const FIX_PANEL_POST_APPLY: &str = "fix_panel.apply";
/// NSH-to-host post fired when the user presses Copy in fallback mode.
pub const FIX_PANEL_POST_COPY: &str = "fix_panel.copy";
/// NSH-to-host post fired when the user closes the panel without ignoring.
pub const FIX_PANEL_POST_DISMISS: &str = "fix_panel.dismiss";
/// NSH-to-host post fired when the user soft-ignores a suggestion.
pub const FIX_PANEL_POST_IGNORE: &str = "fix_panel.ignore";

// Opaque Light/Dark semantic tokens for diff spans, hover states, pills, and accent dots.
// Tint backgrounds are opaque sRGB blended over popover (#FFFFFF light / #171717 dark)
// so WCAG contrast checks on span_style() are exact without alpha compositing.
const DIFF_REMOVED_FG: AdaptiveColor = AdaptiveColor::rgb(0x99_1B_1B, 0xFC_A5_A5);
const DIFF_REMOVED_BG: AdaptiveColor = AdaptiveColor::rgb(0xFE_E2_E2, 0x45_1A_1A);
const DIFF_ADDED_FG: AdaptiveColor = AdaptiveColor::rgb(0x16_65_34, 0x86_EF_AC);
const DIFF_ADDED_BG: AdaptiveColor = AdaptiveColor::rgb(0xDC_FC_E7, 0x14_33_22);

const INTERACTIVE_HOVER_BG: AdaptiveColor = AdaptiveColor::rgb(0xF3_F4_F6, 0x26_26_26);
const INTERACTIVE_ACTIVE_BG: AdaptiveColor = AdaptiveColor::rgb(0xE5_E7_EB, 0x33_33_33);

const PILL_FG: AdaptiveColor = AdaptiveColor::rgb(0x18_18_1B, 0xFA_FA_FA);
const PILL_BG: AdaptiveColor = AdaptiveColor::rgb(0xF4_F4_F5, 0x27_27_2A);
const PILL_BORDER: AdaptiveColor = AdaptiveColor::rgb(0xD4_D4_D8, 0x3F_3F_46);
const PILL_HOVER_BG: AdaptiveColor = AdaptiveColor::rgb(0xE4_E4_E7, 0x3F_3F_46);
const PILL_HOVER_BORDER: AdaptiveColor = AdaptiveColor::rgb(0xA1_A1_AA, 0x52_52_5B);

const DOT_SUGGESTION: AdaptiveColor = AdaptiveColor::rgb(0x25_63_EB, 0x60_A5_FA);
const DOT_AI_REWRITE: AdaptiveColor = AdaptiveColor::rgb(0x7C_3A_ED, 0xA7_8B_FA);
const DOT_BLOCKED: AdaptiveColor = AdaptiveColor::rgb(0xDC_26_26, 0xF8_71_71);
const DOT_REVIEW: AdaptiveColor = AdaptiveColor::rgb(0xD9_77_06, 0xFB_BF_24);
const DOT_OUTDATED: AdaptiveColor = AdaptiveColor::rgb(0x6B_72_80, 0x9C_A3_AF);

fn wrapped_line_count(value: &str) -> usize {
    value
        .split('\n')
        .map(|line| {
            let chars = line.chars().count();
            chars.max(1).div_ceil(APPROX_CHARS_PER_LINE)
        })
        .sum::<usize>()
        .max(1)
}

fn estimated_pill_rows(choices: &[String]) -> usize {
    let mut rows = 1usize;
    let mut used = 0usize;
    for choice in choices.iter().take(MAX_DICTIONARY_CHOICES) {
        let width = choice.chars().count() + 6;
        if used > 0 && used + width > APPROX_CHOICE_CHARS_PER_ROW {
            rows += 1;
            used = width;
        } else {
            used += width;
        }
    }
    rows
}

fn detail_extra(detail: Option<&str>) -> f64 {
    if detail.is_some_and(|s| !s.is_empty()) {
        DETAIL_EXTRA_HEIGHT
    } else {
        0.0
    }
}

fn lines_to_f64(lines: usize) -> f64 {
    f64::from(u32::try_from(lines).unwrap_or(u32::MAX))
}

fn clamped_preview_lines(value: &str) -> usize {
    wrapped_line_count(value).min(usize::try_from(MAX_PREVIEW_LINES).unwrap_or(4))
}

fn diff_preview_text(original: &str, replacement: &str) -> String {
    if original.is_empty() {
        return replacement.to_owned();
    }
    if replacement.is_empty() {
        return original.to_owned();
    }
    let mut combined = String::with_capacity(original.len() + replacement.len() + 1);
    for (idx, segment) in compute_word_diff(original, replacement)
        .into_iter()
        .enumerate()
    {
        if idx > 0 {
            combined.push(' ');
        }
        combined.push_str(segment.text());
    }
    combined
}

/// Estimates panel height in points from the suggested text and optional detail line.
pub fn estimate_panel_height(suggested_text: &str, detail: Option<&str>) -> f64 {
    let lines = clamped_preview_lines(suggested_text);
    let raw = BASE_CHROME_HEIGHT + detail_extra(detail) + lines_to_f64(lines) * BODY_LINE_HEIGHT;
    raw.clamp(MIN_PANEL_HEIGHT, MAX_PANEL_HEIGHT)
}

/// Estimates panel height in points for any [`FixPanelPayload`] mode.
pub fn estimate_payload_height(payload: &FixPanelPayload) -> f64 {
    match payload {
        FixPanelPayload::Fallback(content) => {
            estimate_panel_height(&content.suggested_text, content.detail.as_deref())
        }
        FixPanelPayload::DictionaryChoices(dict) => {
            let rows = estimated_pill_rows(&dict.choices);
            let explanation_extra = wrapped_line_count(&dict.explanation).saturating_sub(1);
            let raw = BASE_CHROME_HEIGHT
                + detail_extra(dict.detail.as_deref())
                + lines_to_f64(rows) * PILL_ROW_HEIGHT
                + lines_to_f64(explanation_extra) * BODY_LINE_HEIGHT;
            raw.clamp(MIN_PANEL_HEIGHT, MAX_PANEL_HEIGHT)
        }
        FixPanelPayload::Suggestion(suggestion) => estimate_suggestion_height(suggestion),
        FixPanelPayload::SuggestionVariants(group) => group
            .variants
            .iter()
            .map(estimate_suggestion_height)
            .fold(MIN_PANEL_HEIGHT, f64::max),
    }
}

fn estimate_suggestion_height(suggestion: &SuggestionContent) -> f64 {
    let preview = diff_preview_text(&suggestion.original, &suggestion.replacement);
    let lines = clamped_preview_lines(&preview);
    let explanation_extra = wrapped_line_count(&suggestion.explanation).saturating_sub(1);
    let raw = BASE_CHROME_HEIGHT
        + DIFF_BUTTON_PADDING_Y
        + detail_extra(suggestion.detail.as_deref())
        + lines_to_f64(lines + explanation_extra) * BODY_LINE_HEIGHT;
    raw.clamp(MIN_PANEL_HEIGHT, MAX_PANEL_HEIGHT)
}

/// Builds least-privilege NSH host capabilities for [`FixPanelView`].
///
/// # Panics
///
/// Panics if the static capability grant JSON is rejected by `nsh_core`.
pub fn fix_panel_capabilities() -> Capabilities {
    let grants = json!({
        "host": [
            FIX_PANEL_POST_APPLY,
            FIX_PANEL_POST_COPY,
            FIX_PANEL_POST_DISMISS,
            FIX_PANEL_POST_IGNORE,
        ]
    });
    Capabilities::from_json(&grants)
        .expect("static fix-panel host capability grant JSON must be valid")
}

/// Semantic category controlling header title, pill badge, and accent dot for a suggestion card.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SuggestionBadge {
    /// Localized spelling or grammar suggestion (`"Suggested fix"` / `"Suggestion"`).
    #[default]
    Suggestion,
    /// Full-sentence or selection rewrite (`"Suggested rewrite"` / `"AI Rewrite"`).
    AiRewrite,
}

impl SuggestionBadge {
    /// Short heading displayed in the quiet panel header.
    pub const fn title(self) -> &'static str {
        match self {
            Self::Suggestion => "Suggested fix",
            Self::AiRewrite => "Suggested rewrite",
        }
    }

    /// Status pill badge displayed next to the heading.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Suggestion => "Suggestion",
            Self::AiRewrite => "AI Rewrite",
        }
    }

    const fn dot_color(self) -> AdaptiveColor {
        match self {
            Self::Suggestion => DOT_SUGGESTION,
            Self::AiRewrite => DOT_AI_REWRITE,
        }
    }

    const fn tag(self) -> &'static str {
        match self {
            Self::Suggestion => "suggestion",
            Self::AiRewrite => "ai_rewrite",
        }
    }

    fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "suggestion" => Some(Self::Suggestion),
            "ai_rewrite" => Some(Self::AiRewrite),
            _ => None,
        }
    }
}

/// Why a check result was routed to the floating fix panel instead of written in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FallbackReason {
    /// A rich-draft edit overlapped a mention node.
    RichDraftMentionGuard,
    /// A rich-draft edit overlapped an embedded object (`U+FFFC`).
    RichDraftEmbeddedObject,
    /// A rich-draft edit was blocked by structural formatting guards.
    RichDraftStructureGuard,
    /// AX text-marker walking or focus verification failed during a rich-draft edit.
    RichDraftMarkerOrFocusFailed,
    /// The LLM rewrite exceeded the 30% word-level edit distance guardrail.
    LargeRewrite { distance_percent: Option<u8> },
    /// The draft changed while the check was in flight.
    StaleText,
}

impl FallbackReason {
    /// Short heading displayed at the top of the panel.
    pub const fn title(&self) -> &'static str {
        match self {
            Self::RichDraftMentionGuard => "Mention protected",
            Self::RichDraftEmbeddedObject => "Embedded item protected",
            Self::RichDraftStructureGuard => "Rich draft not edited",
            Self::RichDraftMarkerOrFocusFailed => "Could not apply in place",
            Self::LargeRewrite { .. } => "Large rewrite",
            Self::StaleText => "Draft changed",
        }
    }

    /// Short status badge displayed next to the heading.
    pub const fn badge(&self) -> &'static str {
        match self {
            Self::RichDraftMentionGuard
            | Self::RichDraftEmbeddedObject
            | Self::RichDraftStructureGuard
            | Self::RichDraftMarkerOrFocusFailed => "Blocked",
            Self::LargeRewrite { .. } => "Review",
            Self::StaleText => "Outdated",
        }
    }

    const fn dot_color(&self) -> AdaptiveColor {
        match self {
            Self::RichDraftMentionGuard
            | Self::RichDraftEmbeddedObject
            | Self::RichDraftStructureGuard
            | Self::RichDraftMarkerOrFocusFailed => DOT_BLOCKED,
            Self::LargeRewrite { .. } => DOT_REVIEW,
            Self::StaleText => DOT_OUTDATED,
        }
    }

    /// Human-readable explanation shown beneath the heading.
    pub fn message(&self) -> String {
        match self {
            Self::RichDraftMentionGuard => {
                String::from("The fix touched a mention, so nothing was changed in place.")
            }
            Self::RichDraftEmbeddedObject => {
                String::from("The fix touched an inline object or emoji, so nothing was changed.")
            }
            Self::RichDraftStructureGuard => {
                String::from("Rich formatting prevented a safe in-place edit.")
            }
            Self::RichDraftMarkerOrFocusFailed => {
                String::from("Could not safely locate the text in place. Copy the fix instead.")
            }
            Self::LargeRewrite {
                distance_percent: Some(pct),
            } => format!("Rewrite changed {pct}% of the draft (over 30%). Review before copying."),
            Self::LargeRewrite {
                distance_percent: None,
            } => String::from("Rewrite changed more than 30% of the draft. Review before copying."),
            Self::StaleText => {
                String::from("The draft changed during the check, so nothing was overwritten.")
            }
        }
    }

    const fn kind_tag(&self) -> &'static str {
        match self {
            Self::RichDraftMentionGuard => "rich_draft_mention",
            Self::RichDraftEmbeddedObject => "rich_draft_embedded_object",
            Self::RichDraftStructureGuard => "rich_draft_structure",
            Self::RichDraftMarkerOrFocusFailed => "rich_draft_marker_or_focus",
            Self::LargeRewrite { .. } => "large_rewrite",
            Self::StaleText => "stale_text",
        }
    }

    fn from_json(value: &JsonValue) -> Option<Self> {
        let kind = value.get("kind")?.as_str()?;
        match kind {
            "rich_draft_mention" => Some(Self::RichDraftMentionGuard),
            "rich_draft_embedded_object" => Some(Self::RichDraftEmbeddedObject),
            "rich_draft_structure" => Some(Self::RichDraftStructureGuard),
            "rich_draft_marker_or_focus" => Some(Self::RichDraftMarkerOrFocusFailed),
            "large_rewrite" => {
                let distance_percent = value
                    .get("distance_percent")
                    .and_then(JsonValue::as_u64)
                    .and_then(|n| u8::try_from(n).ok());
                Some(Self::LargeRewrite { distance_percent })
            }
            "stale_text" => Some(Self::StaleText),
            _ => None,
        }
    }
}

/// Content rendered inside the floating fix panel in fallback/review mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixPanelContent {
    pub reason: FallbackReason,
    pub suggested_text: String,
    pub detail: Option<String>,
}

impl Default for FixPanelContent {
    fn default() -> Self {
        Self {
            reason: FallbackReason::StaleText,
            suggested_text: String::new(),
            detail: None,
        }
    }
}

impl FixPanelContent {
    /// Encodes this content payload for the NSH host channel.
    pub fn to_json(&self) -> JsonValue {
        let distance_percent = match self.reason {
            FallbackReason::LargeRewrite { distance_percent } => distance_percent,
            FallbackReason::RichDraftMentionGuard
            | FallbackReason::RichDraftEmbeddedObject
            | FallbackReason::RichDraftStructureGuard
            | FallbackReason::RichDraftMarkerOrFocusFailed
            | FallbackReason::StaleText => None,
        };
        json!({
            "kind": self.reason.kind_tag(),
            "distance_percent": distance_percent,
            "suggested_text": self.suggested_text,
            "detail": self.detail,
        })
    }

    /// Decodes a content payload received over the NSH host channel.
    pub fn from_json(value: &JsonValue) -> Option<Self> {
        let reason = FallbackReason::from_json(value)?;
        let suggested_text = value
            .get("suggested_text")
            .and_then(JsonValue::as_str)?
            .to_owned();
        let detail = optional_non_empty_str(value, "detail");
        Some(Self {
            reason,
            suggested_text,
            detail,
        })
    }
}

/// Per-issue suggestion rendered when interacting with an active-editor underline (ADR 0009).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestionContent {
    pub paragraph_index: usize,
    pub span_index: usize,
    pub start_utf16: usize,
    pub end_utf16: usize,
    pub original: String,
    pub replacement: String,
    pub explanation: String,
    pub detail: Option<String>,
}

impl SuggestionContent {
    /// Builds a concise default explanation for a localized replacement, insertion, or deletion.
    pub fn default_explanation(original: &str, replacement: &str) -> String {
        if original.is_empty() {
            format!("Insert \"{replacement}\".")
        } else if replacement.is_empty() {
            format!("Remove \"{original}\".")
        } else {
            format!("Replace \"{original}\" with \"{replacement}\".")
        }
    }

    /// Encodes this suggestion payload for the NSH host channel.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "kind": "suggestion",
            "paragraph_index": self.paragraph_index,
            "span_index": self.span_index,
            "start_utf16": self.start_utf16,
            "end_utf16": self.end_utf16,
            "original": self.original,
            "replacement": self.replacement,
            "explanation": self.explanation,
            "detail": self.detail,
        })
    }

    /// Decodes a suggestion payload received over the NSH host channel.
    pub fn from_json(value: &JsonValue) -> Option<Self> {
        let (paragraph_index, span_index, start_utf16, end_utf16) = parse_utf16_span(value)?;
        let original = value
            .get("original")
            .and_then(JsonValue::as_str)?
            .to_owned();
        let replacement = value
            .get("replacement")
            .and_then(JsonValue::as_str)?
            .to_owned();
        let explanation = optional_non_empty_str(value, "explanation")
            .unwrap_or_else(|| Self::default_explanation(&original, &replacement));
        let detail = optional_non_empty_str(value, "detail");
        Some(Self {
            paragraph_index,
            span_index,
            start_utf16,
            end_utf16,
            original,
            replacement,
            explanation,
            detail,
        })
    }
}

/// Multiple single-word or short spelling replacements displayed as clickable pills.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictionaryChoicesContent {
    pub paragraph_index: usize,
    pub span_index: usize,
    pub start_utf16: usize,
    pub end_utf16: usize,
    pub original: String,
    /// Candidate replacements; at most [`MAX_DICTIONARY_CHOICES`] (5) are rendered.
    pub choices: Vec<String>,
    pub explanation: String,
    pub detail: Option<String>,
}

impl DictionaryChoicesContent {
    /// Builds a concise default explanation for a misspelled word with multiple choices.
    pub fn default_explanation(original: &str) -> String {
        format!("Choose a replacement for \"{original}\".")
    }

    /// Returns the visible slice capped at [`MAX_DICTIONARY_CHOICES`].
    pub fn visible_choices(&self) -> &[String] {
        let limit = self.choices.len().min(MAX_DICTIONARY_CHOICES);
        &self.choices[..limit]
    }

    /// Builds the [`SuggestionContent`] posted when the user clicks pill `index`.
    pub fn suggestion_for_choice(&self, index: usize) -> Option<SuggestionContent> {
        let choice = self.visible_choices().get(index)?;
        Some(self.suggestion_with_replacement(choice.clone()))
    }

    /// Builds a representative [`SuggestionContent`] for ignore/dismiss host payloads.
    pub fn primary_suggestion(&self) -> SuggestionContent {
        let replacement = self.choices.first().cloned().unwrap_or_default();
        self.suggestion_with_replacement(replacement)
    }

    fn suggestion_with_replacement(&self, replacement: String) -> SuggestionContent {
        SuggestionContent {
            paragraph_index: self.paragraph_index,
            span_index: self.span_index,
            start_utf16: self.start_utf16,
            end_utf16: self.end_utf16,
            original: self.original.clone(),
            replacement,
            explanation: self.explanation.clone(),
            detail: self.detail.clone(),
        }
    }

    /// Encodes this dictionary quick-pick payload for the NSH host channel.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "kind": "dictionary_choices",
            "paragraph_index": self.paragraph_index,
            "span_index": self.span_index,
            "start_utf16": self.start_utf16,
            "end_utf16": self.end_utf16,
            "original": self.original,
            "choices": self.choices,
            "explanation": self.explanation,
            "detail": self.detail,
        })
    }

    /// Decodes a dictionary quick-pick payload received over the NSH host channel.
    pub fn from_json(value: &JsonValue) -> Option<Self> {
        let (paragraph_index, span_index, start_utf16, end_utf16) = parse_utf16_span(value)?;
        let original = value
            .get("original")
            .and_then(JsonValue::as_str)?
            .to_owned();
        let choices: Vec<String> = value
            .get("choices")?
            .as_array()?
            .iter()
            .map(JsonValue::as_str)
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        if choices.is_empty() {
            return None;
        }
        let explanation = optional_non_empty_str(value, "explanation")
            .unwrap_or_else(|| Self::default_explanation(&original));
        let detail = optional_non_empty_str(value, "detail");
        Some(Self {
            paragraph_index,
            span_index,
            start_utf16,
            end_utf16,
            original,
            choices,
            explanation,
            detail,
        })
    }
}

/// Multi-word or AI rewrite suggestion holding one or more selectable variants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestionVariantsContent {
    pub badge: SuggestionBadge,
    /// Initial active variant index; clamped to `0..variants.len()`.
    pub initial_index: usize,
    pub variants: Vec<SuggestionContent>,
}

impl SuggestionVariantsContent {
    /// Returns `initial_index` clamped to valid bounds (`0..variants.len()`).
    pub fn clamped_initial_index(&self) -> usize {
        if self.variants.is_empty() {
            0
        } else {
            self.initial_index.min(self.variants.len() - 1)
        }
    }

    /// Returns the variant at `index`, clamped to valid bounds if `variants` is non-empty.
    pub fn variant_at(&self, index: usize) -> Option<&SuggestionContent> {
        if self.variants.is_empty() {
            return None;
        }
        self.variants.get(index.min(self.variants.len() - 1))
    }

    /// Encodes this variant group payload for the NSH host channel.
    pub fn to_json(&self) -> JsonValue {
        let variants: Vec<JsonValue> = self
            .variants
            .iter()
            .map(SuggestionContent::to_json)
            .collect();
        json!({
            "kind": "suggestion_variants",
            "badge": self.badge.tag(),
            "initial_index": self.clamped_initial_index(),
            "variants": variants,
        })
    }

    /// Decodes a variant group payload received over the NSH host channel.
    pub fn from_json(value: &JsonValue) -> Option<Self> {
        let badge = value
            .get("badge")
            .and_then(JsonValue::as_str)
            .map_or(Some(SuggestionBadge::Suggestion), SuggestionBadge::from_tag)?;
        let variants: Vec<SuggestionContent> = value
            .get("variants")?
            .as_array()?
            .iter()
            .map(SuggestionContent::from_json)
            .collect::<Option<Vec<_>>>()?;
        if variants.is_empty() {
            return None;
        }
        let raw_initial = value
            .get("initial_index")
            .and_then(JsonValue::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0);
        let initial_index = raw_initial.min(variants.len() - 1);
        Some(Self {
            badge,
            initial_index,
            variants,
        })
    }
}

fn parse_utf16_span(value: &JsonValue) -> Option<(usize, usize, usize, usize)> {
    let paragraph_index = value
        .get("paragraph_index")
        .and_then(JsonValue::as_u64)
        .and_then(|n| usize::try_from(n).ok())?;
    let span_index = value
        .get("span_index")
        .and_then(JsonValue::as_u64)
        .and_then(|n| usize::try_from(n).ok())?;
    let start_utf16 = value
        .get("start_utf16")
        .and_then(JsonValue::as_u64)
        .and_then(|n| usize::try_from(n).ok())?;
    let end_utf16 = value
        .get("end_utf16")
        .and_then(JsonValue::as_u64)
        .and_then(|n| usize::try_from(n).ok())?;
    if end_utf16 < start_utf16 {
        return None;
    }
    Some((paragraph_index, span_index, start_utf16, end_utf16))
}

fn optional_non_empty_str(value: &JsonValue, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(JsonValue::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

/// Mode-tagged payload rendered by [`FixPanelView`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixPanelPayload {
    /// Per-issue suggestion card with inline diff and click-to-apply (ADR 0009).
    Suggestion(SuggestionContent),
    /// Dictionary quick-pick card with up to 5 clickable replacement pills.
    DictionaryChoices(DictionaryChoicesContent),
    /// Multi-word or AI rewrite card with one or more selectable variants.
    SuggestionVariants(SuggestionVariantsContent),
    /// Fallback/review panel with Copy and close actions (ADR 0006).
    Fallback(FixPanelContent),
}

impl Default for FixPanelPayload {
    fn default() -> Self {
        Self::Fallback(FixPanelContent::default())
    }
}

impl FixPanelPayload {
    /// Returns `true` when displaying an inline-diff suggestion card.
    pub const fn is_suggestion(&self) -> bool {
        matches!(self, Self::Suggestion(_) | Self::SuggestionVariants(_))
    }

    /// Returns `true` when displaying dictionary quick-pick replacement pills.
    pub const fn is_dictionary_choices(&self) -> bool {
        matches!(self, Self::DictionaryChoices(_))
    }

    /// Returns `true` when displaying a non-clickable fallback/review card.
    pub const fn is_fallback(&self) -> bool {
        matches!(self, Self::Fallback(_))
    }

    /// Number of selectable diff variants (0 for dictionary and fallback modes).
    pub fn variant_count(&self) -> usize {
        match self {
            Self::Suggestion(_) => 1,
            Self::SuggestionVariants(group) => group.variants.len(),
            Self::DictionaryChoices(_) | Self::Fallback(_) => 0,
        }
    }

    /// Returns `true` when `<` / `>` variant controls should be shown.
    pub fn has_multiple_variants(&self) -> bool {
        self.variant_count() > 1
    }

    /// Returns the clamped initial variant index reset on `fix_panel.show`.
    pub fn initial_variant_index(&self) -> usize {
        match self {
            Self::SuggestionVariants(group) => group.clamped_initial_index(),
            Self::Suggestion(_) | Self::DictionaryChoices(_) | Self::Fallback(_) => 0,
        }
    }

    /// Returns the currently selected suggestion for apply/ignore/dismiss posts.
    pub fn active_suggestion(&self, variant_index: usize) -> Option<SuggestionContent> {
        match self {
            Self::Suggestion(suggestion) => Some(suggestion.clone()),
            Self::SuggestionVariants(group) => group.variant_at(variant_index).cloned(),
            Self::DictionaryChoices(dict) => Some(dict.primary_suggestion()),
            Self::Fallback(_) => None,
        }
    }

    /// Short heading displayed at the top of the panel.
    pub const fn title(&self) -> &'static str {
        match self {
            Self::Suggestion(_) => SuggestionBadge::Suggestion.title(),
            Self::DictionaryChoices(_) => "Spelling suggestions",
            Self::SuggestionVariants(group) => group.badge.title(),
            Self::Fallback(content) => content.reason.title(),
        }
    }

    /// Short status badge displayed next to the heading.
    pub const fn badge(&self) -> &'static str {
        match self {
            Self::Suggestion(_) | Self::DictionaryChoices(_) => SuggestionBadge::Suggestion.label(),
            Self::SuggestionVariants(group) => group.badge.label(),
            Self::Fallback(content) => content.reason.badge(),
        }
    }

    const fn dot_color(&self) -> AdaptiveColor {
        match self {
            Self::Suggestion(_) | Self::DictionaryChoices(_) => {
                SuggestionBadge::Suggestion.dot_color()
            }
            Self::SuggestionVariants(group) => group.badge.dot_color(),
            Self::Fallback(content) => content.reason.dot_color(),
        }
    }

    /// Primary explanation shown beneath the heading for the active variant.
    pub fn message_for(&self, variant_index: usize) -> String {
        match self {
            Self::Suggestion(suggestion) => suggestion.explanation.clone(),
            Self::DictionaryChoices(dict) => dict.explanation.clone(),
            Self::SuggestionVariants(group) => group
                .variant_at(variant_index)
                .map(|v| v.explanation.clone())
                .unwrap_or_default(),
            Self::Fallback(content) => content.reason.message(),
        }
    }

    /// Optional secondary detail line for the active variant.
    pub fn detail_for(&self, variant_index: usize) -> Option<&str> {
        match self {
            Self::Suggestion(suggestion) => suggestion.detail.as_deref(),
            Self::DictionaryChoices(dict) => dict.detail.as_deref(),
            Self::SuggestionVariants(group) => group
                .variant_at(variant_index)
                .and_then(|v| v.detail.as_deref()),
            Self::Fallback(content) => content.detail.as_deref(),
        }
    }

    /// Primary explanation shown beneath the heading for the initial variant.
    pub fn message(&self) -> String {
        self.message_for(self.initial_variant_index())
    }

    /// Optional secondary detail line for the initial variant.
    pub fn detail(&self) -> Option<&str> {
        self.detail_for(self.initial_variant_index())
    }

    /// Encodes this payload for the NSH host channel.
    pub fn to_json(&self) -> JsonValue {
        match self {
            Self::Suggestion(suggestion) => suggestion.to_json(),
            Self::DictionaryChoices(dict) => dict.to_json(),
            Self::SuggestionVariants(group) => group.to_json(),
            Self::Fallback(content) => content.to_json(),
        }
    }

    /// Decodes any supported fix-panel payload or legacy [`FixPanelContent`] payload.
    pub fn from_json(value: &JsonValue) -> Option<Self> {
        match value.get("kind").and_then(JsonValue::as_str) {
            Some("suggestion") => SuggestionContent::from_json(value).map(Self::Suggestion),
            Some("dictionary_choices") => {
                DictionaryChoicesContent::from_json(value).map(Self::DictionaryChoices)
            }
            Some("suggestion_variants") => {
                SuggestionVariantsContent::from_json(value).map(Self::SuggestionVariants)
            }
            _ => FixPanelContent::from_json(value).map(Self::Fallback),
        }
    }
}

/// One inline word-level diff run.
#[derive(Debug, Clone, PartialEq, Eq)]
enum DiffSegment {
    Unchanged(String),
    Removed(String),
    Added(String),
}

impl DiffSegment {
    fn text(&self) -> &str {
        match self {
            Self::Unchanged(s) | Self::Removed(s) | Self::Added(s) => s,
        }
    }

    fn push_word(&mut self, word: &str) {
        let target = match self {
            Self::Unchanged(s) | Self::Removed(s) | Self::Added(s) => s,
        };
        if !target.is_empty() {
            target.push(' ');
        }
        target.push_str(word);
    }

    fn same_kind(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::Unchanged(_), Self::Unchanged(_))
                | (Self::Removed(_), Self::Removed(_))
                | (Self::Added(_), Self::Added(_))
        )
    }
}

fn push_diff_word(segments: &mut Vec<DiffSegment>, segment: DiffSegment) {
    if let Some(last) = segments.last_mut()
        && last.same_kind(&segment)
    {
        last.push_word(segment.text());
        return;
    }
    segments.push(segment);
}

/// Computes merged word-level diff runs between `original` and `replacement`.
///
/// Pure insertions emit only [`DiffSegment::Added`] and pure deletions emit only
/// [`DiffSegment::Removed`] with no placeholder text. Falls back to a single
/// removed + added pair when `orig_words * repl_words` exceeds [`MAX_LCS_CELLS`].
fn compute_word_diff(original: &str, replacement: &str) -> Vec<DiffSegment> {
    let orig_words: Vec<&str> = original.split_whitespace().collect();
    let repl_words: Vec<&str> = replacement.split_whitespace().collect();

    if orig_words.is_empty() && repl_words.is_empty() {
        return Vec::new();
    }
    if orig_words.is_empty() {
        return vec![DiffSegment::Added(repl_words.join(" "))];
    }
    if repl_words.is_empty() {
        return vec![DiffSegment::Removed(orig_words.join(" "))];
    }
    if orig_words == repl_words {
        return vec![DiffSegment::Unchanged(repl_words.join(" "))];
    }

    let rows = orig_words.len();
    let cols = repl_words.len();
    if rows.saturating_mul(cols) > MAX_LCS_CELLS {
        return vec![
            DiffSegment::Removed(orig_words.join(" ")),
            DiffSegment::Added(repl_words.join(" ")),
        ];
    }

    let stride = cols + 1;
    let mut dp = vec![0usize; (rows + 1) * stride];
    for r in (0..rows).rev() {
        for c in (0..cols).rev() {
            dp[r * stride + c] = if orig_words[r] == repl_words[c] {
                dp[(r + 1) * stride + c + 1] + 1
            } else {
                dp[(r + 1) * stride + c].max(dp[r * stride + c + 1])
            };
        }
    }

    let mut segments = Vec::new();
    let (mut r, mut c) = (0usize, 0usize);
    while r < rows && c < cols {
        if orig_words[r] == repl_words[c] {
            push_diff_word(
                &mut segments,
                DiffSegment::Unchanged(orig_words[r].to_owned()),
            );
            r += 1;
            c += 1;
        } else if dp[(r + 1) * stride + c] >= dp[r * stride + c + 1] {
            push_diff_word(
                &mut segments,
                DiffSegment::Removed(orig_words[r].to_owned()),
            );
            r += 1;
        } else {
            push_diff_word(&mut segments, DiffSegment::Added(repl_words[c].to_owned()));
            c += 1;
        }
    }
    while r < rows {
        push_diff_word(
            &mut segments,
            DiffSegment::Removed(orig_words[r].to_owned()),
        );
        r += 1;
    }
    while c < cols {
        push_diff_word(&mut segments, DiffSegment::Added(repl_words[c].to_owned()));
        c += 1;
    }
    segments
}

fn fallback_suggested_text(payload: &FixPanelPayload) -> String {
    match payload {
        FixPanelPayload::Fallback(content) => content.suggested_text.clone(),
        FixPanelPayload::Suggestion(_)
        | FixPanelPayload::DictionaryChoices(_)
        | FixPanelPayload::SuggestionVariants(_) => String::new(),
    }
}

/// Rust-only NSH component rendered inside the non-activating floating fix panel.
#[component]
pub fn FixPanelView() -> impl IntoElement {
    let state = signal(FixPanelPayload::default());
    let active_variant = signal(0usize);
    on_host_event(FIX_PANEL_EVENT_SHOW, move |payload| {
        if let Some(next) = FixPanelPayload::from_json(payload) {
            let initial = next.initial_variant_index();
            state.set(next);
            active_variant.set(initial);
        }
    });

    let font_size = signal(DEFAULT_UI_FONT_SIZE);
    render_fix_panel_inner(state, active_variant, font_size, host_post)
}

/// Renders the controlled [`FixPanelView`] backed by `state` and `on_post`
/// using [`DEFAULT_UI_FONT_SIZE`].
///
/// Invokes `on_post` with the same event names (`fix_panel.apply`, `fix_panel.copy`,
/// `fix_panel.dismiss`, `fix_panel.ignore`) and JSON payloads that [`FixPanelView`]
/// posts to its host.
pub fn render_fix_panel(
    state: Signal<FixPanelPayload>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let font_size = signal(DEFAULT_UI_FONT_SIZE);
    render_fix_panel_with_font_size(state, font_size, on_post)
}

/// Renders the controlled [`FixPanelView`] backed by `state`, `font_size`, and `on_post`.
///
/// Invokes `on_post` with the same event names (`fix_panel.apply`, `fix_panel.copy`,
/// `fix_panel.dismiss`, `fix_panel.ignore`) and JSON payloads that [`FixPanelView`]
/// posts to its host.
pub fn render_fix_panel_with_font_size(
    state: Signal<FixPanelPayload>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let active_variant = signal(state.get().initial_variant_index());
    effect(move || {
        // Subscribe only to `state` so stepping variants with `<` / `>` is not overwritten.
        let initial = state.get().initial_variant_index();
        active_variant.set(initial);
    });
    render_fix_panel_inner(state, active_variant, font_size, on_post)
}

fn render_fix_panel_inner(
    state: Signal<FixPanelPayload>,
    active_variant: Signal<usize>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    view()
        .test_id("fix-panel-root")
        .role(AccessibilityRole::Dialog)
        .label("Slacker fix suggestion")
        .flex_1()
        .w_full()
        .h_full()
        .rounded(px(12.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .p(px(14.0))
        .gap(px(10.0))
        .overflow_hidden()
        .child(render_header(state, active_variant, font_size, on_post))
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .gap(px(2.0))
                .child(
                    text(move || state.get().message_for(active_variant.get()))
                        .text_size(move || px(type_scale(font_size).secondary()))
                        .text_color(move || theme().muted_foreground),
                )
                .child(when(
                    move || state.get().detail_for(active_variant.get()).is_some(),
                    move || {
                        text(move || {
                            state
                                .get()
                                .detail_for(active_variant.get())
                                .unwrap_or_default()
                                .to_owned()
                        })
                        .text_size(move || px(type_scale(font_size).meta()))
                        .text_color(move || theme().muted_foreground)
                    },
                )),
        )
        .child(
            view()
                .test_id("fix-panel-body")
                .flex_1()
                .min_h(px(28.0))
                .overflow_hidden()
                .child(dynamic(move || {
                    let payload = state.get();
                    match payload {
                        FixPanelPayload::DictionaryChoices(dict) => {
                            render_dictionary_choices(&dict, font_size, on_post).into_element()
                        }
                        FixPanelPayload::Suggestion(_) | FixPanelPayload::SuggestionVariants(_) => {
                            let idx = active_variant.get();
                            render_clickable_diff(state, idx, font_size, on_post).into_element()
                        }
                        FixPanelPayload::Fallback(_) => {
                            render_fallback_preview(state, font_size).into_element()
                        }
                    }
                })),
        )
        .child(render_footer(state, active_variant, font_size, on_post))
}

fn render_header(
    state: Signal<FixPanelPayload>,
    active_variant: Signal<usize>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    view()
        .test_id("fix-panel-header")
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .size(px(7.0))
                        .flex_shrink_0()
                        .rounded(px(999.0))
                        .bg(move || state.get().dot_color()),
                )
                .child(
                    text(move || state.get().title())
                        .text_size(move || px(type_scale(font_size).meta()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().muted_foreground)
                        .truncate(),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .rounded(px(6.0))
                        .bg(move || theme().secondary)
                        .px(px(7.0))
                        .py(px(2.0))
                        .child(
                            text(move || state.get().badge())
                                .text_size(move || px(type_scale(font_size).meta()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().secondary_foreground),
                        ),
                ),
        )
        .child(icon_button(
            font_size,
            "×",
            "Close",
            "Closes the panel without ignoring the suggestion",
            "fix-panel-dismiss",
            ButtonState::Enabled,
            move || {
                let payload = state
                    .get()
                    .active_suggestion(active_variant.get())
                    .map_or(JsonValue::Null, |s| s.to_json());
                on_post(FIX_PANEL_POST_DISMISS, payload);
            },
        ))
}

fn render_dictionary_choices(
    dict: &DictionaryChoicesContent,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let mut row = view().flex_row().flex_wrap().items_start().gap(px(6.0));
    for (idx, choice) in dict.visible_choices().iter().enumerate() {
        let Some(suggestion) = dict.suggestion_for_choice(idx) else {
            continue;
        };
        let label = format!("Apply \"{choice}\"");
        let choice_text = choice.clone();
        let test_id = format!("fix-panel-choice-{idx}");
        row = row.child(
            button()
                .test_id(&test_id)
                .accessibility_label(label)
                .accessibility_hint("Applies this replacement in place and closes the panel")
                .h(move || px(type_scale(font_size).control_height()))
                .px(px(12.0))
                .flex_row()
                .items_center()
                .justify_center()
                .rounded(px(999.0))
                .border(px(1.0))
                .border_color(PILL_BORDER)
                .bg(PILL_BG)
                .hover(|s| s.bg(PILL_HOVER_BG).border_color(PILL_HOVER_BORDER))
                .active(|s| s.bg(INTERACTIVE_ACTIVE_BG))
                .on_press(move || {
                    on_post(FIX_PANEL_POST_APPLY, suggestion.to_json());
                })
                .child(
                    text(choice_text)
                        .text_size(move || px(type_scale(font_size).body()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(PILL_FG)
                        .whitespace_nowrap(),
                ),
        );
    }
    row
}

fn render_clickable_diff(
    state: Signal<FixPanelPayload>,
    variant_index: usize,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let Some(suggestion) = state.get().active_suggestion(variant_index) else {
        return view().into_element();
    };
    let segments = compute_word_diff(&suggestion.original, &suggestion.replacement);
    let mut paragraph = text("")
        .w_full()
        .number_of_lines(MAX_PREVIEW_LINES)
        .text_overflow(EllipsizeMode::Tail)
        .text_size(move || px(type_scale(font_size).body()))
        .text_color(move || theme().popover_foreground);

    let mut tagged_removed = false;
    let mut tagged_added = false;
    for (idx, segment) in segments.into_iter().enumerate() {
        if idx > 0 {
            paragraph = paragraph.child(
                text(" ")
                    .text_size(move || px(type_scale(font_size).body()))
                    .text_color(move || theme().popover_foreground),
            );
        }
        match segment {
            DiffSegment::Unchanged(chunk) => {
                paragraph = paragraph.child(
                    text(chunk)
                        .text_size(move || px(type_scale(font_size).body()))
                        .text_color(move || theme().popover_foreground),
                );
            }
            DiffSegment::Removed(chunk) => {
                let mut span = text(chunk)
                    .text_size(move || px(type_scale(font_size).body()))
                    .line_through()
                    .text_color(DIFF_REMOVED_FG)
                    .bg(DIFF_REMOVED_BG)
                    .rounded(px(4.0))
                    .px(px(3.0));
                if !tagged_removed {
                    tagged_removed = true;
                    span = span.test_id("fix-panel-original");
                }
                paragraph = paragraph.child(span);
            }
            DiffSegment::Added(chunk) => {
                let mut span = text(chunk)
                    .text_size(move || px(type_scale(font_size).body()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(DIFF_ADDED_FG)
                    .bg(DIFF_ADDED_BG)
                    .rounded(px(4.0))
                    .px(px(3.0));
                if !tagged_added {
                    tagged_added = true;
                    span = span.test_id("fix-panel-replacement");
                }
                paragraph = paragraph.child(span);
            }
        }
    }

    button()
        .test_id("fix-panel-apply")
        .accessibility_label("Apply suggested fix")
        .accessibility_hint("Applies the suggested fix in place and closes the panel")
        .w_full()
        .flex_row()
        .items_start()
        .justify_start()
        .rounded(px(6.0))
        .px(px(6.0))
        .py(px(4.0))
        .hover(|s| s.bg(INTERACTIVE_HOVER_BG))
        .active(|s| s.bg(INTERACTIVE_ACTIVE_BG))
        .on_press(move || {
            on_post(FIX_PANEL_POST_APPLY, suggestion.to_json());
        })
        .child(paragraph)
        .into_element()
}

fn render_fallback_preview(
    state: Signal<FixPanelPayload>,
    font_size: Signal<f32>,
) -> impl IntoElement {
    view().w_full().py(px(2.0)).child(
        text(move || fallback_suggested_text(&state.get()))
            .w_full()
            .number_of_lines(MAX_PREVIEW_LINES)
            .text_overflow(EllipsizeMode::Tail)
            .text_size(move || px(type_scale(font_size).body()))
            .text_color(move || theme().popover_foreground),
    )
}

fn render_footer(
    state: Signal<FixPanelPayload>,
    active_variant: Signal<usize>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(render_footer_primary_action(
            state,
            active_variant,
            font_size,
            on_post,
        ))
        .child(render_footer_trailing(state, active_variant, font_size))
}

fn render_footer_primary_action(
    state: Signal<FixPanelPayload>,
    active_variant: Signal<usize>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    dynamic(move || {
        if state.get().is_fallback() {
            button()
                .test_id("fix-panel-copy")
                .accessibility_label("Copy suggested fix")
                .accessibility_hint(
                    "Copies the suggested text to the clipboard and closes the panel",
                )
                .flex_row()
                .items_center()
                .justify_center()
                .h(move || px(type_scale(font_size).control_height()))
                .px(px(14.0))
                .rounded(move || nsh_core::prelude::Length::from(theme().radius))
                .border(px(1.0))
                .border_color(move || theme().primary)
                .bg(move || theme().primary)
                .hover(|s| s.opacity(0.9))
                .active(|s| s.opacity(0.8))
                .on_press(move || {
                    if let FixPanelPayload::Fallback(content) = state.get() {
                        on_post(
                            FIX_PANEL_POST_COPY,
                            json!({ "text": content.suggested_text }),
                        );
                    }
                })
                .child(
                    text("Copy")
                        .text_size(move || px(type_scale(font_size).secondary()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().primary_foreground),
                )
                .into_element()
        } else {
            button()
                .test_id("fix-panel-ignore")
                .accessibility_label("Ignore suggestion")
                .accessibility_hint("Hides this suggestion now and shows it less often over time")
                .flex_row()
                .items_center()
                .justify_center()
                .h(move || px(type_scale(font_size).control_height()))
                .px(px(10.0))
                .rounded(px(6.0))
                .hover(|s| s.bg(INTERACTIVE_HOVER_BG))
                .active(|s| s.bg(INTERACTIVE_ACTIVE_BG))
                .on_press(move || {
                    if let Some(suggestion) = state.get().active_suggestion(active_variant.get()) {
                        on_post(FIX_PANEL_POST_IGNORE, suggestion.to_json());
                    }
                })
                .child(
                    text("Ignore")
                        .text_size(move || px(type_scale(font_size).secondary()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().muted_foreground),
                )
                .into_element()
        }
    })
}

fn render_footer_trailing(
    state: Signal<FixPanelPayload>,
    active_variant: Signal<usize>,
    font_size: Signal<f32>,
) -> impl IntoElement {
    dynamic(move || {
        let payload = state.get();
        if payload.has_multiple_variants() {
            let count = payload.variant_count();
            let current = active_variant.get().min(count.saturating_sub(1));
            let prev_state = if current == 0 {
                ButtonState::Disabled
            } else {
                ButtonState::Enabled
            };
            let next_state = if current + 1 >= count {
                ButtonState::Disabled
            } else {
                ButtonState::Enabled
            };
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(icon_button(
                    font_size,
                    "<",
                    "Previous suggestion variant",
                    "Shows the previous rewrite suggestion",
                    "fix-panel-prev-variant",
                    prev_state,
                    move || {
                        let idx = active_variant.get();
                        if idx > 0 {
                            active_variant.set(idx - 1);
                        }
                    },
                ))
                .child(icon_button(
                    font_size,
                    ">",
                    "Next suggestion variant",
                    "Shows the next rewrite suggestion",
                    "fix-panel-next-variant",
                    next_state,
                    move || {
                        let max_idx = state.get().variant_count().saturating_sub(1);
                        let idx = active_variant.get();
                        if idx < max_idx {
                            active_variant.set(idx + 1);
                        }
                    },
                ))
                .into_element()
        } else {
            text("Esc to close")
                .text_size(move || px(type_scale(font_size).meta()))
                .text_color(move || theme().muted_foreground)
                .into_element()
        }
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonState {
    Enabled,
    Disabled,
}

fn icon_button(
    font_size: Signal<f32>,
    glyph: &'static str,
    accessibility_label: &'static str,
    accessibility_hint: &'static str,
    test_id: &'static str,
    state: ButtonState,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .test_id(test_id)
        .accessibility_label(accessibility_label)
        .accessibility_hint(accessibility_hint)
        .disabled(state == ButtonState::Disabled)
        .flex_row()
        .items_center()
        .justify_center()
        .w(move || px(type_scale(font_size).control_height()))
        .h(move || px(type_scale(font_size).control_height()))
        .rounded(px(6.0))
        .hover(|s| s.bg(INTERACTIVE_HOVER_BG))
        .active(|s| s.bg(INTERACTIVE_ACTIVE_BG))
        .disabled_style(|s| s.opacity(0.4))
        .on_press(on_press)
        .child(
            text(glyph)
                .text_size(move || px(type_scale(font_size).body()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().muted_foreground),
        )
}

#[cfg(test)]
mod tests {
    use nsh_core::color::Hsla;

    use super::{
        DIFF_ADDED_BG, DIFF_ADDED_FG, DIFF_REMOVED_BG, DIFF_REMOVED_FG, DictionaryChoicesContent,
        DiffSegment, FallbackReason, FixPanelContent, FixPanelPayload, MAX_DICTIONARY_CHOICES,
        MAX_PANEL_HEIGHT, MIN_PANEL_HEIGHT, PILL_BG, PILL_FG, PILL_HOVER_BG, SuggestionBadge,
        SuggestionContent, SuggestionVariantsContent, compute_word_diff, estimate_panel_height,
        estimate_payload_height,
    };

    fn channel_to_linear(channel: f64) -> f64 {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    }

    fn hsla_luminance(color: Hsla) -> f64 {
        let rgb = color.to_rgb();
        let r = channel_to_linear(f64::from(rgb.r));
        let g = channel_to_linear(f64::from(rgb.g));
        let b = channel_to_linear(f64::from(rgb.b));
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn contrast(fg: Hsla, bg: Hsla) -> f64 {
        let l1 = hsla_luminance(fg);
        let l2 = hsla_luminance(bg);
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn diff_and_pill_tokens_meet_wcag_aa_and_differ_across_themes() {
        let pairs = [
            ("diff removed", DIFF_REMOVED_FG, DIFF_REMOVED_BG),
            ("diff added", DIFF_ADDED_FG, DIFF_ADDED_BG),
            ("pill resting", PILL_FG, PILL_BG),
            ("pill hover", PILL_FG, PILL_HOVER_BG),
        ];
        for (name, fg, bg) in pairs {
            assert_ne!(
                fg.light, fg.dark,
                "{name}: foreground must differ between Light and Dark"
            );
            assert_ne!(
                bg.light, bg.dark,
                "{name}: background must differ between Light and Dark"
            );
            let light_ratio = contrast(fg.light, bg.light);
            let dark_ratio = contrast(fg.dark, bg.dark);
            assert!(
                light_ratio >= 4.5,
                "{name} Light contrast {light_ratio:.2}:1 below 4.5:1"
            );
            assert!(
                dark_ratio >= 4.5,
                "{name} Dark contrast {dark_ratio:.2}:1 below 4.5:1"
            );
        }
    }

    #[test]
    fn computes_word_level_diff_for_replace_insert_delete_and_multi_edit() {
        assert_eq!(
            compute_word_diff("teh", "the"),
            vec![
                DiffSegment::Removed(String::from("teh")),
                DiffSegment::Added(String::from("the")),
            ],
            "single word replace"
        );
        assert_eq!(
            compute_word_diff("", "very"),
            vec![DiffSegment::Added(String::from("very"))],
            "pure insertion omits removed span"
        );
        assert_eq!(
            compute_word_diff("extra", ""),
            vec![DiffSegment::Removed(String::from("extra"))],
            "pure deletion omits added span"
        );
        assert_eq!(
            compute_word_diff(
                "I recieve the report on Monday morning.",
                "I received the report on Tuesday morning."
            ),
            vec![
                DiffSegment::Unchanged(String::from("I")),
                DiffSegment::Removed(String::from("recieve")),
                DiffSegment::Added(String::from("received")),
                DiffSegment::Unchanged(String::from("the report on")),
                DiffSegment::Removed(String::from("Monday")),
                DiffSegment::Added(String::from("Tuesday")),
                DiffSegment::Unchanged(String::from("morning.")),
            ],
            "multi-edit sentence diff merges unchanged runs"
        );
    }

    #[test]
    fn estimates_height_within_bounds_and_caps_preview_lines() {
        let short = estimate_panel_height("Hello world", None);
        assert!(
            (short - MIN_PANEL_HEIGHT).abs() < f64::EPSILON,
            "expected short text clamped to MIN_PANEL_HEIGHT, got {short}"
        );

        let long_text = "word ".repeat(300);
        let long = estimate_panel_height(&long_text, Some("Guard detail"));
        assert!(
            (MIN_PANEL_HEIGHT..=MAX_PANEL_HEIGHT).contains(&long),
            "expected long text within [{MIN_PANEL_HEIGHT}, {MAX_PANEL_HEIGHT}], got {long}"
        );
        let four_lines = "line one of text\nline two of text\nline three text\nline four text";
        let four = estimate_panel_height(four_lines, Some("Guard detail"));
        assert!(
            (long - four).abs() < f64::EPSILON,
            "expected long fallback capped to 4 preview lines ({four}), got {long}"
        );

        let dict = FixPanelPayload::DictionaryChoices(DictionaryChoicesContent {
            paragraph_index: 0,
            span_index: 0,
            start_utf16: 0,
            end_utf16: 3,
            original: String::from("teh"),
            choices: (0..8).map(|i| format!("choice{i}")).collect(),
            explanation: DictionaryChoicesContent::default_explanation("teh"),
            detail: None,
        });
        let dict_h = estimate_payload_height(&dict);
        assert!(
            (MIN_PANEL_HEIGHT..=MAX_PANEL_HEIGHT).contains(&dict_h),
            "expected dictionary height within bounds, got {dict_h}"
        );

        let long_suggestion = FixPanelPayload::Suggestion(SuggestionContent {
            paragraph_index: 0,
            span_index: 0,
            start_utf16: 0,
            end_utf16: 1200,
            original: "original word ".repeat(120),
            replacement: "suggested word ".repeat(120),
            explanation: String::from("Long rewrite suggestion."),
            detail: Some(String::from("Multi-paragraph edit.")),
        });
        let long_suggestion_h = estimate_payload_height(&long_suggestion);
        assert!(
            (MIN_PANEL_HEIGHT..=MAX_PANEL_HEIGHT).contains(&long_suggestion_h),
            "expected long suggestion within [{MIN_PANEL_HEIGHT}, {MAX_PANEL_HEIGHT}], got {long_suggestion_h}"
        );
    }

    #[test]
    fn round_trips_suggestion_and_variant_payloads() {
        let suggestion = FixPanelPayload::Suggestion(SuggestionContent {
            paragraph_index: 1,
            span_index: 3,
            start_utf16: 12,
            end_utf16: 15,
            original: String::from("teh"),
            replacement: String::from("the"),
            explanation: String::from("Spelling fix."),
            detail: Some(String::from("Word in paragraph 2.")),
        });
        assert_eq!(
            FixPanelPayload::from_json(&suggestion.to_json()),
            Some(suggestion.clone()),
            "expected suggestion payload JSON round-trip"
        );

        let variants = FixPanelPayload::SuggestionVariants(SuggestionVariantsContent {
            badge: SuggestionBadge::AiRewrite,
            initial_index: 1,
            variants: vec![
                SuggestionContent {
                    paragraph_index: 0,
                    span_index: 0,
                    start_utf16: 0,
                    end_utf16: 10,
                    original: String::from("very quick"),
                    replacement: String::from("rapid"),
                    explanation: String::from("Tighter phrasing."),
                    detail: None,
                },
                SuggestionContent {
                    paragraph_index: 0,
                    span_index: 0,
                    start_utf16: 0,
                    end_utf16: 10,
                    original: String::from("very quick"),
                    replacement: String::from("swift"),
                    explanation: String::from("Crisper adjective."),
                    detail: Some(String::from("Variant 2.")),
                },
            ],
        });
        assert_eq!(
            FixPanelPayload::from_json(&variants.to_json()),
            Some(variants),
            "expected suggestion variants payload JSON round-trip"
        );

        let legacy = FixPanelContent {
            reason: FallbackReason::StaleText,
            suggested_text: String::from("Legacy payload text."),
            detail: None,
        };
        assert_eq!(
            FixPanelPayload::from_json(&legacy.to_json()),
            Some(FixPanelPayload::Fallback(legacy)),
            "expected legacy FixPanelContent JSON to decode as Fallback"
        );

        let clamped_variants = serde_json::json!({
            "kind": "suggestion_variants",
            "badge": "ai_rewrite",
            "initial_index": 99,
            "variants": [suggestion.to_json()],
        });
        let decoded = FixPanelPayload::from_json(&clamped_variants)
            .expect("clamped initial_index should decode");
        assert_eq!(
            decoded.initial_variant_index(),
            0,
            "expected out-of-range initial_index to clamp to 0"
        );
    }

    #[test]
    fn round_trips_dictionary_choices_and_rejects_invalid_payloads() {
        let dict = DictionaryChoicesContent {
            paragraph_index: 0,
            span_index: 1,
            start_utf16: 4,
            end_utf16: 7,
            original: String::from("teh"),
            choices: (0..8).map(|i| format!("opt{i}")).collect(),
            explanation: DictionaryChoicesContent::default_explanation("teh"),
            detail: Some(String::from("Unknown word.")),
        };
        assert_eq!(
            dict.visible_choices().len(),
            MAX_DICTIONARY_CHOICES,
            "visible choices capped at 5"
        );
        assert!(
            dict.suggestion_for_choice(5).is_none(),
            "choice index past cap must return None"
        );
        let dict_payload = FixPanelPayload::DictionaryChoices(dict);
        assert_eq!(
            FixPanelPayload::from_json(&dict_payload.to_json()),
            Some(dict_payload),
            "expected dictionary choices payload JSON round-trip"
        );

        assert_eq!(
            SuggestionContent::default_explanation("", "the"),
            "Insert \"the\".",
            "default insert explanation"
        );
        assert_eq!(
            SuggestionContent::default_explanation("very", ""),
            "Remove \"very\".",
            "default delete explanation"
        );

        let invalid_range = serde_json::json!({
            "kind": "suggestion",
            "paragraph_index": 0,
            "span_index": 0,
            "start_utf16": 10,
            "end_utf16": 5,
            "original": "bad",
            "replacement": "good",
        });
        assert_eq!(
            FixPanelPayload::from_json(&invalid_range),
            None,
            "expected inverted UTF-16 span to be rejected"
        );

        let empty_choices = serde_json::json!({
            "kind": "dictionary_choices",
            "paragraph_index": 0,
            "span_index": 0,
            "start_utf16": 0,
            "end_utf16": 3,
            "original": "teh",
            "choices": [],
        });
        assert_eq!(
            FixPanelPayload::from_json(&empty_choices),
            None,
            "expected empty dictionary choices to be rejected"
        );

        let empty_variants = serde_json::json!({
            "kind": "suggestion_variants",
            "badge": "ai_rewrite",
            "variants": [],
        });
        assert_eq!(
            FixPanelPayload::from_json(&empty_variants),
            None,
            "expected empty suggestion variants to be rejected"
        );
    }

    #[test]
    fn round_trips_all_fallback_reasons_through_json() {
        let cases = [
            FixPanelContent {
                reason: FallbackReason::RichDraftMentionGuard,
                suggested_text: String::from("Hi @alice, let's ship this."),
                detail: Some(String::from("Overlaps mention node at 3..9.")),
            },
            FixPanelContent {
                reason: FallbackReason::RichDraftEmbeddedObject,
                suggested_text: String::from("Looks great!"),
                detail: None,
            },
            FixPanelContent {
                reason: FallbackReason::RichDraftStructureGuard,
                suggested_text: String::from("Formatted draft text."),
                detail: None,
            },
            FixPanelContent {
                reason: FallbackReason::RichDraftMarkerOrFocusFailed,
                suggested_text: String::from("Recovered fix text."),
                detail: None,
            },
            FixPanelContent {
                reason: FallbackReason::LargeRewrite {
                    distance_percent: Some(42),
                },
                suggested_text: String::from("A substantially rewritten message."),
                detail: None,
            },
            FixPanelContent {
                reason: FallbackReason::StaleText,
                suggested_text: String::from("Original suggested fix."),
                detail: None,
            },
        ];

        for case in cases {
            let encoded = case.to_json();
            let decoded = FixPanelContent::from_json(&encoded);
            assert_eq!(
                decoded.as_ref(),
                Some(&case),
                "expected JSON round-trip for {case:?}"
            );
        }
    }
}
