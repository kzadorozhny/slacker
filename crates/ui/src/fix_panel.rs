//! Pure NSH view and payload types for the non-activating floating fix panel.

use nsh_base::{button, theme};
use nsh_core::{
    LiveRegion,
    access::Capabilities,
    prelude::{
        AccessibilityRole, Accessible, ComponentBuilder, FontWeight, Interactive, IntoElement,
        Length, ParentElement, Styled, component, host_post, on_host_event, px, scroll, signal,
        text, view, when,
    },
};
use serde_json::{Value as JsonValue, json};

/// Default panel width in `AppKit` points.
pub const PANEL_WIDTH: f64 = 420.0;
/// Minimum panel height in `AppKit` points.
pub const MIN_PANEL_HEIGHT: f64 = 156.0;
/// Maximum panel height in `AppKit` points.
pub const MAX_PANEL_HEIGHT: f64 = 320.0;

/// Estimated characters per wrapped line inside the suggested-text body.
const APPROX_CHARS_PER_LINE: usize = 54;
/// Vertical chrome (header, message, footer, padding, gaps) excluding body text.
const BASE_CHROME_HEIGHT: f64 = 112.0;
/// Vertical padding added when a secondary detail line is present.
const DETAIL_EXTRA_HEIGHT: f64 = 20.0;
/// Estimated line height of the body text in points.
const BODY_LINE_HEIGHT: f64 = 19.0;

/// Host-to-NSH event updating the displayed fallback/review payload.
pub const FIX_PANEL_EVENT_SHOW: &str = "fix_panel.show";
/// NSH-to-host post fired when the user presses Copy.
pub const FIX_PANEL_POST_COPY: &str = "fix_panel.copy";
/// NSH-to-host post fired when the user presses Dismiss.
pub const FIX_PANEL_POST_DISMISS: &str = "fix_panel.dismiss";

/// Estimates panel height in points from the suggested text and optional detail line.
pub fn estimate_panel_height(suggested_text: &str, detail: Option<&str>) -> f64 {
    let lines: usize = suggested_text
        .split('\n')
        .map(|line| {
            let chars = line.chars().count();
            chars.max(1).div_ceil(APPROX_CHARS_PER_LINE)
        })
        .sum::<usize>()
        .max(1);
    let lines_f = f64::from(u32::try_from(lines).unwrap_or(u32::MAX));
    let detail_height = if detail.is_some_and(|s| !s.is_empty()) {
        DETAIL_EXTRA_HEIGHT
    } else {
        0.0
    };
    let raw = BASE_CHROME_HEIGHT + detail_height + lines_f * BODY_LINE_HEIGHT;
    raw.clamp(MIN_PANEL_HEIGHT, MAX_PANEL_HEIGHT)
}

/// Builds least-privilege NSH host capabilities for [`FixPanelView`].
///
/// # Panics
///
/// Panics if the static capability grant JSON is rejected by `nsh_core`.
pub fn fix_panel_capabilities() -> Capabilities {
    let grants = json!({ "host": [FIX_PANEL_POST_COPY, FIX_PANEL_POST_DISMISS] });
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

/// Rust-only NSH component rendered inside the non-activating floating fix panel.
#[component]
pub fn FixPanelView() -> impl IntoElement {
    let state = signal(FixPanelContent::default());
    let content_for_event = state;
    on_host_event(FIX_PANEL_EVENT_SHOW, move |payload| {
        if let Some(next) = FixPanelContent::from_json(payload) {
            content_for_event.set(next);
        }
    });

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
                    text(move || state.get().reason.title())
                        .text_size(px(13.0))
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
                            text(move || state.get().reason.badge())
                                .text_size(px(11.0))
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
                    text(move || state.get().reason.message())
                        .text_size(px(12.0))
                        .text_color(move || theme().muted_foreground),
                )
                .child(when(
                    move || state.get().detail.is_some(),
                    move || {
                        text(move || state.get().detail.unwrap_or_default())
                            .text_size(px(11.0))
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
                    scroll().flex_1().p(px(10.0)).child(
                        text(move || state.get().suggested_text)
                            .text_size(px(13.0))
                            .text_color(move || theme().foreground),
                    ),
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
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground),
                )
                .child(panel_button(
                    "Dismiss",
                    "Dismiss",
                    "Closes the fix panel without copying",
                    "fix-panel-dismiss",
                    ButtonVariant::Secondary,
                    || host_post(FIX_PANEL_POST_DISMISS, JsonValue::Null),
                ))
                .child(panel_button(
                    "Copy",
                    "Copy suggested fix",
                    "Copies the suggested text to the clipboard and closes the panel",
                    "fix-panel-copy",
                    ButtonVariant::Primary,
                    move || {
                        let suggested = copy_state.get().suggested_text;
                        host_post(FIX_PANEL_POST_COPY, json!({ "text": suggested }));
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
        .h(px(28.0))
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
                .text_size(px(12.0))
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
        FallbackReason, FixPanelContent, MAX_PANEL_HEIGHT, MIN_PANEL_HEIGHT, estimate_panel_height,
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
