//! Pure NSH view and payload types for the non-activating floating fix panel.

use std::cell::Cell;

use nsh_base::{button, theme};
use nsh_core::{
    EllipsizeMode, LiveRegion,
    access::Capabilities,
    element::{AdaptiveColor, LinkedSignal, Signal, linked_signal},
    prelude::{
        AccessibilityRole, Accessible, ComponentBuilder, FontWeight, Interactive, IntoElement,
        MouseEvent, ParentElement, Styled, WheelDelta, WheelEvent, component, dynamic, host_post,
        on_host_event, px, signal, text, view, when,
    },
};
use serde_json::{Value as JsonValue, json};

use crate::{
    icon_button::{IconButton, IconButtonState},
    typography::{DEFAULT_UI_FONT_SIZE, UiTypeScale, type_scale},
};

/// Minimum content-fitted panel width in `AppKit` points.
pub const MIN_PANEL_WIDTH: f64 = 260.0;
/// Maximum panel width in `AppKit` points.
pub const PANEL_WIDTH: f64 = 420.0;
/// Minimum panel height in `AppKit` points.
pub const MIN_PANEL_HEIGHT: f64 = 84.0;
/// Maximum panel height in `AppKit` points.
pub const MAX_PANEL_HEIGHT: f64 = 260.0;
/// Maximum number of dictionary quick-pick replacement rows rendered at once.
pub const MAX_DICTIONARY_CHOICES: usize = 5;
/// Maximum number of wrapped lines rendered in diff and fallback previews.
pub const MAX_PREVIEW_LINES: u32 = 4;

/// Conservative average glyph width for `14pt` body text.
const AVG_BODY_CHAR_PT: f64 = 7.6;
/// Conservative average glyph width for `10pt` metadata text.
const AVG_META_CHAR_PT: f64 = 6.2;
/// Horizontal padding and border chrome outside band content (`px(10) * 2 + 1pt border * 2`).
const CARD_CHROME_X_PT: f64 = 22.0;
/// Width reserved for a single icon button (`⊘` or `[×]`) plus horizontal gap.
const ICON_BUTTON_WITH_GAP_PT: f64 = 34.0;
/// Width reserved for the fallback `Copy` button plus horizontal gap.
const COPY_WITH_GAP_PT: f64 = 68.0;
/// Width reserved for the `< / >` variant stepper buttons plus gaps.
const STEPPERS_WITH_GAP_PT: f64 = 64.0;
/// Trackpad/precise-scroll delta threshold (in points) for stepping one dictionary choice row.
const WHEEL_POINTS_THRESHOLD: f32 = 18.0;
/// Width reserved for the semantic accent dot and gap inside the metadata band.
const DOT_WITH_GAP_PT: f64 = 16.0;
/// Minimum vertical height of a single dictionary choice row.
const CHOICE_ROW_HEIGHT_PT: f64 = 28.0;
/// Vertical gap between stacked dictionary choice rows.
const CHOICE_ROW_GAP_PT: f64 = 4.0;
/// Extra horizontal padding added by tinted removed/added diff spans.
const DIFF_SPAN_EXTRA_X_PT: f64 = 16.0;
/// Vertical chrome (outer borders, divider, action pad, meta pad, meta min height, rounding slack).
const BASE_CHROME_HEIGHT: f64 = 58.0;
/// Estimated line height of plain fallback body text in points.
const FALLBACK_LINE_HEIGHT: f64 = 20.0;
/// Estimated line height of inline diff body text (accounting for tinted span padding).
const DIFF_LINE_HEIGHT: f64 = 22.0;
/// Extra vertical padding inside the clickable diff button container.
const DIFF_BUTTON_PADDING_Y: f64 = 10.0;
/// Horizontal padding inside the clickable diff/choice button container.
const DIFF_BUTTON_PADDING_X: f64 = 16.0;
/// Safety cap on `orig_words.len() * repl_words.len()` for LCS word-level diffing.
const MAX_LCS_CELLS: usize = 25_000;

/// Host-to-NSH event updating the displayed suggestion or fallback/review payload.
pub const FIX_PANEL_EVENT_SHOW: &str = "fix_panel.show";
/// Host-to-NSH event stepping the active dictionary choice (`{ "delta": 1 | -1 }`).
pub const FIX_PANEL_EVENT_STEP_CHOICE: &str = "fix_panel.step_choice";
/// Host-to-NSH event stepping the active choice or rewrite variant (`{ "delta": 1 | -1 }`).
pub const FIX_PANEL_EVENT_STEP_VARIANT: &str = "fix_panel.step_variant";
/// Host-to-NSH event triggering apply/copy, ignore, or dismiss (`{ "action": "apply" | "ignore" | "dismiss" }`).
pub const FIX_PANEL_EVENT_TRIGGER_ACTION: &str = "fix_panel.trigger_action";
/// NSH-to-host post fired when the user applies a suggestion or dictionary choice.
pub const FIX_PANEL_POST_APPLY: &str = "fix_panel.apply";
/// NSH-to-host post fired when the user presses Copy in fallback mode.
pub const FIX_PANEL_POST_COPY: &str = "fix_panel.copy";
/// NSH-to-host post fired when the user closes the panel without ignoring.
pub const FIX_PANEL_POST_DISMISS: &str = "fix_panel.dismiss";
/// NSH-to-host post fired when the user soft-ignores a suggestion.
pub const FIX_PANEL_POST_IGNORE: &str = "fix_panel.ignore";

// Opaque Light/Dark semantic tokens for diff spans, hover/active row surfaces, and accent dots.
// Tint backgrounds are opaque sRGB blended over popover (#FFFFFF light / #171717 dark)
// so WCAG contrast checks on span_style() / view_style() are exact without alpha compositing.
const DIFF_REMOVED_FG: AdaptiveColor = AdaptiveColor::rgb(0x99_1B_1B, 0xFC_A5_A5);
const DIFF_REMOVED_BG: AdaptiveColor = AdaptiveColor::rgb(0xFE_E2_E2, 0x45_1A_1A);
const DIFF_ADDED_FG: AdaptiveColor = AdaptiveColor::rgb(0x16_65_34, 0x86_EF_AC);
const DIFF_ADDED_BG: AdaptiveColor = AdaptiveColor::rgb(0xDC_FC_E7, 0x14_33_22);

const INTERACTIVE_HOVER_BG: AdaptiveColor = AdaptiveColor::rgb(0xF3_F4_F6, 0x26_26_26);
const INTERACTIVE_ACTIVE_BG: AdaptiveColor = AdaptiveColor::rgb(0xE5_E7_EB, 0x33_33_33);

const DOT_SUGGESTION: AdaptiveColor = AdaptiveColor::rgb(0x25_63_EB, 0x60_A5_FA);
const DOT_AI_REWRITE: AdaptiveColor = AdaptiveColor::rgb(0x7C_3A_ED, 0xA7_8B_FA);
const DOT_BLOCKED: AdaptiveColor = AdaptiveColor::rgb(0xDC_26_26, 0xF8_71_71);
const DOT_REVIEW: AdaptiveColor = AdaptiveColor::rgb(0xD9_77_06, 0xFB_BF_24);
const DOT_OUTDATED: AdaptiveColor = AdaptiveColor::rgb(0x6B_72_80, 0x9C_A3_AF);

/// Orientation of the two-band fix panel relative to the anchored underlined word.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PanelPlacement {
    /// Popover sits above the underlined word (default): metadata band on top, action band on bottom.
    #[default]
    Above,
    /// Popover sits below the underlined word: action band on top, metadata band on bottom.
    Below,
}

impl PanelPlacement {
    /// Wire tag serialized under `"placement"` in `fix_panel.show` JSON payloads.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Below => "below",
            Self::Above => "above",
        }
    }

    /// Parses a wire tag, returning `None` for unrecognized values.
    pub fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "below" => Some(Self::Below),
            "above" => Some(Self::Above),
            _ => None,
        }
    }
}

/// Single-line suggestion / dictionary choice row height in points for `scale`.
///
/// Matches the hit-test width of `id:fix-panel-ignore` (`⊘`) so single-line rows
/// yield a square `single_line_row_height × single_line_row_height` ignore target,
/// while multiline suggestions keep that width and stretch vertically to fill the row.
fn single_line_row_height(scale: UiTypeScale) -> f32 {
    scale
        .control_height()
        .max((scale.body() * 1.4).ceil() + 8.0)
}

fn is_single_word_replacement(suggestion: &SuggestionContent) -> bool {
    !suggestion.original.is_empty()
        && !suggestion.replacement.is_empty()
        && !suggestion.original.chars().any(char::is_whitespace)
        && !suggestion.replacement.chars().any(char::is_whitespace)
}

fn char_count_f64(value: &str) -> f64 {
    f64::from(u32::try_from(value.chars().count()).unwrap_or(u32::MAX))
}

fn usize_to_f64(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

fn chars_per_line_for_width(available_width: f64) -> usize {
    let raw = (available_width / AVG_BODY_CHAR_PT).floor();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive width ratio fits safely in usize"
    )]
    {
        raw.clamp(12.0, 200.0) as usize
    }
}

fn wrapped_line_count(value: &str, chars_per_line: usize) -> usize {
    let cpl = chars_per_line.max(1);
    value
        .split('\n')
        .map(|line| {
            let chars = line.chars().count();
            chars.max(1).div_ceil(cpl)
        })
        .sum::<usize>()
        .max(1)
}

fn clamped_preview_lines(value: &str, chars_per_line: usize) -> usize {
    wrapped_line_count(value, chars_per_line).min(usize::try_from(MAX_PREVIEW_LINES).unwrap_or(4))
}

