//! Pure NSH view and payload types for the non-activating floating fix panel.

use nsh_base::{button, theme};
use nsh_core::{
    LiveRegion,
    access::Capabilities,
    element::Signal,
    prelude::{
        AccessibilityRole, Accessible, ComponentBuilder, FontWeight, Interactive, IntoElement,
        Length, ParentElement, Styled, component, host_post, on_host_event, px, scroll, signal,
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

/// Estimated characters per wrapped line inside the suggested-text body.
const APPROX_CHARS_PER_LINE: usize = 54;
/// Vertical chrome (header, message, footer, padding, gaps) excluding body text.
const BASE_CHROME_HEIGHT: f64 = 168.0;
/// Vertical padding added when a secondary detail line is present.
const DETAIL_EXTRA_HEIGHT: f64 = 20.0;
/// Estimated line height of the body text in points.
const BODY_LINE_HEIGHT: f64 = 19.0;

/// Host-to-NSH event updating the displayed suggestion or fallback/review payload.
pub const FIX_PANEL_EVENT_SHOW: &str = "fix_panel.show";
/// NSH-to-host post fired when the user presses Apply in suggestion mode.
pub const FIX_PANEL_POST_APPLY: &str = "fix_panel.apply";
/// NSH-to-host post fired when the user presses Copy in fallback mode.
pub const FIX_PANEL_POST_COPY: &str = "fix_panel.copy";
/// NSH-to-host post fired when the user presses Dismiss.
pub const FIX_PANEL_POST_DISMISS: &str = "fix_panel.dismiss";

/// Extra vertical height (labels and gap) inside the suggestion comparison body.
const SUGGESTION_EXTRA_HEIGHT: f64 = 42.0;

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

/// Estimates panel height in points from the suggested text and optional detail line.
pub fn estimate_panel_height(suggested_text: &str, detail: Option<&str>) -> f64 {
    let lines = wrapped_line_count(suggested_text);
    let lines_f = f64::from(u32::try_from(lines).unwrap_or(u32::MAX));
    let detail_height = if detail.is_some_and(|s| !s.is_empty()) {
        DETAIL_EXTRA_HEIGHT
    } else {
        0.0
    };
    let raw = BASE_CHROME_HEIGHT + detail_height + lines_f * BODY_LINE_HEIGHT;
    raw.clamp(MIN_PANEL_HEIGHT, MAX_PANEL_HEIGHT)
}

/// Estimates panel height in points for either a suggestion card or a fallback panel.
pub fn estimate_payload_height(payload: &FixPanelPayload) -> f64 {
    match payload {
        FixPanelPayload::Fallback(content) => {
            estimate_panel_height(&content.suggested_text, content.detail.as_deref())
        }
        FixPanelPayload::Suggestion(suggestion) => {
            let orig_lines = wrapped_line_count(&suggestion.original);
            let repl_lines = wrapped_line_count(&suggestion.replacement);
            let lines_f = f64::from(u32::try_from(orig_lines + repl_lines).unwrap_or(u32::MAX));
            let explanation_extra = wrapped_line_count(&suggestion.explanation).saturating_sub(1);
            let explanation_f = f64::from(u32::try_from(explanation_extra).unwrap_or(u32::MAX));
            let detail_height = if suggestion.detail.as_deref().is_some_and(|s| !s.is_empty()) {
                DETAIL_EXTRA_HEIGHT
            } else {
                0.0
            };
            let raw = BASE_CHROME_HEIGHT
                + SUGGESTION_EXTRA_HEIGHT
                + detail_height
                + (lines_f + explanation_f) * BODY_LINE_HEIGHT;
            raw.clamp(MIN_PANEL_HEIGHT, MAX_PANEL_HEIGHT)
        }
    }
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
        ]
    });
    Capabilities::from_json(&grants)
        .expect("static fix-panel host capability grant JSON must be valid")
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

/// Content rendered inside the floating fix panel.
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
        let detail = value
            .get("detail")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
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
        let original = value
            .get("original")
            .and_then(JsonValue::as_str)?
            .to_owned();
        let replacement = value
            .get("replacement")
            .and_then(JsonValue::as_str)?
            .to_owned();
        let explanation = value
            .get("explanation")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .map_or_else(
                || Self::default_explanation(&original, &replacement),
                ToOwned::to_owned,
            );
        let detail = value
            .get("detail")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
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