fn diff_preview_text(original: &str, replacement: &str, granularity: DiffGranularity) -> String {
    if original.is_empty() {
        return replacement.to_owned();
    }
    if replacement.is_empty() {
        return original.to_owned();
    }
    let segments = match granularity {
        DiffGranularity::Char => compute_char_diff(original, replacement),
        DiffGranularity::Word => compute_word_diff(original, replacement),
    };
    let separator = match granularity {
        DiffGranularity::Char => "",
        DiffGranularity::Word => " ",
    };
    let mut combined = String::with_capacity(original.len() + replacement.len() + 1);
    for (idx, segment) in segments.into_iter().enumerate() {
        if idx > 0 && !separator.is_empty() {
            combined.push_str(separator);
        }
        combined.push_str(segment.text());
    }
    combined
}

fn meta_row_min_width(payload: &FixPanelPayload) -> f64 {
    let label_width = char_count_f64(&payload.category_label()) * AVG_META_CHAR_PT;
    let right_controls = match payload {
        FixPanelPayload::SuggestionVariants(g) if g.variants.len() > 1 => {
            STEPPERS_WITH_GAP_PT + ICON_BUTTON_WITH_GAP_PT
        }
        FixPanelPayload::DictionaryChoices(_)
        | FixPanelPayload::Suggestion(_)
        | FixPanelPayload::SuggestionVariants(_)
        | FixPanelPayload::Loading(_)
        | FixPanelPayload::Fallback(_) => ICON_BUTTON_WITH_GAP_PT,
    };
    CARD_CHROME_X_PT + DOT_WITH_GAP_PT + label_width + right_controls
}

fn suggestion_preferred_width(suggestion: &SuggestionContent, granularity: DiffGranularity) -> f64 {
    let preview = diff_preview_text(&suggestion.original, &suggestion.replacement, granularity);
    let max_line = preview
        .split('\n')
        .map(char_count_f64)
        .fold(0.0_f64, f64::max);
    let span_extra = match granularity {
        DiffGranularity::Char => 0.0,
        DiffGranularity::Word => DIFF_SPAN_EXTRA_X_PT,
    };
    CARD_CHROME_X_PT
        + ICON_BUTTON_WITH_GAP_PT
        + DIFF_BUTTON_PADDING_X
        + span_extra
        + max_line * AVG_BODY_CHAR_PT
}

/// Estimates content-fitted panel width in points within `[MIN_PANEL_WIDTH, PANEL_WIDTH]`.
pub fn estimate_payload_width(payload: &FixPanelPayload) -> f64 {
    let action_width = match payload {
        FixPanelPayload::DictionaryChoices(dict) => {
            let visible = dict.visible_choices();
            let max_choice = visible
                .iter()
                .map(|c| {
                    char_count_f64(&diff_preview_text(&dict.original, c, DiffGranularity::Char))
                })
                .fold(0.0_f64, f64::max);
            CARD_CHROME_X_PT
                + ICON_BUTTON_WITH_GAP_PT
                + DIFF_BUTTON_PADDING_X
                + max_choice * AVG_BODY_CHAR_PT
        }
        FixPanelPayload::Suggestion(suggestion) => {
            let granularity = diff_granularity_for_suggestion(suggestion);
            suggestion_preferred_width(suggestion, granularity)
        }
        FixPanelPayload::SuggestionVariants(group) => group
            .variants
            .iter()
            .map(|variant| suggestion_preferred_width(variant, DiffGranularity::Word))
            .fold(MIN_PANEL_WIDTH, f64::max),
        FixPanelPayload::Loading(loading) => {
            CARD_CHROME_X_PT
                + DOT_WITH_GAP_PT
                + DIFF_BUTTON_PADDING_X
                + char_count_f64(&loading.message) * AVG_BODY_CHAR_PT
        }
        FixPanelPayload::Fallback(content) => {
            let max_line = content
                .suggested_text
                .split('\n')
                .map(char_count_f64)
                .fold(0.0_f64, f64::max);
            CARD_CHROME_X_PT + COPY_WITH_GAP_PT + max_line * AVG_BODY_CHAR_PT
        }
    };
    let raw = action_width.max(meta_row_min_width(payload));
    raw.ceil().clamp(MIN_PANEL_WIDTH, PANEL_WIDTH)
}

/// Estimates panel height in points from the suggested text at [`PANEL_WIDTH`].
pub fn estimate_panel_height(suggested_text: &str, _detail: Option<&str>) -> f64 {
    estimate_fallback_height_for_width(suggested_text, PANEL_WIDTH)
}

fn estimate_fallback_height_for_width(suggested_text: &str, width: f64) -> f64 {
    let available = (width - CARD_CHROME_X_PT - COPY_WITH_GAP_PT).max(80.0);
    let lines = clamped_preview_lines(suggested_text, chars_per_line_for_width(available));
    let body_h = (usize_to_f64(lines) * FALLBACK_LINE_HEIGHT).max(CHOICE_ROW_HEIGHT_PT);
    (BASE_CHROME_HEIGHT + body_h)
        .ceil()
        .clamp(MIN_PANEL_HEIGHT, MAX_PANEL_HEIGHT)
}

fn estimate_suggestion_height_for_width(
    suggestion: &SuggestionContent,
    granularity: DiffGranularity,
    width: f64,
) -> f64 {
    let available =
        (width - CARD_CHROME_X_PT - ICON_BUTTON_WITH_GAP_PT - DIFF_BUTTON_PADDING_X).max(80.0);
    let preview = diff_preview_text(&suggestion.original, &suggestion.replacement, granularity);
    let lines = clamped_preview_lines(&preview, chars_per_line_for_width(available));
    let body_h =
        (usize_to_f64(lines) * DIFF_LINE_HEIGHT + DIFF_BUTTON_PADDING_Y).max(CHOICE_ROW_HEIGHT_PT);
    (BASE_CHROME_HEIGHT + body_h)
        .ceil()
        .clamp(MIN_PANEL_HEIGHT, MAX_PANEL_HEIGHT)
}

/// Estimates panel height in points for any [`FixPanelPayload`] mode.
pub fn estimate_payload_height(payload: &FixPanelPayload) -> f64 {
    let width = estimate_payload_width(payload);
    match payload {
        FixPanelPayload::Loading(_) => (BASE_CHROME_HEIGHT + CHOICE_ROW_HEIGHT_PT)
            .ceil()
            .clamp(MIN_PANEL_HEIGHT, MAX_PANEL_HEIGHT),
        FixPanelPayload::Fallback(content) => {
            estimate_fallback_height_for_width(&content.suggested_text, width)
        }
        FixPanelPayload::DictionaryChoices(dict) => {
            let rows = dict.visible_choices().len().max(1);
            let body_h = usize_to_f64(rows) * CHOICE_ROW_HEIGHT_PT
                + usize_to_f64(rows.saturating_sub(1)) * CHOICE_ROW_GAP_PT;
            (BASE_CHROME_HEIGHT + body_h)
                .ceil()
                .clamp(MIN_PANEL_HEIGHT, MAX_PANEL_HEIGHT)
        }
        FixPanelPayload::Suggestion(suggestion) => {
            let granularity = diff_granularity_for_suggestion(suggestion);
            estimate_suggestion_height_for_width(suggestion, granularity, width)
        }
        FixPanelPayload::SuggestionVariants(group) => group
            .variants
            .iter()
            .map(|variant| {
                estimate_suggestion_height_for_width(variant, DiffGranularity::Word, width)
            })
            .fold(MIN_PANEL_HEIGHT, f64::max),
    }
}

/// Estimates content-fitted `(width, height)` in points for `payload`.
pub fn estimate_payload_size(payload: &FixPanelPayload) -> (f64, f64) {
    (
        estimate_payload_width(payload),
        estimate_payload_height(payload),
    )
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

/// Semantic category controlling metadata label and accent dot for a suggestion card.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SuggestionBadge {
    /// Localized spelling or grammar suggestion (`"Suggestion"`).
    #[default]
    Suggestion,
    /// Full-sentence or selection rewrite (`"AI Rewrite"`).
    AiRewrite,
}

impl SuggestionBadge {
    /// Short heading label kept for payload compatibility.
    pub const fn title(self) -> &'static str {
        match self {
            Self::Suggestion => "Suggested fix",
            Self::AiRewrite => "Suggested rewrite",
        }
    }

    /// Quiet metadata category label displayed next to the semantic dot.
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
    /// Short heading displayed for this fallback reason.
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

    /// Concise 1-line label rendered in the quiet metadata band.
    pub fn short_label(&self) -> String {
        match self {
            Self::RichDraftMentionGuard => String::from("Mention protected"),
            Self::RichDraftEmbeddedObject => String::from("Embedded item protected"),
            Self::RichDraftStructureGuard => String::from("Rich draft not edited"),
            Self::RichDraftMarkerOrFocusFailed => String::from("Could not apply in place"),
            Self::LargeRewrite {
                distance_percent: Some(pct),
            } => format!("Large rewrite ({pct}%)"),
            Self::LargeRewrite {
                distance_percent: None,
            } => String::from("Large rewrite (>30%)"),
            Self::StaleText => String::from("Draft changed"),
        }
    }

    /// Short status badge for this fallback reason.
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

    /// Human-readable explanation for this fallback reason.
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

/// Multiple single-word or short spelling replacements displayed as a vertical list of rows.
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

    /// Builds the [`SuggestionContent`] posted when the user clicks choice row `index`.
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

/// Content rendered inside the floating fix panel while an explicit AI rewrite is generating.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadingContent {
    pub message: String,
}

impl LoadingContent {
    /// Default status copy shown while generating an explicit selection AI rewrite.
    pub const DEFAULT_MESSAGE: &str = "Generating rewrite…";

    /// Encodes this loading payload for the NSH host channel.
    pub fn to_json(&self) -> JsonValue {
        json!({
            "kind": "loading",
            "message": self.message,
        })
    }

    /// Decodes a loading payload received over the NSH host channel.
    pub fn from_json(value: &JsonValue) -> Option<Self> {
        if value.get("kind").and_then(JsonValue::as_str)? != "loading" {
            return None;
        }
        let message = optional_non_empty_str(value, "message")
            .unwrap_or_else(|| String::from(Self::DEFAULT_MESSAGE));
        Some(Self { message })
    }
}

impl Default for LoadingContent {
    fn default() -> Self {
        Self {
            message: String::from(Self::DEFAULT_MESSAGE),
        }
    }
}

/// Mode-tagged payload rendered by [`FixPanelView`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixPanelPayload {
    /// Per-issue suggestion card with inline word-level diff and click-to-apply (ADR 0009).
    Suggestion(SuggestionContent),
    /// Dictionary quick-pick card with up to 5 vertical clickable replacement rows.
    DictionaryChoices(DictionaryChoicesContent),
    /// Multi-word or AI rewrite card with one or more selectable variants.
    SuggestionVariants(SuggestionVariantsContent),
    /// Non-clickable generating state while an explicit AI rewrite is in flight (ADR 0019).
    Loading(LoadingContent),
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

    /// Returns `true` when displaying dictionary quick-pick replacement rows.
    pub const fn is_dictionary_choices(&self) -> bool {
        matches!(self, Self::DictionaryChoices(_))
    }

    /// Returns `true` when displaying a non-clickable AI rewrite loading state.
    pub const fn is_loading(&self) -> bool {
        matches!(self, Self::Loading(_))
    }

    /// Returns `true` when displaying a non-clickable fallback/review card.
    pub const fn is_fallback(&self) -> bool {
        matches!(self, Self::Fallback(_))
    }

    /// Number of selectable diff variants (0 for dictionary, loading, and fallback modes).
    pub fn variant_count(&self) -> usize {
        match self {
            Self::Suggestion(_) => 1,
            Self::SuggestionVariants(group) => group.variants.len(),
            Self::DictionaryChoices(_) | Self::Loading(_) | Self::Fallback(_) => 0,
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
            Self::Suggestion(_)
            | Self::DictionaryChoices(_)
            | Self::Loading(_)
            | Self::Fallback(_) => 0,
        }
    }

    /// Returns the currently selected suggestion for apply/ignore/dismiss posts.
    pub fn active_suggestion(&self, variant_index: usize) -> Option<SuggestionContent> {
        match self {
            Self::Suggestion(suggestion) => Some(suggestion.clone()),
            Self::SuggestionVariants(group) => group.variant_at(variant_index).cloned(),
            Self::DictionaryChoices(dict) => Some(dict.primary_suggestion()),
            Self::Loading(_) | Self::Fallback(_) => None,
        }
    }

    /// Concise 1-line label rendered in the quiet metadata band next to the accent dot.
    pub fn category_label(&self) -> String {
        match self {
            Self::DictionaryChoices(dict) => {
                if dict.original.is_empty() {
                    String::from("Spelling")
                } else {
                    format!("Spelling · \"{}\"", dict.original)
                }
            }
            Self::Suggestion(suggestion) => {
                if is_single_word_replacement(suggestion) {
                    String::from("Spelling")
                } else {
                    String::from("Suggestion")
                }
            }
            Self::SuggestionVariants(group) => String::from(group.badge.label()),
            Self::Loading(_) => String::from(SuggestionBadge::AiRewrite.label()),
            Self::Fallback(content) => content.reason.short_label(),
        }
    }

    /// Short heading for this payload mode.
    pub const fn title(&self) -> &'static str {
        match self {
            Self::Suggestion(_) => SuggestionBadge::Suggestion.title(),
            Self::DictionaryChoices(_) => "Spelling suggestions",
            Self::SuggestionVariants(group) => group.badge.title(),
            Self::Loading(_) => "Generating rewrite",
            Self::Fallback(content) => content.reason.title(),
        }
    }

    /// Short status badge for this payload mode.
    pub const fn badge(&self) -> &'static str {
        match self {
            Self::Suggestion(_) | Self::DictionaryChoices(_) => SuggestionBadge::Suggestion.label(),
            Self::SuggestionVariants(group) => group.badge.label(),
            Self::Loading(_) => SuggestionBadge::AiRewrite.label(),
            Self::Fallback(content) => content.reason.badge(),
        }
    }

    const fn dot_color(&self) -> AdaptiveColor {
        match self {
            Self::Suggestion(_) | Self::DictionaryChoices(_) => {
                SuggestionBadge::Suggestion.dot_color()
            }
            Self::SuggestionVariants(group) => group.badge.dot_color(),
            Self::Loading(_) => SuggestionBadge::AiRewrite.dot_color(),
            Self::Fallback(content) => content.reason.dot_color(),
        }
    }

    /// Primary explanation for the active variant.
    pub fn message_for(&self, variant_index: usize) -> String {
        match self {
            Self::Suggestion(suggestion) => suggestion.explanation.clone(),
            Self::DictionaryChoices(dict) => dict.explanation.clone(),
            Self::SuggestionVariants(group) => group
                .variant_at(variant_index)
                .map(|v| v.explanation.clone())
                .unwrap_or_default(),
            Self::Loading(loading) => loading.message.clone(),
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
            Self::Loading(_) => None,
            Self::Fallback(content) => content.detail.as_deref(),
        }
    }

    /// Primary explanation for the initial variant.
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
            Self::Loading(loading) => loading.to_json(),
            Self::Fallback(content) => content.to_json(),
        }
    }

    /// Encodes this payload together with its [`PanelPlacement`] orientation.
    pub fn to_json_with_placement(&self, placement: PanelPlacement) -> JsonValue {
        let mut encoded = self.to_json();
        if let Some(obj) = encoded.as_object_mut() {
            obj.insert(String::from("placement"), json!(placement.tag()));
        }
        encoded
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
            Some("loading") => LoadingContent::from_json(value).map(Self::Loading),
            _ => FixPanelContent::from_json(value).map(Self::Fallback),
        }
    }

    /// Decodes a payload and its optional `"placement"` field, defaulting omitted placement to
    /// [`PanelPlacement::Above`].
    pub fn from_json_with_placement(value: &JsonValue) -> Option<(Self, PanelPlacement)> {
        let payload = Self::from_json(value)?;
        let placement = value
            .get("placement")
            .and_then(JsonValue::as_str)
            .and_then(PanelPlacement::from_tag)
            .unwrap_or_default();
        Some((payload, placement))
    }
}

/// Inline diff granularity selected for a suggestion or dictionary choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffGranularity {
    /// Letter-level inline diff for single-word replacements and active dictionary choices.
    Char,
    /// Word-level inline diff for multi-word, insertion, deletion, and AI rewrite suggestions.
    Word,
}

fn diff_granularity_for_suggestion(suggestion: &SuggestionContent) -> DiffGranularity {
    if is_single_word_replacement(suggestion) {
        DiffGranularity::Char
    } else {
        DiffGranularity::Word
    }
}