/// Mode-tagged payload rendered by [`FixPanelView`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixPanelPayload {
    /// Per-issue suggestion card with Apply and Dismiss actions (ADR 0009).
    Suggestion(SuggestionContent),
    /// Fallback/review panel with Copy and Dismiss actions (ADR 0006).
    Fallback(FixPanelContent),
}

impl Default for FixPanelPayload {
    fn default() -> Self {
        Self::Fallback(FixPanelContent::default())
    }
}

impl FixPanelPayload {
    /// Returns `true` when displaying a per-issue suggestion card.
    pub const fn is_suggestion(&self) -> bool {
        matches!(self, Self::Suggestion(_))
    }

    /// Short heading displayed at the top of the panel.
    pub const fn title(&self) -> &'static str {
        match self {
            Self::Suggestion(_) => "Suggested fix",
            Self::Fallback(content) => content.reason.title(),
        }
    }

    /// Short status badge displayed next to the heading.
    pub const fn badge(&self) -> &'static str {
        match self {
            Self::Suggestion(_) => "Suggestion",
            Self::Fallback(content) => content.reason.badge(),
        }
    }

    /// Primary explanation shown beneath the heading.
    pub fn message(&self) -> String {
        match self {
            Self::Suggestion(suggestion) => suggestion.explanation.clone(),
            Self::Fallback(content) => content.reason.message(),
        }
    }

    /// Optional secondary detail line.
    pub fn detail(&self) -> Option<&str> {
        match self {
            Self::Suggestion(suggestion) => suggestion.detail.as_deref(),
            Self::Fallback(content) => content.detail.as_deref(),
        }
    }

    /// Encodes this payload for the NSH host channel.
    pub fn to_json(&self) -> JsonValue {
        match self {
            Self::Suggestion(suggestion) => suggestion.to_json(),
            Self::Fallback(content) => content.to_json(),
        }
    }

    /// Decodes either a `"kind": "suggestion"` payload or a legacy [`FixPanelContent`] payload.
    pub fn from_json(value: &JsonValue) -> Option<Self> {
        if value.get("kind").and_then(JsonValue::as_str) == Some("suggestion") {
            return SuggestionContent::from_json(value).map(Self::Suggestion);
        }
        FixPanelContent::from_json(value).map(Self::Fallback)
    }
}

fn suggestion_original_display(payload: &FixPanelPayload) -> String {
    match payload {
        FixPanelPayload::Suggestion(suggestion) if suggestion.original.is_empty() => {
            String::from("(none)")
        }
        FixPanelPayload::Suggestion(suggestion) => suggestion.original.clone(),
        FixPanelPayload::Fallback(_) => String::new(),
    }
}

fn suggestion_replacement_display(payload: &FixPanelPayload) -> String {
    match payload {
        FixPanelPayload::Suggestion(suggestion) if suggestion.replacement.is_empty() => {
            String::from("(delete)")
        }
        FixPanelPayload::Suggestion(suggestion) => suggestion.replacement.clone(),
        FixPanelPayload::Fallback(_) => String::new(),
    }
}

fn fallback_suggested_text(payload: &FixPanelPayload) -> String {
    match payload {
        FixPanelPayload::Fallback(content) => content.suggested_text.clone(),
        FixPanelPayload::Suggestion(_) => String::new(),
    }
}

/// Rust-only NSH component rendered inside the non-activating floating fix panel.
#[component]
pub fn FixPanelView() -> impl IntoElement {
    let state = signal(FixPanelPayload::default());
    on_host_event(FIX_PANEL_EVENT_SHOW, move |payload| {
        if let Some(next) = FixPanelPayload::from_json(payload) {
            state.set(next);
        }
    });

    render_fix_panel(state, host_post)
}