fn diff_granularity_for_payload(
    payload: &FixPanelPayload,
    suggestion: &SuggestionContent,
) -> DiffGranularity {
    match payload {
        FixPanelPayload::Suggestion(_) => diff_granularity_for_suggestion(suggestion),
        FixPanelPayload::SuggestionVariants(_)
        | FixPanelPayload::Loading(_)
        | FixPanelPayload::Fallback(_) => DiffGranularity::Word,
        FixPanelPayload::DictionaryChoices(_) => DiffGranularity::Char,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffKind {
    Unchanged,
    Removed,
    Added,
}

/// One inline diff run (word-level or character-level).
#[derive(Debug, Clone, PartialEq, Eq)]
enum DiffSegment {
    Unchanged(String),
    Removed(String),
    Added(String),
}

impl DiffSegment {
    const fn kind(&self) -> DiffKind {
        match self {
            Self::Unchanged(_) => DiffKind::Unchanged,
            Self::Removed(_) => DiffKind::Removed,
            Self::Added(_) => DiffKind::Added,
        }
    }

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

    fn push_char(&mut self, ch: char) {
        let target = match self {
            Self::Unchanged(s) | Self::Removed(s) | Self::Added(s) => s,
        };
        target.push(ch);
    }
}

fn push_diff_word(segments: &mut Vec<DiffSegment>, segment: DiffSegment) {
    if let Some(last) = segments.last_mut()
        && last.kind() == segment.kind()
    {
        last.push_word(segment.text());
        return;
    }
    segments.push(segment);
}

fn push_diff_char(segments: &mut Vec<DiffSegment>, kind: DiffKind, ch: char) {
    if let Some(last) = segments.last_mut()
        && last.kind() == kind
    {
        last.push_char(ch);
        return;
    }
    let mut run = String::with_capacity(ch.len_utf8());
    run.push(ch);
    segments.push(match kind {
        DiffKind::Unchanged => DiffSegment::Unchanged(run),
        DiffKind::Removed => DiffSegment::Removed(run),
        DiffKind::Added => DiffSegment::Added(run),
    });
}

/// Computes merged character/letter-level diff runs between `original` and `replacement`.
///
/// Pure insertions emit only [`DiffSegment::Added`] and pure deletions emit only
/// [`DiffSegment::Removed`] with no placeholder text. Falls back to a single
/// removed + added pair when `orig_chars * repl_chars` exceeds [`MAX_LCS_CELLS`].
fn compute_char_diff(original: &str, replacement: &str) -> Vec<DiffSegment> {
    if original.is_empty() && replacement.is_empty() {
        return Vec::new();
    }
    if original.is_empty() {
        return vec![DiffSegment::Added(replacement.to_owned())];
    }
    if replacement.is_empty() {
        return vec![DiffSegment::Removed(original.to_owned())];
    }
    if original == replacement {
        return vec![DiffSegment::Unchanged(replacement.to_owned())];
    }

    let orig_chars: Vec<char> = original.chars().collect();
    let repl_chars: Vec<char> = replacement.chars().collect();
    let rows = orig_chars.len();
    let cols = repl_chars.len();
    if rows.saturating_mul(cols) > MAX_LCS_CELLS {
        return vec![
            DiffSegment::Removed(original.to_owned()),
            DiffSegment::Added(replacement.to_owned()),
        ];
    }

    let stride = cols + 1;
    let mut dp = vec![0usize; (rows + 1) * stride];
    for r in (0..rows).rev() {
        for c in (0..cols).rev() {
            dp[r * stride + c] = if orig_chars[r] == repl_chars[c] {
                dp[(r + 1) * stride + c + 1] + 1
            } else {
                dp[(r + 1) * stride + c].max(dp[r * stride + c + 1])
            };
        }
    }

    let mut segments = Vec::new();
    let (mut r, mut c) = (0usize, 0usize);
    while r < rows && c < cols {
        if orig_chars[r] == repl_chars[c] {
            push_diff_char(&mut segments, DiffKind::Unchanged, orig_chars[r]);
            r += 1;
            c += 1;
        } else if dp[(r + 1) * stride + c] >= dp[r * stride + c + 1] {
            push_diff_char(&mut segments, DiffKind::Removed, orig_chars[r]);
            r += 1;
        } else {
            push_diff_char(&mut segments, DiffKind::Added, repl_chars[c]);
            c += 1;
        }
    }
    while r < rows {
        push_diff_char(&mut segments, DiffKind::Removed, orig_chars[r]);
        r += 1;
    }
    while c < cols {
        push_diff_char(&mut segments, DiffKind::Added, repl_chars[c]);
        c += 1;
    }
    segments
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
        | FixPanelPayload::SuggestionVariants(_)
        | FixPanelPayload::Loading(_) => String::new(),
    }
}

/// Steps a highlighted dictionary choice index forward or backward with wrap-around.
///
/// Returns `None` when `count == 0` or `delta == 0`.
fn step_choice_index(current: usize, count: usize, delta: i32) -> Option<usize> {
    if count == 0 || delta == 0 {
        return None;
    }
    let current = current.min(count - 1);
    let modulus = i32::try_from(count).unwrap_or(i32::MAX);
    let offset = usize::try_from(delta.rem_euclid(modulus)).unwrap_or(0);
    Some((current + offset) % count)
}

/// Steps a multi-word or AI rewrite variant index bounded within `0..count` (no wrap).
///
/// Returns `None` when `count <= 1`, `delta == 0`, or the index cannot move further.
fn step_variant_index(current: usize, count: usize, delta: i32) -> Option<usize> {
    if count <= 1 || delta == 0 {
        return None;
    }
    let clamped = current.min(count - 1);
    let next = if delta > 0 {
        clamped.saturating_add(1).min(count - 1)
    } else {
        clamped.saturating_sub(1)
    };
    (next != clamped).then_some(next)
}

/// Action triggered by keyboard navigation on a controlled or host-driven fix panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixPanelKeyAction {
    /// Applies the active suggestion/choice, or copies `suggested_text` in Fallback mode.
    Apply,
    /// Soft-ignores the active suggestion/choice (no-op in Fallback mode).
    Ignore,
    /// Dismisses the popup without recording soft-ignore.
    Dismiss,
}

/// Shared keyboard- and pointer-driven selection state for [`render_fix_panel_with_selection`].
#[derive(Clone, Copy)]
pub struct FixPanelSelection {
    active_variant: LinkedSignal<usize>,
    highlighted_choice: LinkedSignal<usize>,
}

impl std::fmt::Debug for FixPanelSelection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FixPanelSelection").finish_non_exhaustive()
    }
}

impl FixPanelSelection {
    /// Creates selection state that resets whenever `state`'s payload changes.
    pub fn for_payload(state: Signal<FixPanelPayload>) -> Self {
        let active_variant = linked_signal(move || state.get().initial_variant_index());
        let highlighted_choice = linked_signal(move || {
            let _ = state.get();
            0usize
        });
        Self {
            active_variant,
            highlighted_choice,
        }
    }

    /// Creates selection state that resets whenever the `(epoch, initial_variant_index)`
    /// pair returned by `source` changes, without writing signals inside an effect.
    pub fn for_reset_source(source: impl Fn() -> (u64, usize) + 'static) -> Self {
        let source = std::rc::Rc::new(source);
        let source_for_variant = std::rc::Rc::clone(&source);
        let active_variant = linked_signal(move || source_for_variant().1);
        let highlighted_choice = linked_signal(move || {
            let _ = source();
            0usize
        });
        Self {
            active_variant,
            highlighted_choice,
        }
    }

    /// Resets the highlighted dictionary choice and active variant for `payload`.
    pub fn reset_for(&self, payload: &FixPanelPayload) {
        self.active_variant.set(payload.initial_variant_index());
        self.highlighted_choice.set(0);
    }

    /// Steps the highlighted dictionary choice (wrapping) or rewrite variant (bounded).
    ///
    /// Returns `true` when the selection moved.
    pub fn step(&self, payload: &FixPanelPayload, delta: i32) -> bool {
        match payload {
            FixPanelPayload::DictionaryChoices(dict) => {
                let count = dict.visible_choices().len();
                if let Some(next) =
                    step_choice_index(self.highlighted_choice.get_untracked(), count, delta)
                {
                    self.highlighted_choice.set(next);
                    true
                } else {
                    false
                }
            }
            FixPanelPayload::SuggestionVariants(group) => {
                let current = self.active_variant.get_untracked();
                if let Some(next) = step_variant_index(current, group.variants.len(), delta) {
                    self.active_variant.set(next);
                    true
                } else {
                    false
                }
            }
            FixPanelPayload::Suggestion(_)
            | FixPanelPayload::Loading(_)
            | FixPanelPayload::Fallback(_) => false,
        }
    }