/// Renders the controlled [`FixPanelView`] backed by `state` and `on_post`
/// using [`DEFAULT_UI_FONT_SIZE`].
///
/// Invokes `on_post` with the same event names (`fix_panel.apply`, `fix_panel.copy`,
/// `fix_panel.dismiss`) and JSON payloads that [`FixPanelView`] posts to its host.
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
/// `fix_panel.dismiss`) and JSON payloads that [`FixPanelView`] posts to its host.
#[expect(
    clippy::too_many_lines,
    reason = "declarative NSH view tree extracted directly from FixPanelView"
)]
pub fn render_fix_panel_with_font_size(
    state: Signal<FixPanelPayload>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let dismiss_state = state;
    let apply_state = state;
    let copy_state = state;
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
        .child(
            view()
                .test_id("fix-panel-header")
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(move || state.get().title())
                        .text_size(move || px(type_scale(font_size).heading()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().popover_foreground),
                )
                .child(
                    view()
                        .rounded(px(6.0))
                        .bg(move || theme().secondary)
                        .px(px(8.0))
                        .py(px(2.0))
                        .child(
                            text(move || state.get().badge())
                                .text_size(move || px(type_scale(font_size).meta()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().secondary_foreground),
                        ),
                ),
        )
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .gap(px(2.0))
                .child(
                    text(move || state.get().message())
                        .text_size(move || px(type_scale(font_size).secondary()))
                        .text_color(move || theme().muted_foreground),
                )
                .child(when(
                    move || state.get().detail().is_some(),
                    move || {
                        text(move || state.get().detail().unwrap_or_default().to_owned())
                            .text_size(move || px(type_scale(font_size).meta()))
                            .text_color(move || theme().muted_foreground)
                    },
                )),
        )
        .child(
            view()
                .test_id("fix-panel-body")
                .flex_1()
                .min_h(px(48.0))
                .rounded(px(8.0))
                .border(px(1.0))
                .border_color(move || theme().border)
                .bg(move || theme().muted)
                .overflow_hidden()
                .child(
                    scroll()
                        .flex_1()
                        .p(px(10.0))
                        .child(when(
                            move || state.get().is_suggestion(),
                            move || {
                                view()
                                    .gap(px(8.0))
                                    .child(
                                        view()
                                            .test_id("fix-panel-original")
                                            .gap(px(2.0))
                                            .child(
                                                text("Original")
                                                    .text_size(move || {
                                                        px(type_scale(font_size).meta())
                                                    })
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(move || theme().muted_foreground),
                                            )
                                            .child(
                                                text(move || {
                                                    suggestion_original_display(&state.get())
                                                })
                                                .text_size(move || px(type_scale(font_size).body()))
                                                .text_color(move || theme().foreground),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .test_id("fix-panel-replacement")
                                            .gap(px(2.0))
                                            .child(
                                                text("Suggested")
                                                    .text_size(move || {
                                                        px(type_scale(font_size).meta())
                                                    })
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(move || theme().muted_foreground),
                                            )
                                            .child(
                                                text(move || {
                                                    suggestion_replacement_display(&state.get())
                                                })
                                                .text_size(move || px(type_scale(font_size).body()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(move || theme().foreground),
                                            ),
                                    )
                            },
                        ))
                        .child(when(
                            move || !state.get().is_suggestion(),
                            move || {
                                text(move || fallback_suggested_text(&state.get()))
                                    .text_size(move || px(type_scale(font_size).body()))
                                    .text_color(move || theme().foreground)
                            },
                        )),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(
                    text("Esc to close")
                        .flex_1()
                        .text_size(move || px(type_scale(font_size).meta()))
                        .text_color(move || theme().muted_foreground),
                )
                .child(panel_button(
                    font_size,
                    "Dismiss",
                    "Dismiss",
                    "Closes the panel without making changes",
                    "fix-panel-dismiss",
                    ButtonVariant::Secondary,
                    move || {
                        let payload = match dismiss_state.get() {
                            FixPanelPayload::Suggestion(suggestion) => suggestion.to_json(),
                            FixPanelPayload::Fallback(_) => JsonValue::Null,
                        };
                        on_post(FIX_PANEL_POST_DISMISS, payload);
                    },
                ))
                .child(when(
                    move || state.get().is_suggestion(),
                    move || {
                        panel_button(
                            font_size,
                            "Apply",
                            "Apply suggested fix",
                            "Applies the suggested fix in place and closes the panel",
                            "fix-panel-apply",
                            ButtonVariant::Primary,
                            move || {
                                if let FixPanelPayload::Suggestion(suggestion) = apply_state.get() {
                                    on_post(FIX_PANEL_POST_APPLY, suggestion.to_json());
                                }
                            },
                        )
                    },
                ))
                .child(when(
                    move || !state.get().is_suggestion(),
                    move || {
                        panel_button(
                            font_size,
                            "Copy",
                            "Copy suggested fix",
                            "Copies the suggested text to the clipboard and closes the panel",
                            "fix-panel-copy",
                            ButtonVariant::Primary,
                            move || {
                                if let FixPanelPayload::Fallback(content) = copy_state.get() {
                                    on_post(
                                        FIX_PANEL_POST_COPY,
                                        json!({ "text": content.suggested_text }),
                                    );
                                }
                            },
                        )
                    },
                )),
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonVariant {
    Primary,
    Secondary,
}

fn panel_button(
    font_size: Signal<f32>,
    title: &'static str,
    accessibility_label: &'static str,
    accessibility_hint: &'static str,
    test_id: &'static str,
    variant: ButtonVariant,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let primary = variant == ButtonVariant::Primary;
    button()
        .on_press(on_press)
        .accessibility_label(accessibility_label)
        .accessibility_hint(accessibility_hint)
        .test_id(test_id)
        .flex_row()
        .items_center()
        .justify_center()
        .h(move || px(type_scale(font_size).control_height()))
        .px(px(14.0))
        .rounded(move || Length::from(theme().radius))
        .border(px(1.0))
        .border_color(move || {
            if primary {
                theme().primary
            } else {
                theme().border
            }
        })
        .bg(move || {
            if primary {
                theme().primary
            } else {
                theme().secondary
            }
        })
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            text(title)
                .text_size(move || px(type_scale(font_size).secondary()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if primary {
                        theme().primary_foreground
                    } else {
                        theme().secondary_foreground
                    }
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::{
        FallbackReason, FixPanelContent, FixPanelPayload, MAX_PANEL_HEIGHT, MIN_PANEL_HEIGHT,
        SuggestionContent, estimate_panel_height, estimate_payload_height,
    };

    #[test]
    fn estimates_height_within_bounds() {
        let short = estimate_panel_height("Hello world", None);
        assert!(
            (short - MIN_PANEL_HEIGHT).abs() < f64::EPSILON,
            "expected short text clamped to MIN_PANEL_HEIGHT, got {short}"
        );

        let long_text = "word ".repeat(300);
        let long = estimate_panel_height(&long_text, Some("Guard detail"));
        assert!(
            (long - MAX_PANEL_HEIGHT).abs() < f64::EPSILON,
            "expected long text clamped to MAX_PANEL_HEIGHT, got {long}"
        );

        let short_suggestion = FixPanelPayload::Suggestion(SuggestionContent {
            paragraph_index: 0,
            span_index: 0,
            start_utf16: 0,
            end_utf16: 3,
            original: String::from("teh"),
            replacement: String::from("the"),
            explanation: SuggestionContent::default_explanation("teh", "the"),
            detail: None,
        });
        let short_suggestion_h = estimate_payload_height(&short_suggestion);
        assert!(
            (MIN_PANEL_HEIGHT..=MAX_PANEL_HEIGHT).contains(&short_suggestion_h),
            "expected short suggestion height within [{MIN_PANEL_HEIGHT}, {MAX_PANEL_HEIGHT}], got {short_suggestion_h}"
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
        assert!(
            (estimate_payload_height(&long_suggestion) - MAX_PANEL_HEIGHT).abs() < f64::EPSILON,
            "expected long suggestion clamped to MAX_PANEL_HEIGHT"
        );
    }

    #[test]
    fn round_trips_suggestion_and_legacy_fallback_payloads() {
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
        let encoded = suggestion.to_json();
        assert_eq!(
            FixPanelPayload::from_json(&encoded),
            Some(suggestion),
            "expected suggestion payload JSON round-trip"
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

        assert_eq!(
            SuggestionContent::default_explanation("", "the"),
            "Insert \"the\"."
        );
        assert_eq!(
            SuggestionContent::default_explanation("very", ""),
            "Remove \"very\"."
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