    /// Dispatches `action` for `payload` using the current choice or variant index.
    pub fn trigger(
        &self,
        payload: &FixPanelPayload,
        action: FixPanelKeyAction,
        on_post: impl Fn(&'static str, JsonValue),
    ) {
        dispatch_keyboard_action(
            payload,
            self.active_variant.get_untracked(),
            self.highlighted_choice.get_untracked(),
            action,
            on_post,
        );
    }
}

fn parse_keyboard_action(payload: &JsonValue) -> Option<FixPanelKeyAction> {
    match payload.get("action").and_then(JsonValue::as_str)? {
        "apply" => Some(FixPanelKeyAction::Apply),
        "ignore" => Some(FixPanelKeyAction::Ignore),
        "dismiss" => Some(FixPanelKeyAction::Dismiss),
        _ => None,
    }
}

fn dispatch_keyboard_action(
    payload: &FixPanelPayload,
    active_variant: usize,
    highlighted_choice: usize,
    action: FixPanelKeyAction,
    on_post: impl Fn(&'static str, JsonValue),
) {
    match action {
        FixPanelKeyAction::Apply => match payload {
            FixPanelPayload::DictionaryChoices(dict) => {
                if let Some(suggestion) = dict.suggestion_for_choice(highlighted_choice) {
                    on_post(FIX_PANEL_POST_APPLY, suggestion.to_json());
                }
            }
            FixPanelPayload::Suggestion(suggestion) => {
                on_post(FIX_PANEL_POST_APPLY, suggestion.to_json());
            }
            FixPanelPayload::SuggestionVariants(group) => {
                if let Some(variant) = group.variant_at(active_variant) {
                    on_post(FIX_PANEL_POST_APPLY, variant.to_json());
                }
            }
            FixPanelPayload::Loading(_) => {}
            FixPanelPayload::Fallback(content) => {
                on_post(
                    FIX_PANEL_POST_COPY,
                    json!({ "text": content.suggested_text }),
                );
            }
        },
        FixPanelKeyAction::Ignore => match payload {
            FixPanelPayload::DictionaryChoices(dict) => {
                let suggestion = dict
                    .suggestion_for_choice(highlighted_choice)
                    .unwrap_or_else(|| dict.primary_suggestion());
                on_post(FIX_PANEL_POST_IGNORE, suggestion.to_json());
            }
            FixPanelPayload::Suggestion(suggestion) => {
                on_post(FIX_PANEL_POST_IGNORE, suggestion.to_json());
            }
            FixPanelPayload::SuggestionVariants(group) => {
                if let Some(variant) = group.variant_at(active_variant) {
                    on_post(FIX_PANEL_POST_IGNORE, variant.to_json());
                }
            }
            FixPanelPayload::Loading(_) | FixPanelPayload::Fallback(_) => {}
        },
        FixPanelKeyAction::Dismiss => {
            let body = payload
                .active_suggestion(active_variant)
                .map_or(JsonValue::Null, |suggestion| suggestion.to_json());
            on_post(FIX_PANEL_POST_DISMISS, body);
        }
    }
}

fn parse_step_choice_delta(payload: &JsonValue) -> Option<i32> {
    let raw = payload.get("delta").and_then(JsonValue::as_i64)?;
    i32::try_from(raw).ok().filter(|&d| d != 0)
}

fn wheel_delta_step(delta: WheelDelta, accum: &Cell<f32>) -> Option<i32> {
    match delta {
        WheelDelta::Lines(point) => {
            accum.set(0.0);
            let axis = if point.y.abs() >= point.x.abs() {
                point.y
            } else {
                point.x
            };
            if !axis.is_finite() || axis == 0.0 {
                None
            } else if axis > 0.0 {
                Some(1)
            } else {
                Some(-1)
            }
        }
        WheelDelta::Points(point) => {
            let axis = if point.y.0.abs() >= point.x.0.abs() {
                point.y.0
            } else {
                point.x.0
            };
            if !axis.is_finite() || axis == 0.0 {
                return None;
            }
            let next = accum.get() + axis;
            if next >= WHEEL_POINTS_THRESHOLD {
                accum.set((next - WHEEL_POINTS_THRESHOLD).clamp(0.0, WHEEL_POINTS_THRESHOLD - 1.0));
                Some(1)
            } else if next <= -WHEEL_POINTS_THRESHOLD {
                accum.set(
                    (next + WHEEL_POINTS_THRESHOLD).clamp(-(WHEEL_POINTS_THRESHOLD - 1.0), 0.0),
                );
                Some(-1)
            } else {
                accum.set(next);
                None
            }
        }
    }
}

fn step_highlighted_choice(
    state: Signal<FixPanelPayload>,
    highlighted_choice: LinkedSignal<usize>,
    delta: i32,
) {
    if let FixPanelPayload::DictionaryChoices(dict) = state.get_untracked() {
        let count = dict.visible_choices().len();
        if let Some(next) = step_choice_index(highlighted_choice.get_untracked(), count, delta) {
            highlighted_choice.set(next);
        }
    }
}

/// Rust-only NSH component rendered inside the non-activating floating fix panel.
#[component]
pub fn FixPanelView() -> impl IntoElement {
    let state = signal(FixPanelPayload::default());
    let placement = signal(PanelPlacement::default());
    let selection = FixPanelSelection::for_payload(state);
    on_host_event(FIX_PANEL_EVENT_SHOW, move |payload| {
        if let Some((next, next_placement)) = FixPanelPayload::from_json_with_placement(payload) {
            selection.reset_for(&next);
            state.set(next);
            placement.set(next_placement);
        }
    });
    on_host_event(FIX_PANEL_EVENT_STEP_CHOICE, move |payload| {
        if let Some(delta) = parse_step_choice_delta(payload) {
            step_highlighted_choice(state, selection.highlighted_choice, delta);
        }
    });
    on_host_event(FIX_PANEL_EVENT_STEP_VARIANT, move |payload| {
        let Some(delta) = parse_step_choice_delta(payload) else {
            return;
        };
        let current_payload = state.get_untracked();
        let _ = selection.step(&current_payload, delta);
    });
    on_host_event(FIX_PANEL_EVENT_TRIGGER_ACTION, move |payload| {
        if let Some(action) = parse_keyboard_action(payload) {
            let current_payload = state.get_untracked();
            selection.trigger(&current_payload, action, host_post);
        }
    });

    let font_size = signal(DEFAULT_UI_FONT_SIZE);
    render_fix_panel_with_selection(state, placement, selection, font_size, host_post)
}

/// Renders the controlled [`FixPanelView`] backed by `state` and `on_post`
/// using [`DEFAULT_UI_FONT_SIZE`] and [`PanelPlacement::Above`].
pub fn render_fix_panel(
    state: Signal<FixPanelPayload>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let font_size = signal(DEFAULT_UI_FONT_SIZE);
    render_fix_panel_with_font_size(state, font_size, on_post)
}

/// Renders the controlled [`FixPanelView`] backed by `state`, `font_size`, and `on_post`
/// using [`PanelPlacement::Above`].
pub fn render_fix_panel_with_font_size(
    state: Signal<FixPanelPayload>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let placement = signal(PanelPlacement::default());
    render_fix_panel_with_placement(state, placement, font_size, on_post)
}

/// Renders the controlled [`FixPanelView`] backed by `state`, `placement`, `font_size`, and `on_post`.
pub fn render_fix_panel_with_placement(
    state: Signal<FixPanelPayload>,
    placement: Signal<PanelPlacement>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let selection = FixPanelSelection::for_payload(state);
    render_fix_panel_with_selection(state, placement, selection, font_size, on_post)
}

/// Renders the controlled [`FixPanelView`] backed by `state`, `placement`,
/// caller-owned [`FixPanelSelection`], `font_size`, and `on_post`.
pub fn render_fix_panel_with_selection(
    state: Signal<FixPanelPayload>,
    placement: Signal<PanelPlacement>,
    selection: FixPanelSelection,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    render_fix_panel_inner(
        state,
        placement,
        selection.active_variant,
        selection.highlighted_choice,
        font_size,
        on_post,
    )
}

fn render_fix_panel_inner(
    state: Signal<FixPanelPayload>,
    placement: Signal<PanelPlacement>,
    active_variant: LinkedSignal<usize>,
    highlighted_choice: LinkedSignal<usize>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let wheel_accum = Cell::new(0.0_f32);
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
        .overflow_hidden()
        .on_wheel(move |event: &WheelEvent| {
            if !state.get_untracked().is_dictionary_choices() {
                wheel_accum.set(0.0);
                return;
            }
            if let Some(delta) = wheel_delta_step(event.delta, &wheel_accum) {
                step_highlighted_choice(state, highlighted_choice, delta);
            }
        })
        .child(dynamic(move || {
            let container = view().flex_1().w_full().h_full().flex_col();
            match placement.get() {
                PanelPlacement::Below => container
                    .child(render_action_band(
                        state,
                        active_variant,
                        highlighted_choice,
                        font_size,
                        on_post,
                    ))
                    .child(render_divider())
                    .child(render_meta_band(state, active_variant, font_size, on_post)),
                PanelPlacement::Above => container
                    .child(render_meta_band(state, active_variant, font_size, on_post))
                    .child(render_divider())
                    .child(render_action_band(
                        state,
                        active_variant,
                        highlighted_choice,
                        font_size,
                        on_post,
                    )),
            }
        }))
}

fn render_divider() -> impl IntoElement {
    view()
        .w_full()
        .h(px(1.0))
        .flex_shrink_0()
        .bg(move || theme().border)
}

fn render_action_band(
    state: Signal<FixPanelPayload>,
    active_variant: LinkedSignal<usize>,
    active_choice: LinkedSignal<usize>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    view()
        .test_id("fix-panel-body")
        .flex_1()
        .w_full()
        .min_h(move || px(type_scale(font_size).control_height() + 12.0))
        .flex_col()
        .justify_center()
        .px(px(10.0))
        .py(px(6.0))
        .overflow_hidden()
        .child(dynamic(move || {
            let payload = state.get();
            match payload {
                FixPanelPayload::DictionaryChoices(dict) => render_dictionary_choices(
                    &dict,
                    active_choice,
                    state,
                    active_variant,
                    font_size,
                    on_post,
                )
                .into_element(),
                FixPanelPayload::Suggestion(_) | FixPanelPayload::SuggestionVariants(_) => {
                    let idx = active_variant.get();
                    render_clickable_suggestion(state, active_variant, idx, font_size, on_post)
                        .into_element()
                }
                FixPanelPayload::Loading(loading) => {
                    render_loading_action_row(&loading, font_size).into_element()
                }
                FixPanelPayload::Fallback(_) => {
                    render_fallback_action_row(state, font_size, on_post).into_element()
                }
            }
        }))
}

fn render_loading_action_row(loading: &LoadingContent, font_size: Signal<f32>) -> impl IntoElement {
    view()
        .test_id("fix-panel-loading")
        .w_full()
        .min_h(move || px(single_line_row_height(type_scale(font_size))))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .py(px(4.0))
        .child(
            view()
                .size(px(10.0))
                .flex_shrink_0()
                .rounded(px(999.0))
                .border(px(1.5))
                .border_color(DOT_AI_REWRITE),
        )
        .child(
            text(loading.message.clone())
                .flex_1()
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .text_size(move || px(type_scale(font_size).body()))
                .text_color(move || theme().muted_foreground),
        )
}

fn render_fallback_action_row(
    state: Signal<FixPanelPayload>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .overflow_hidden()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(render_fallback_preview(state, font_size)),
        )
        .child(render_copy_button(state, font_size, on_post))
}

fn render_meta_band(
    state: Signal<FixPanelPayload>,
    active_variant: LinkedSignal<usize>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    view()
        .test_id("fix-panel-meta")
        .accessibility_live_region(|| LiveRegion::Polite)
        .w_full()
        .min_h(move || px(type_scale(font_size).control_height() + 12.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(6.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .overflow_hidden()
                .child(
                    view()
                        .size(px(7.0))
                        .flex_shrink_0()
                        .rounded(px(999.0))
                        .bg(move || state.get().dot_color()),
                )
                .child(
                    text(move || state.get().category_label())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(move || px(type_scale(font_size).meta()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().muted_foreground)
                        .truncate(),
                ),
        )
        .child(
            view()
                .flex_row()
                .flex_shrink_0()
                .items_center()
                .gap(px(4.0))
                .child(render_variant_controls(state, active_variant, font_size))
                .child(render_close_button(
                    state,
                    active_variant,
                    font_size,
                    on_post,
                )),
        )
}

fn render_ignore_button(
    state: Signal<FixPanelPayload>,
    active_variant: LinkedSignal<usize>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    IconButton::new("fix-panel-ignore", "⊘", "Ignore suggestion", "Ignore")
        .accessibility_hint("Hides this suggestion now and shows it less often over time")
        .on_highlighted_surface()
        .fill_height()
        .render_with_width(font_size, single_line_row_height, move || {
            if let Some(suggestion) = state.get().active_suggestion(active_variant.get()) {
                on_post(FIX_PANEL_POST_IGNORE, suggestion.to_json());
            }
        })
}

fn render_close_button(
    state: Signal<FixPanelPayload>,
    active_variant: LinkedSignal<usize>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    IconButton::new("fix-panel-dismiss", "×", "Close", "Close")
        .accessibility_hint("Closes the panel without ignoring the suggestion")
        .render(font_size, move || {
            let payload = state
                .get()
                .active_suggestion(active_variant.get())
                .map_or(JsonValue::Null, |s| s.to_json());
            on_post(FIX_PANEL_POST_DISMISS, payload);
        })
}

fn render_copy_button(
    state: Signal<FixPanelPayload>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    button()
        .test_id("fix-panel-copy")
        .accessibility_label("Copy suggested fix")
        .accessibility_hint("Copies the suggested text to the clipboard and closes the panel")
        .flex_row()
        .items_center()
        .justify_center()
        .h(move || px(type_scale(font_size).control_height()))
        .px(px(12.0))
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
}

fn render_dictionary_choices(
    dict: &DictionaryChoicesContent,
    active_choice: LinkedSignal<usize>,
    state: Signal<FixPanelPayload>,
    active_variant: LinkedSignal<usize>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let visible = dict.visible_choices();
    let count = visible.len();
    let mut list = view().w_full().flex_col().gap(px(4.0));
    for (idx, choice) in visible.iter().enumerate() {
        let Some(suggestion) = dict.suggestion_for_choice(idx) else {
            continue;
        };
        let label = format!("Apply \"{choice}\"");
        let row_test_id = format!("fix-panel-choice-row-{idx}");
        let choice_test_id = format!("fix-panel-choice-{idx}");
        let choice_text = choice.clone();
        let diff_segments = compute_char_diff(&dict.original, choice);
        let row_active =
            linked_signal(move || active_choice.get().min(count.saturating_sub(1)) == idx);

        let content = dynamic(move || {
            if row_active.get() {
                render_diff_paragraph(diff_segments.clone(), DiffGranularity::Char, 1, font_size)
                    .into_element()
            } else {
                text(choice_text.clone())
                    .w_full()
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail)
                    .text_size(move || px(type_scale(font_size).body()))
                    .text_color(move || theme().popover_foreground)
                    .into_element()
            }
        });

        let apply_btn = button()
            .test_id(&choice_test_id)
            .accessibility_label(label)
            .accessibility_hint("Applies this replacement in place and closes the panel")
            .flex_1()
            .min_w(px(0.0))
            .min_h(move || px(single_line_row_height(type_scale(font_size))))
            .flex_row()
            .items_center()
            .justify_start()
            .rounded(px(8.0))
            .px(px(8.0))
            .py(px(4.0))
            .active(|s| s.bg(INTERACTIVE_ACTIVE_BG))
            .on_press(move || {
                on_post(FIX_PANEL_POST_APPLY, suggestion.to_json());
            })
            .child(content);

        let row = view()
            .test_id(&row_test_id)
            .w_full()
            .min_h(move || px(single_line_row_height(type_scale(font_size))))
            .flex_row()
            .items_stretch()
            .gap(px(4.0))
            .rounded(px(8.0))
            .style_when(move || row_active.get(), |s| s.bg(INTERACTIVE_HOVER_BG))
            .on_mouse_enter(move |_: &MouseEvent| {
                if active_choice.get_untracked() != idx {
                    active_choice.set(idx);
                }
            })
            .child(apply_btn)
            .child(when(
                move || row_active.get(),
                move || render_ignore_button(state, active_variant, font_size, on_post),
            ));

        list = list.child(row);
    }
    list
}

fn render_diff_paragraph(
    segments: Vec<DiffSegment>,
    granularity: DiffGranularity,
    max_lines: u32,
    font_size: Signal<f32>,
) -> impl IntoElement {
    let mut paragraph = text("")
        .w_full()
        .number_of_lines(max_lines)
        .text_overflow(EllipsizeMode::Tail)
        .text_size(move || px(type_scale(font_size).body()))
        .text_color(move || theme().popover_foreground);

    let mut tagged_removed = false;
    let mut tagged_added = false;
    for (idx, segment) in segments.into_iter().enumerate() {
        if granularity == DiffGranularity::Word && idx > 0 {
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
                    .bg(DIFF_REMOVED_BG);
                span = match granularity {
                    DiffGranularity::Char => span.rounded(px(3.0)),
                    DiffGranularity::Word => span.rounded(px(4.0)).px(px(3.0)),
                };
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
                    .bg(DIFF_ADDED_BG);
                span = match granularity {
                    DiffGranularity::Char => span.rounded(px(3.0)),
                    DiffGranularity::Word => span.rounded(px(4.0)).px(px(3.0)),
                };
                if !tagged_added {
                    tagged_added = true;
                    span = span.test_id("fix-panel-replacement");
                }
                paragraph = paragraph.child(span);
            }
        }
    }
    paragraph
}

fn render_clickable_suggestion(
    state: Signal<FixPanelPayload>,
    active_variant: LinkedSignal<usize>,
    variant_index: usize,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let payload = state.get();
    let Some(suggestion) = payload.active_suggestion(variant_index) else {
        return view().into_element();
    };
    let granularity = diff_granularity_for_payload(&payload, &suggestion);
    render_clickable_diff(
        suggestion,
        granularity,
        state,
        active_variant,
        font_size,
        on_post,
    )
    .into_element()
}

fn render_clickable_diff(
    suggestion: SuggestionContent,
    granularity: DiffGranularity,
    state: Signal<FixPanelPayload>,
    active_variant: LinkedSignal<usize>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let segments = match granularity {
        DiffGranularity::Char => compute_char_diff(&suggestion.original, &suggestion.replacement),
        DiffGranularity::Word => compute_word_diff(&suggestion.original, &suggestion.replacement),
    };
    let paragraph = render_diff_paragraph(segments, granularity, MAX_PREVIEW_LINES, font_size);

    let apply_btn = button()
        .test_id("fix-panel-apply")
        .accessibility_label("Apply suggested fix")
        .accessibility_hint("Applies the suggested fix in place and closes the panel")
        .flex_1()
        .min_w(px(0.0))
        .min_h(move || px(single_line_row_height(type_scale(font_size))))
        .flex_row()
        .items_center()
        .justify_start()
        .rounded(px(8.0))
        .px(px(8.0))
        .py(px(4.0))
        .active(|s| s.bg(INTERACTIVE_ACTIVE_BG))
        .on_press(move || {
            on_post(FIX_PANEL_POST_APPLY, suggestion.to_json());
        })
        .child(paragraph);

    view()
        .test_id("fix-panel-suggestion-row")
        .w_full()
        .min_h(move || px(single_line_row_height(type_scale(font_size))))
        .flex_row()
        .items_stretch()
        .gap(px(4.0))
        .rounded(px(8.0))
        .hover(|s| s.bg(INTERACTIVE_HOVER_BG))
        .child(apply_btn)
        .child(render_ignore_button(
            state,
            active_variant,
            font_size,
            on_post,
        ))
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

fn render_variant_controls(
    state: Signal<FixPanelPayload>,
    active_variant: LinkedSignal<usize>,
    font_size: Signal<f32>,
) -> impl IntoElement {
    when(
        move || state.get().has_multiple_variants(),
        move || {
            dynamic(move || {
                let count = state.get().variant_count();
                let current = active_variant.get().min(count.saturating_sub(1));
                let prev_state = if current == 0 {
                    IconButtonState::Disabled
                } else {
                    IconButtonState::Enabled
                };
                let next_state = if current + 1 >= count {
                    IconButtonState::Disabled
                } else {
                    IconButtonState::Enabled
                };
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        IconButton::new(
                            "fix-panel-prev-variant",
                            "<",
                            "Previous suggestion variant",
                            "Previous variant",
                        )
                        .accessibility_hint("Shows the previous rewrite suggestion")
                        .state(prev_state)
                        .render(font_size, move || {
                            let idx = active_variant.get();
                            if idx > 0 {
                                active_variant.set(idx - 1);
                            }
                        }),
                    )
                    .child(
                        IconButton::new(
                            "fix-panel-next-variant",
                            ">",
                            "Next suggestion variant",
                            "Next variant",
                        )
                        .accessibility_hint("Shows the next rewrite suggestion")
                        .state(next_state)
                        .render(font_size, move || {
                            let max_idx = state.get().variant_count().saturating_sub(1);
                            let idx = active_variant.get();
                            if idx < max_idx {
                                active_variant.set(idx + 1);
                            }
                        }),
                    )
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use nsh_core::{
        color::Hsla,
        geometry::{Point, Points},
        prelude::WheelDelta,
    };

    use super::{
        DIFF_ADDED_BG, DIFF_ADDED_FG, DIFF_REMOVED_BG, DIFF_REMOVED_FG, DictionaryChoicesContent,
        DiffGranularity, DiffSegment, FallbackReason, FixPanelContent, FixPanelKeyAction,
        FixPanelPayload, INTERACTIVE_ACTIVE_BG, INTERACTIVE_HOVER_BG, LoadingContent,
        MAX_DICTIONARY_CHOICES, MAX_PANEL_HEIGHT, MIN_PANEL_HEIGHT, MIN_PANEL_WIDTH, PANEL_WIDTH,
        PanelPlacement, SuggestionBadge, SuggestionContent, SuggestionVariantsContent,
        compute_char_diff, compute_word_diff, diff_granularity_for_payload,
        diff_granularity_for_suggestion, dispatch_keyboard_action, estimate_panel_height,
        estimate_payload_height, estimate_payload_size, estimate_payload_width,
        is_single_word_replacement, parse_keyboard_action, parse_step_choice_delta,
        single_line_row_height, step_choice_index, step_variant_index, wheel_delta_step,
    };
    use crate::typography::{
        DEFAULT_UI_FONT_SIZE, MAX_UI_FONT_SIZE, MIN_UI_FONT_SIZE, UiTypeScale,
    };
    use nsh_core::element::AdaptiveColor;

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
    fn diff_and_row_surface_tokens_meet_wcag_aa_and_differ_across_themes() {
        let popover_fg = AdaptiveColor::rgb(0x18_18_1B, 0xFA_FA_FA);
        let pairs = [
            ("diff removed", DIFF_REMOVED_FG, DIFF_REMOVED_BG),
            ("diff added", DIFF_ADDED_FG, DIFF_ADDED_BG),
            ("hover/active row surface", popover_fg, INTERACTIVE_HOVER_BG),
            ("pressed row surface", popover_fg, INTERACTIVE_ACTIVE_BG),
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
    fn classifies_single_word_replacements_and_category_labels() {
        let single = SuggestionContent {
            paragraph_index: 0,
            span_index: 0,
            start_utf16: 0,
            end_utf16: 3,
            original: String::from("teh"),
            replacement: String::from("the"),
            explanation: SuggestionContent::default_explanation("teh", "the"),
            detail: None,
        };
        assert!(is_single_word_replacement(&single));
        assert_eq!(
            FixPanelPayload::Suggestion(single).category_label(),
            "Spelling"
        );

        let multi = SuggestionContent {
            paragraph_index: 0,
            span_index: 0,
            start_utf16: 0,
            end_utf16: 10,
            original: String::from("very quick"),
            replacement: String::from("rapid"),
            explanation: String::from("Tighten phrasing."),
            detail: None,
        };
        assert!(!is_single_word_replacement(&multi));
        assert_eq!(
            FixPanelPayload::Suggestion(multi).category_label(),
            "Suggestion"
        );

        let insert = SuggestionContent {
            paragraph_index: 0,
            span_index: 0,
            start_utf16: 0,
            end_utf16: 0,
            original: String::new(),
            replacement: String::from("very"),
            explanation: String::from("Insert."),
            detail: None,
        };
        assert!(!is_single_word_replacement(&insert));

        let dict = FixPanelPayload::DictionaryChoices(DictionaryChoicesContent {
            paragraph_index: 0,
            span_index: 0,
            start_utf16: 0,
            end_utf16: 3,
            original: String::from("teh"),
            choices: vec![String::from("the"), String::from("ten")],
            explanation: DictionaryChoicesContent::default_explanation("teh"),
            detail: None,
        });
        assert_eq!(dict.category_label(), "Spelling · \"teh\"");

        assert_eq!(
            FallbackReason::LargeRewrite {
                distance_percent: Some(42)
            }
            .short_label(),
            "Large rewrite (42%)"
        );
        assert_eq!(
            FallbackReason::LargeRewrite {
                distance_percent: None
            }
            .short_label(),
            "Large rewrite (>30%)"
        );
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
    fn computes_char_level_diff_for_single_word_replacements_and_edge_cases() {
        assert_eq!(
            compute_char_diff("teh", "the"),
            vec![
                DiffSegment::Unchanged(String::from("t")),
                DiffSegment::Removed(String::from("e")),
                DiffSegment::Unchanged(String::from("h")),
                DiffSegment::Added(String::from("e")),
            ],
            "transposition highlights only changed letters"
        );
        assert_eq!(
            compute_char_diff("teh", "ten"),
            vec![
                DiffSegment::Unchanged(String::from("te")),
                DiffSegment::Removed(String::from("h")),
                DiffSegment::Added(String::from("n")),
            ],
            "trailing substitution merges unchanged prefix"
        );
        assert_eq!(
            compute_char_diff("cat", "bat"),
            vec![
                DiffSegment::Removed(String::from("c")),
                DiffSegment::Added(String::from("b")),
                DiffSegment::Unchanged(String::from("at")),
            ],
            "leading letter replacement emits removed then added without extra padding"
        );
        assert_eq!(
            compute_char_diff("recieve", "receive"),
            vec![
                DiffSegment::Unchanged(String::from("rec")),
                DiffSegment::Removed(String::from("i")),
                DiffSegment::Unchanged(String::from("e")),
                DiffSegment::Added(String::from("i")),
                DiffSegment::Unchanged(String::from("ve")),
            ],
            "interior transposition preserves surrounding unchanged letters"
        );
        assert_eq!(
            compute_char_diff("", "the"),
            vec![DiffSegment::Added(String::from("the"))],
            "empty original emits plain added replacement"
        );
        assert_eq!(
            compute_char_diff("extra", ""),
            vec![DiffSegment::Removed(String::from("extra"))],
            "empty replacement emits removed original"
        );
        assert_eq!(
            compute_char_diff("the", "the"),
            vec![DiffSegment::Unchanged(String::from("the"))],
            "identical words emit single unchanged run"
        );
        assert_eq!(
            compute_char_diff("", ""),
            Vec::new(),
            "empty pair emits no segments"
        );
        assert_eq!(
            compute_char_diff("café", "cafe"),
            vec![
                DiffSegment::Unchanged(String::from("caf")),
                DiffSegment::Removed(String::from("é")),
                DiffSegment::Added(String::from("e")),
            ],
            "handles multi-byte Unicode scalar values cleanly"
        );
    }

    #[test]
    fn dispatches_char_diff_for_single_word_and_word_diff_for_other_suggestions() {
        let make = |original: &str, replacement: &str| SuggestionContent {
            paragraph_index: 0,
            span_index: 0,
            start_utf16: 0,
            end_utf16: original.len(),
            original: original.to_owned(),
            replacement: replacement.to_owned(),
            explanation: SuggestionContent::default_explanation(original, replacement),
            detail: None,
        };

        let single = make("teh", "the");
        assert_eq!(
            diff_granularity_for_suggestion(&single),
            DiffGranularity::Char
        );
        assert_eq!(
            diff_granularity_for_payload(&FixPanelPayload::Suggestion(single.clone()), &single),
            DiffGranularity::Char
        );

        let multi_orig = make("very quick", "rapid");
        assert_eq!(
            diff_granularity_for_suggestion(&multi_orig),
            DiffGranularity::Word
        );

        let multi_repl = make("alot", "a lot");
        assert_eq!(
            diff_granularity_for_suggestion(&multi_repl),
            DiffGranularity::Word
        );

        let insert = make("", "very");
        assert_eq!(
            diff_granularity_for_suggestion(&insert),
            DiffGranularity::Word
        );

        let delete = make("extra", "");
        assert_eq!(
            diff_granularity_for_suggestion(&delete),
            DiffGranularity::Word
        );

        let ai_variants = FixPanelPayload::SuggestionVariants(SuggestionVariantsContent {
            badge: SuggestionBadge::AiRewrite,
            initial_index: 0,
            variants: vec![single.clone()],
        });
        assert_eq!(
            diff_granularity_for_payload(&ai_variants, &single),
            DiffGranularity::Word,
            "AI rewrite variants always stay word-level"
        );

        let dict = FixPanelPayload::DictionaryChoices(DictionaryChoicesContent {
            paragraph_index: 0,
            span_index: 0,
            start_utf16: 0,
            end_utf16: 3,
            original: String::from("teh"),
            choices: vec![String::from("the"), String::from("ten")],
            explanation: DictionaryChoicesContent::default_explanation("teh"),
            detail: None,
        });
        assert_eq!(
            diff_granularity_for_payload(&dict, &single),
            DiffGranularity::Char,
            "dictionary multi-choice active row uses letter-level diff"
        );
    }

    #[test]
    fn single_line_row_height_matches_control_height_and_scales_with_body_text() {
        let min_scale = UiTypeScale::new(MIN_UI_FONT_SIZE);
        let default_scale = UiTypeScale::new(DEFAULT_UI_FONT_SIZE);
        let max_scale = UiTypeScale::new(MAX_UI_FONT_SIZE);

        assert!(
            (single_line_row_height(min_scale) - 28.0).abs() < f32::EPSILON,
            "min scale single-line row height should be 28pt"
        );
        assert!(
            (single_line_row_height(default_scale) - 28.0).abs() < f32::EPSILON,
            "default scale single-line row height should be 28pt"
        );
        assert!(
            single_line_row_height(max_scale) >= max_scale.control_height(),
            "max scale single-line row height must stay >= control_height()"
        );
        assert!(
            single_line_row_height(max_scale) >= max_scale.body() + 8.0,
            "max scale single-line row height must fit body text + vertical padding"
        );
    }

    #[test]
    fn estimates_content_fitted_size_within_bounds_and_caps_preview_lines() {
        let short = estimate_panel_height("Hello world", None);
        assert!(
            (short - MIN_PANEL_HEIGHT).abs() < 4.0,
            "expected short fallback near MIN_PANEL_HEIGHT, got {short}"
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

        let single_word = FixPanelPayload::Suggestion(SuggestionContent {
            paragraph_index: 0,
            span_index: 0,
            start_utf16: 0,
            end_utf16: 3,
            original: String::from("teh"),
            replacement: String::from("the"),
            explanation: SuggestionContent::default_explanation("teh", "the"),
            detail: None,
        });
        let (sw, sh) = estimate_payload_size(&single_word);
        assert!(
            (MIN_PANEL_WIDTH..=300.0).contains(&sw),
            "expected compact width for single-word fix, got {sw}"
        );
        assert!(
            (MIN_PANEL_HEIGHT..=100.0).contains(&sh),
            "expected compact height for single-word fix, got {sh}"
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
    fn estimates_vertical_dictionary_list_height_and_caps_at_five_rows() {
        let make_dict = |n: usize| {
            FixPanelPayload::DictionaryChoices(DictionaryChoicesContent {
                paragraph_index: 0,
                span_index: 0,
                start_utf16: 0,
                end_utf16: 3,
                original: String::from("teh"),
                choices: (0..n).map(|i| format!("choice{i}")).collect(),
                explanation: DictionaryChoicesContent::default_explanation("teh"),
                detail: None,
            })
        };
        let dict_one_h = estimate_payload_height(&make_dict(1));
        let dict_three_h = estimate_payload_height(&make_dict(3));
        let dict_five_h = estimate_payload_height(&make_dict(5));
        let dict_eight = make_dict(8);
        let dict_eight_w = estimate_payload_width(&dict_eight);
        let dict_eight_h = estimate_payload_height(&dict_eight);

        assert!(
            (MIN_PANEL_WIDTH..=PANEL_WIDTH).contains(&dict_eight_w),
            "expected dictionary width within bounds, got {dict_eight_w}"
        );
        assert!(
            (MIN_PANEL_HEIGHT..=MAX_PANEL_HEIGHT).contains(&dict_eight_h),
            "expected dictionary height within bounds, got {dict_eight_h}"
        );
        assert!(
            dict_one_h < dict_three_h && dict_three_h < dict_five_h,
            "expected vertical choice height to grow with row count: 1={dict_one_h}, 3={dict_three_h}, 5={dict_five_h}"
        );
        assert!(
            (dict_eight_h - dict_five_h).abs() < f64::EPSILON,
            "expected 8 choices to cap at 5-row height ({dict_five_h}), got {dict_eight_h}"
        );
    }

    #[test]
    fn round_trips_payloads_and_placement() {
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
        assert_eq!(
            FixPanelPayload::from_json_with_placement(&suggestion.to_json()),
            Some((suggestion.clone(), PanelPlacement::Above)),
            "omitted placement must default to Above"
        );
        assert_eq!(
            FixPanelPayload::from_json_with_placement(
                &suggestion.to_json_with_placement(PanelPlacement::Below)
            ),
            Some((suggestion.clone(), PanelPlacement::Below)),
            "explicit Below placement round-trips"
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

    #[test]
    fn steps_dictionary_choice_index_with_wrap_around() {
        assert_eq!(step_choice_index(0, 3, 1), Some(1));
        assert_eq!(step_choice_index(2, 3, 1), Some(0), "wraps forward");
        assert_eq!(step_choice_index(0, 3, -1), Some(2), "wraps backward");
        assert_eq!(step_choice_index(1, 3, -1), Some(0));
        assert_eq!(step_choice_index(0, 1, 1), Some(0), "single choice stays 0");
        assert_eq!(
            step_choice_index(9, 3, 1),
            Some(0),
            "clamps out-of-range current before stepping"
        );
        assert_eq!(step_choice_index(0, 0, 1), None, "empty choices is no-op");
        assert_eq!(step_choice_index(0, 3, 0), None, "zero delta is no-op");
    }

    #[test]
    fn parses_step_choice_host_event_delta() {
        assert_eq!(
            parse_step_choice_delta(&serde_json::json!({ "delta": 1 })),
            Some(1)
        );
        assert_eq!(
            parse_step_choice_delta(&serde_json::json!({ "delta": -1 })),
            Some(-1)
        );
        assert_eq!(
            parse_step_choice_delta(&serde_json::json!({ "delta": 0 })),
            None
        );
        assert_eq!(parse_step_choice_delta(&serde_json::json!({})), None);
        assert_eq!(
            parse_step_choice_delta(&serde_json::json!({ "delta": "1" })),
            None
        );
    }

    #[test]
    fn steps_variant_index_bounded_without_wrapping() {
        assert_eq!(step_variant_index(0, 3, 1), Some(1));
        assert_eq!(step_variant_index(1, 3, 1), Some(2));
        assert_eq!(step_variant_index(2, 3, 1), None, "clamped at last variant");
        assert_eq!(step_variant_index(2, 3, -1), Some(1));
        assert_eq!(
            step_variant_index(0, 3, -1),
            None,
            "clamped at first variant"
        );
        assert_eq!(step_variant_index(0, 1, 1), None, "single variant is no-op");
        assert_eq!(step_variant_index(0, 0, 1), None, "empty group is no-op");
        assert_eq!(step_variant_index(1, 3, 0), None, "zero delta is no-op");
        assert_eq!(
            step_variant_index(9, 3, -1),
            Some(1),
            "clamps out-of-range index before stepping"
        );
    }

    #[test]
    fn parses_keyboard_action_host_events() {
        assert_eq!(
            parse_keyboard_action(&serde_json::json!({ "action": "apply" })),
            Some(FixPanelKeyAction::Apply)
        );
        assert_eq!(
            parse_keyboard_action(&serde_json::json!({ "action": "ignore" })),
            Some(FixPanelKeyAction::Ignore)
        );
        assert_eq!(
            parse_keyboard_action(&serde_json::json!({ "action": "dismiss" })),
            Some(FixPanelKeyAction::Dismiss)
        );
        assert_eq!(
            parse_keyboard_action(&serde_json::json!({ "action": "unknown" })),
            None
        );
        assert_eq!(parse_keyboard_action(&serde_json::json!({})), None);
    }

    #[test]
    fn converts_wheel_deltas_into_discrete_choice_steps() {
        let accum = Cell::new(0.0_f32);

        // Discrete mouse wheel notches step immediately.
        assert_eq!(
            wheel_delta_step(WheelDelta::Lines(Point { x: 0.0, y: 1.0 }), &accum),
            Some(1)
        );
        assert_eq!(
            wheel_delta_step(WheelDelta::Lines(Point { x: 0.0, y: -1.0 }), &accum),
            Some(-1)
        );
        assert_eq!(
            wheel_delta_step(WheelDelta::Lines(Point { x: 0.0, y: 0.0 }), &accum),
            None
        );

        // Precise trackpad deltas accumulate until threshold.
        assert_eq!(
            wheel_delta_step(
                WheelDelta::Points(Point {
                    x: Points(0.0),
                    y: Points(10.0),
                }),
                &accum
            ),
            None
        );
        assert_eq!(
            wheel_delta_step(
                WheelDelta::Points(Point {
                    x: Points(0.0),
                    y: Points(10.0),
                }),
                &accum
            ),
            Some(1)
        );
        assert_eq!(
            wheel_delta_step(
                WheelDelta::Points(Point {
                    x: Points(-20.0),
                    y: Points(0.0),
                }),
                &accum
            ),
            Some(-1)
        );
    }

    #[test]
    fn round_trips_loading_payload_and_ignores_apply_and_ignore_actions() {
        let default_loading = LoadingContent::default();
        assert_eq!(default_loading.message, "Generating rewrite…");

        let payload = FixPanelPayload::Loading(default_loading);
        assert!(payload.is_loading());
        assert!(!payload.is_suggestion());
        assert!(!payload.is_dictionary_choices());
        assert!(!payload.is_fallback());
        assert_eq!(payload.category_label(), "AI Rewrite");
        assert_eq!(payload.variant_count(), 0);
        assert_eq!(payload.active_suggestion(0), None);
        assert_eq!(estimate_payload_size(&payload), (260.0, 86.0));

        assert_eq!(
            FixPanelPayload::from_json(&payload.to_json()),
            Some(payload.clone()),
            "loading payload should round-trip through JSON"
        );
        assert_eq!(
            FixPanelPayload::from_json(&serde_json::json!({ "kind": "loading" })),
            Some(payload.clone()),
            "missing message should default to Generating rewrite…"
        );
        assert_eq!(
            FixPanelPayload::from_json(&serde_json::json!({ "kind": "loading", "message": "" })),
            Some(payload.clone()),
            "empty message should default to Generating rewrite…"
        );

        let posts = std::cell::RefCell::new(Vec::new());
        dispatch_keyboard_action(&payload, 0, 0, FixPanelKeyAction::Apply, |name, data| {
            posts.borrow_mut().push((name, data));
        });
        dispatch_keyboard_action(&payload, 0, 0, FixPanelKeyAction::Ignore, |name, data| {
            posts.borrow_mut().push((name, data));
        });
        assert!(
            posts.borrow().is_empty(),
            "Loading mode must treat Apply and Ignore actions as no-ops"
        );

        dispatch_keyboard_action(&payload, 0, 0, FixPanelKeyAction::Dismiss, |name, data| {
            posts.borrow_mut().push((name, data));
        });
        assert_eq!(
            *posts.borrow(),
            vec![(super::FIX_PANEL_POST_DISMISS, serde_json::Value::Null)],
            "Loading mode Dismiss must post null payload"
        );
    }
}
