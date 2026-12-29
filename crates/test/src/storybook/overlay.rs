//! Interactive Storybook preview component for Slacker's click-through active-editor
//! underline overlay and anchored suggestion popup (ADR 0009).
//!
//! Renders a simulated target text field (plain or rich draft with inline mentions,
//! attachments, wrapped lines, and clipped scroll area) with coral-red underline bars
//! sourced from `slacker_ui` tokens and no floating field badge or button. Hovering
//! or clicking an underline opens the real [`slacker_ui::render_fix_panel`] anchored
//! above or flipped below the span via [`slacker_ui::position_popup_top_down`].

use std::collections::HashMap;

use nsh_base::{button, theme};
use nsh_core::{
    MouseEvent,
    color::rgba,
    element::Signal,
    geometry::{Bounds, Point, Points},
    prelude::{
        AccessibilityRole, Accessible, ComponentBuilder, Element, ElementRef, FontWeight,
        Interactive, IntoElement, Memo, ParentElement, ScrollEvent, Scrollable, Styled, WheelEvent,
        computed, dynamic, effect, element_ref, px, scroll, signal, stored, text, view,
        watch_scroll, when,
    },
};
use serde_json::Value as JsonValue;
use slacker_ui::{
    DEFAULT_UI_FONT_SIZE, FIX_PANEL_POST_APPLY, FIX_PANEL_POST_DISMISS, FixPanelPayload,
    INSERTION_INDICATOR_WIDTH, MIN_PANEL_HEIGHT, MIN_PANEL_WIDTH, OverlayRect, POPUP_SCREEN_MARGIN,
    PanelPlacement, PopupPlacement, SuggestionContent, UNDERLINE_CORNER_RADIUS, UNDERLINE_HEIGHT,
    UNDERLINE_RGBA_HEX, UiTypeScale, UnderlineSpanKind, estimate_payload_size,
    position_popup_top_down, render_fix_panel_with_placement,
};

/// Default preview viewport width in points for active-editor overlay fixtures.
pub const OVERLAY_PREVIEW_WIDTH: u16 = 620;
/// Default preview viewport height in points for active-editor overlay fixtures.
pub const OVERLAY_PREVIEW_HEIGHT: u16 = 440;

/// Simulated app window chrome height in points (sits outside the target text field).
const CHROME_HEIGHT_PT: f64 = 32.0;
/// Outer vertical padding around the simulated editor canvas in points.
const CANVAS_PAD_Y_PT: f64 = 12.0;
/// Outer horizontal padding around the simulated target text field in points.
const FIELD_PAD_X_PT: f32 = 16.0;
/// Border width around the simulated target text field in points.
const FIELD_BORDER_PT: f64 = 1.0;
/// Inner scroll padding inside the simulated target text field in points.
const FIELD_SCROLL_PAD_PT: f64 = 12.0;
/// Vertical gap between lines inside the simulated target text field in points.
const FIELD_LINE_GAP_PT: f64 = 6.0;
/// Estimated width in points for a fallback range span anchor before layout measurement.
const FALLBACK_RANGE_SPAN_WIDTH_PT: f64 = 32.0;
/// Minimum change in points required before updating measured layout geometry.
const LAYOUT_EPSILON_PT: f64 = 0.01;
/// Minimum visible width and height in points required for a clipped underline
/// span inside `overlay-field-scroll` to anchor a popup (matching the live
/// overlay's `2.0pt` sliver threshold).
const MIN_VISIBLE_SPAN_PT: f64 = 2.0;

fn type_scale(font_size: Signal<f32>) -> UiTypeScale {
    UiTypeScale::new(font_size.get())
}

fn finite_font_size(font_size: f32) -> f32 {
    if font_size.is_finite() {
        font_size
    } else {
        DEFAULT_UI_FONT_SIZE
    }
}

fn font_scale_factor(font_size: f32) -> f32 {
    (finite_font_size(font_size) / DEFAULT_UI_FONT_SIZE).max(1.0)
}

fn chrome_bar_height(scale: UiTypeScale) -> f32 {
    let scaled = scale.secondary() * 2.0;
    if scaled.is_finite() {
        scaled.max(pt_f32(CHROME_HEIGHT_PT))
    } else {
        pt_f32(CHROME_HEIGHT_PT)
    }
}

fn scaled_field_height(visible_field_height: u16, font_size: f32) -> f32 {
    (f32::from(visible_field_height) * font_scale_factor(font_size)).round()
}

fn run_line_height(scale: UiTypeScale) -> f32 {
    (scale.body() * 1.25).ceil()
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "finite UI point measurements fit cleanly in f32 for NSH layout"
)]
const fn pt_f32(value: f64) -> f32 {
    value as f32
}

/// Simulated draft kind rendered inside the target text field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftSurfaceKind {
    /// Native plain-text input without embedded nodes.
    Plain,
    /// Rich-text composer supporting inline mention and attachment chips.
    Rich,
}

/// Inline content run inside one line of the simulated target text field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldRun {
    /// Plain text run with no suggestion underline.
    Text(&'static str),
    /// Flagged text run rendered above a coral-red underline bar.
    Underlined {
        /// Text slice displayed above the underline.
        text: &'static str,
        /// Index matching [`OverlaySuggestion::content`]'s `span_index`.
        span_index: usize,
    },
    /// Synthetic zero-length insertion indicator centered under a caret gap.
    Insertion {
        /// Index matching [`OverlaySuggestion::content`]'s `span_index`.
        span_index: usize,
    },
    /// Non-editable inline rich-draft mention chip (for example `@alice`).
    Mention(&'static str),
    /// Non-editable inline rich-draft attachment chip (`U+FFFC`).
    Attachment(&'static str),
}

/// One logical line inside the simulated target text field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldLine {
    /// Inline runs rendered left-to-right on this line (soft-wraps as needed).
    pub runs: Vec<FieldRun>,
}

/// Suggestion paired with an underline bar in an [`OverlayPreviewFixture`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlaySuggestion {
    /// Payload passed to [`slacker_ui::render_fix_panel`].
    pub content: SuggestionContent,
    /// Range underline or zero-length insertion marker.
    pub kind: UnderlineSpanKind,
    /// Horizontal anchor offset (in whole points) within the preview viewport.
    pub anchor_x: u16,
    /// Accessible name assigned to the interactive underline control.
    pub issue_label: &'static str,
}

/// Initial popup visibility state for an [`OverlayPreviewFixture`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayPopupState {
    /// No popup open initially; hovering or clicking an underline opens it.
    Closed,
    /// Popup initially open for the specified `span_index`.
    Open(usize),
    /// Popup explicitly dismissed; underlines remain visible.
    Dismissed,
}

/// Complete, pure description of one active-editor overlay preview fixture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayPreviewFixture {
    /// Simulated external app title shown in the minimal window chrome bar.
    pub app_title: &'static str,
    /// Simulated plain or rich draft kind.
    pub draft_kind: DraftSurfaceKind,
    /// Lines rendered inside the simulated target text field.
    pub lines: Vec<FieldLine>,
    /// Visible height of the scrollable field box in points (clips overflow lines).
    pub visible_field_height: u16,
    /// Places the simulated field near the top edge so popups flip below.
    pub anchor_near_top: bool,
    /// Interactive suggestion spans matching underline runs in `lines`.
    pub suggestions: Vec<OverlaySuggestion>,
    /// Initial popup visibility when the fixture is selected.
    pub initial_popup: OverlayPopupState,
}

impl OverlayPreviewFixture {
    /// Returns the suggestion matching `span_index`, if present.
    pub fn suggestion(&self, span_index: usize) -> Option<&OverlaySuggestion> {
        self.suggestions
            .iter()
            .find(|item| item.content.span_index == span_index)
    }

    /// Returns the 0-based line index containing `span_index`, defaulting to `0`.
    fn span_line_index(&self, span_index: usize) -> usize {
        self.lines
            .iter()
            .position(|line| {
                line.runs.iter().any(|run| match run {
                    FieldRun::Underlined {
                        span_index: idx, ..
                    }
                    | FieldRun::Insertion { span_index: idx } => *idx == span_index,
                    FieldRun::Text(_) | FieldRun::Mention(_) | FieldRun::Attachment(_) => false,
                })
            })
            .unwrap_or(0)
    }

    /// Estimates the underlined span's rectangle in top-down preview viewport coordinates
    /// for `font_size` (used before CoreText layout measurement and in pure unit tests).
    pub fn estimated_span_anchor(
        &self,
        suggestion: &OverlaySuggestion,
        font_size: f32,
    ) -> OverlayRect {
        let safe_font_size = finite_font_size(font_size);
        let scale = UiTypeScale::new(safe_font_size);
        let chrome_height = f64::from(chrome_bar_height(scale));
        let field_height = f64::from(scaled_field_height(
            self.visible_field_height,
            safe_font_size,
        ));
        let field_top = if self.anchor_near_top {
            chrome_height + CANVAS_PAD_Y_PT
        } else {
            f64::from(OVERLAY_PREVIEW_HEIGHT) - CANVAS_PAD_Y_PT - field_height
        };
        let span_height = f64::from(run_line_height(scale)) + UNDERLINE_HEIGHT;
        let line_idx = self.span_line_index(suggestion.content.span_index);
        let line_idx_f64 = f64::from(u32::try_from(line_idx).unwrap_or(u32::MAX));
        let span_y = field_top
            + FIELD_BORDER_PT
            + FIELD_SCROLL_PAD_PT
            + line_idx_f64 * (span_height + FIELD_LINE_GAP_PT);
        let span_width = match suggestion.kind {
            UnderlineSpanKind::Range => FALLBACK_RANGE_SPAN_WIDTH_PT,
            UnderlineSpanKind::Insertion => INSERTION_INDICATOR_WIDTH,
        };
        OverlayRect::new(
            f64::from(suggestion.anchor_x),
            span_y,
            span_width,
            span_height,
        )
    }

    /// Computes popup frame and placement (`Below` or `Above`) at the default UI font size
    /// using the shared [`position_popup_top_down`] algorithm from `slacker_ui`.
    pub fn compute_popup_layout(
        &self,
        suggestion: &OverlaySuggestion,
    ) -> (OverlayRect, PopupPlacement) {
        self.compute_popup_layout_for_font_size(suggestion, DEFAULT_UI_FONT_SIZE)
    }

    /// Computes popup frame and placement (`Below` or `Above`) scaled for `font_size`
    /// using the shared [`position_popup_top_down`] algorithm from `slacker_ui`.
    pub fn compute_popup_layout_for_font_size(
        &self,
        suggestion: &OverlaySuggestion,
        font_size: f32,
    ) -> (OverlayRect, PopupPlacement) {
        let chrome_height = f64::from(chrome_bar_height(UiTypeScale::new(font_size)));
        let canvas_viewport = OverlayRect::new(
            0.0,
            chrome_height,
            f64::from(OVERLAY_PREVIEW_WIDTH),
            (f64::from(OVERLAY_PREVIEW_HEIGHT) - chrome_height).max(0.0),
        );
        let anchor = self.estimated_span_anchor(suggestion, font_size);
        self.compute_popup_layout_for_anchor(suggestion, font_size, anchor, canvas_viewport)
    }

    /// Computes popup frame and placement (`Below` or `Above`) for an explicit `anchor`
    /// span rect and `canvas_viewport` in top-down preview viewport coordinates.
    pub fn compute_popup_layout_for_anchor(
        &self,
        suggestion: &OverlaySuggestion,
        font_size: f32,
        anchor: OverlayRect,
        canvas_viewport: OverlayRect,
    ) -> (OverlayRect, PopupPlacement) {
        let payload = FixPanelPayload::Suggestion(suggestion.content.clone());
        let (base_width, base_height) = estimate_payload_size(&payload);
        let scale = f64::from(font_scale_factor(font_size));
        let max_popup_width = (canvas_viewport.width - POPUP_SCREEN_MARGIN * 2.0).max(0.0);
        let width = (base_width * scale).round().min(max_popup_width);
        let height = (base_height * scale).round();
        position_popup_top_down(anchor, (width, height), canvas_viewport)
    }
}

/// Pure interactive state backing [`render_overlay_preview`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayPreviewState {
    fixture: OverlayPreviewFixture,
    hovered_span: Option<usize>,
    active_span: Option<usize>,
    dismissed: bool,
}

impl OverlayPreviewState {
    /// Creates a preview state initialized from `fixture`.
    pub fn new(fixture: OverlayPreviewFixture) -> Self {
        let (active_span, dismissed) = match fixture.initial_popup {
            OverlayPopupState::Closed => (None, false),
            OverlayPopupState::Open(span_index) => {
                let valid = fixture.suggestion(span_index).is_some();
                (valid.then_some(span_index), false)
            }
            OverlayPopupState::Dismissed => (None, true),
        };
        Self {
            fixture,
            hovered_span: None,
            active_span,
            dismissed,
        }
    }

    /// Returns the active fixture definition.
    pub const fn fixture(&self) -> &OverlayPreviewFixture {
        &self.fixture
    }

    /// Returns the currently hovered `span_index`, if any.
    pub const fn hovered_span(&self) -> Option<usize> {
        self.hovered_span
    }

    /// Returns the `span_index` whose suggestion popup is currently open, if any.
    pub const fn active_span(&self) -> Option<usize> {
        self.active_span
    }

    /// Returns `true` when an anchored suggestion popup is visible.
    pub const fn is_popup_open(&self) -> bool {
        self.active_span.is_some()
    }

    /// Returns `true` when the user dismissed the popup (underlines stay visible).
    pub const fn is_dismissed(&self) -> bool {
        self.dismissed
    }

    /// Returns the active [`OverlaySuggestion`], if a popup is open.
    pub fn active_suggestion(&self) -> Option<&OverlaySuggestion> {
        self.active_span
            .and_then(|span_index| self.fixture.suggestion(span_index))
    }

    /// Handles pointer enter on an underline bar, opening its suggestion popup.
    pub fn on_hover_enter(&mut self, span_index: usize) {
        if self.fixture.suggestion(span_index).is_none() {
            return;
        }
        self.hovered_span = Some(span_index);
        self.active_span = Some(span_index);
        self.dismissed = false;
    }

    /// Handles pointer leave on an underline bar.
    ///
    /// Keeps `active_span` open so the user can move the pointer into the popup
    /// and press Apply or Dismiss.
    pub fn on_hover_leave(&mut self, span_index: usize) {
        if self.hovered_span == Some(span_index) {
            self.hovered_span = None;
        }
    }

    /// Handles click/press on an underline bar, selecting and opening its popup.
    pub fn on_click_underline(&mut self, span_index: usize) {
        if self.fixture.suggestion(span_index).is_none() {
            return;
        }
        self.hovered_span = Some(span_index);
        self.active_span = Some(span_index);
        self.dismissed = false;
    }

    /// Dismisses the open popup while leaving all underlines visible.
    pub fn dismiss_popup(&mut self) {
        self.active_span = None;
        self.dismissed = true;
    }

    /// Closes the popup after Apply succeeds without marking it as dismissed.
    pub fn apply_active(&mut self) {
        self.active_span = None;
        self.dismissed = false;
    }

    /// Hides any open suggestion popup and clears hover highlight when the target
    /// text field scrolls, keeping underlines visible without marking the popup dismissed.
    ///
    /// Returns `true` when an open popup or hover highlight was cleared.
    pub fn on_field_scroll(&mut self) -> bool {
        if self.active_span.is_none() && self.hovered_span.is_none() {
            return false;
        }
        self.active_span = None;
        self.hovered_span = None;
        self.dismissed = false;
        true
    }

    /// Returns the popup frame and placement (`Below` or `Above`) for the open suggestion
    /// at the default UI font size.
    pub fn active_popup_layout(&self) -> Option<(OverlayRect, PopupPlacement)> {
        self.active_popup_layout_for_font_size(DEFAULT_UI_FONT_SIZE)
    }

    /// Returns the popup frame and placement (`Below` or `Above`) for the open suggestion
    /// scaled for `font_size`.
    pub fn active_popup_layout_for_font_size(
        &self,
        font_size: f32,
    ) -> Option<(OverlayRect, PopupPlacement)> {
        self.active_suggestion().map(|suggestion| {
            self.fixture
                .compute_popup_layout_for_font_size(suggestion, font_size)
        })
    }
}

/// Catalog metadata paired with one [`OverlayPreviewFixture`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayFixtureSpec {
    /// Unique stable fixture slug.
    pub id: &'static str,
    /// Short label shown in the Storybook sidebar.
    pub label: &'static str,
    /// Brief description of what this fixture demonstrates.
    pub subtitle: &'static str,
    /// Whether the simulated target field scrolls vertically.
    pub scrolls: bool,
    /// Concrete preview fixture data.
    pub fixture: OverlayPreviewFixture,
}

fn suggestion_replace(span_index: usize, anchor_x: u16) -> OverlaySuggestion {
    OverlaySuggestion {
        content: SuggestionContent {
            paragraph_index: 0,
            span_index,
            start_utf16: 12,
            end_utf16: 15,
            original: String::from("teh"),
            replacement: String::from("the"),
            explanation: SuggestionContent::default_explanation("teh", "the"),
            detail: Some(String::from("Spelling error in line 1.")),
        },
        kind: UnderlineSpanKind::Range,
        anchor_x,
        issue_label: "Issue: replace teh with the",
    }
}

fn suggestion_insert(span_index: usize, anchor_x: u16) -> OverlaySuggestion {
    OverlaySuggestion {
        content: SuggestionContent {
            paragraph_index: 0,
            span_index,
            start_utf16: 8,
            end_utf16: 8,
            original: String::new(),
            replacement: String::from("very"),
            explanation: SuggestionContent::default_explanation("", "very"),
            detail: Some(String::from("Insertion marker at word boundary.")),
        },
        kind: UnderlineSpanKind::Insertion,
        anchor_x,
        issue_label: "Issue: insert very",
    }
}

fn suggestion_delete(span_index: usize, anchor_x: u16) -> OverlaySuggestion {
    OverlaySuggestion {
        content: SuggestionContent {
            paragraph_index: 1,
            span_index,
            start_utf16: 18,
            end_utf16: 23,
            original: String::from("extra"),
            replacement: String::new(),
            explanation: SuggestionContent::default_explanation("extra", ""),
            detail: None,
        },
        kind: UnderlineSpanKind::Range,
        anchor_x,
        issue_label: "Issue: remove extra",
    }
}

fn suggestion_receive(span_index: usize, anchor_x: u16) -> OverlaySuggestion {
    OverlaySuggestion {
        content: SuggestionContent {
            paragraph_index: 0,
            span_index,
            start_utf16: 9,
            end_utf16: 16,
            original: String::from("recieve"),
            replacement: String::from("receive"),
            explanation: SuggestionContent::default_explanation("recieve", "receive"),
            detail: Some(String::from("Spelling error in line 1.")),
        },
        kind: UnderlineSpanKind::Range,
        anchor_x,
        issue_label: "Issue: replace recieve with receive",
    }
}

/// Returns all active-editor overlay preview fixture specs in catalog order.
#[expect(
    clippy::too_many_lines,
    reason = "declarative fixture catalog defining all overlay states in one place"
)]
pub fn overlay_fixture_specs() -> Vec<OverlayFixtureSpec> {
    vec![
        OverlayFixtureSpec {
            id: "overlay-no-issues",
            label: "No issues",
            subtitle: "Clean plain text field with zero underlines and no floating badge",
            scrolls: false,
            fixture: OverlayPreviewFixture {
                app_title: "Notes — Draft",
                draft_kind: DraftSurfaceKind::Plain,
                lines: vec![FieldLine {
                    runs: vec![FieldRun::Text(
                        "Everything looks clear and ready to send today.",
                    )],
                }],
                visible_field_height: 76,
                anchor_near_top: false,
                suggestions: Vec::new(),
                initial_popup: OverlayPopupState::Closed,
            },
        },
        OverlayFixtureSpec {
            id: "overlay-single-underline",
            label: "Single underline",
            subtitle: "Coral-red underline below span; hover or click to open popup",
            scrolls: false,
            fixture: OverlayPreviewFixture {
                app_title: "Notes — Draft",
                draft_kind: DraftSurfaceKind::Plain,
                lines: vec![FieldLine {
                    runs: vec![
                        FieldRun::Text("Please review "),
                        FieldRun::Underlined {
                            text: "teh",
                            span_index: 0,
                        },
                        FieldRun::Text(" updated release notes before Friday."),
                    ],
                }],
                visible_field_height: 76,
                anchor_near_top: false,
                suggestions: vec![suggestion_replace(0, 96)],
                initial_popup: OverlayPopupState::Closed,
            },
        },
        OverlayFixtureSpec {
            id: "overlay-multiple-underlines",
            label: "Multiple underlines",
            subtitle: "Wrapped multi-line draft with replacement, insertion, and deletion spans",
            scrolls: false,
            fixture: OverlayPreviewFixture {
                app_title: "Notes — Quarterly Update",
                draft_kind: DraftSurfaceKind::Plain,
                lines: vec![
                    FieldLine {
                        runs: vec![
                            FieldRun::Text("Did you "),
                            FieldRun::Underlined {
                                text: "recieve",
                                span_index: 0,
                            },
                            FieldRun::Text(" the "),
                            FieldRun::Insertion { span_index: 1 },
                            FieldRun::Text(" helpful summary covering the rollout plan?"),
                        ],
                    },
                    FieldLine {
                        runs: vec![
                            FieldRun::Text("I removed one "),
                            FieldRun::Underlined {
                                text: "extra",
                                span_index: 2,
                            },
                            FieldRun::Text(" paragraph so the message stays focused."),
                        ],
                    },
                ],
                visible_field_height: 92,
                anchor_near_top: false,
                suggestions: vec![
                    suggestion_receive(0, 56),
                    suggestion_insert(1, 132),
                    suggestion_delete(2, 108),
                ],
                initial_popup: OverlayPopupState::Closed,
            },
        },
        OverlayFixtureSpec {
            id: "overlay-popup-replace",
            label: "Popup: Replace",
            subtitle: "Anchored FixPanelView suggestion popup above replacement underline",
            scrolls: false,
            fixture: OverlayPreviewFixture {
                app_title: "Notes — Draft",
                draft_kind: DraftSurfaceKind::Plain,
                lines: vec![FieldLine {
                    runs: vec![
                        FieldRun::Text("Please review "),
                        FieldRun::Underlined {
                            text: "teh",
                            span_index: 0,
                        },
                        FieldRun::Text(" updated release notes before Friday."),
                    ],
                }],
                visible_field_height: 76,
                anchor_near_top: false,
                suggestions: vec![suggestion_replace(0, 96)],
                initial_popup: OverlayPopupState::Open(0),
            },
        },
        OverlayFixtureSpec {
            id: "overlay-popup-insert",
            label: "Popup: Insert",
            subtitle: "Anchored insertion popup above synthetic 6 pt indicator bar",
            scrolls: false,
            fixture: OverlayPreviewFixture {
                app_title: "Notes — Draft",
                draft_kind: DraftSurfaceKind::Plain,
                lines: vec![FieldLine {
                    runs: vec![
                        FieldRun::Text("This is a "),
                        FieldRun::Insertion { span_index: 0 },
                        FieldRun::Text(" clear explanation of the change."),
                    ],
                }],
                visible_field_height: 76,
                anchor_near_top: false,
                suggestions: vec![suggestion_insert(0, 74)],
                initial_popup: OverlayPopupState::Open(0),
            },
        },
        OverlayFixtureSpec {
            id: "overlay-popup-delete",
            label: "Popup: Delete",
            subtitle: "Anchored deletion popup above underlined span",
            scrolls: false,
            fixture: OverlayPreviewFixture {
                app_title: "Notes — Draft",
                draft_kind: DraftSurfaceKind::Plain,
                lines: vec![FieldLine {
                    runs: vec![
                        FieldRun::Text("Remove the "),
                        FieldRun::Underlined {
                            text: "extra",
                            span_index: 0,
                        },
                        FieldRun::Text(" word from this sentence."),
                    ],
                }],
                visible_field_height: 76,
                anchor_near_top: false,
                suggestions: vec![suggestion_delete(0, 88)],
                initial_popup: OverlayPopupState::Open(0),
            },
        },
        OverlayFixtureSpec {
            id: "overlay-popup-flipped-below",
            label: "Popup: Flipped below",
            subtitle: "Field near top edge flips FixPanelView below the underlined span",
            scrolls: false,
            fixture: OverlayPreviewFixture {
                app_title: "Slack — #engineering",
                draft_kind: DraftSurfaceKind::Plain,
                lines: vec![FieldLine {
                    runs: vec![
                        FieldRun::Text("Shipping "),
                        FieldRun::Underlined {
                            text: "teh",
                            span_index: 0,
                        },
                        FieldRun::Text(" overlay fix right after checks pass."),
                    ],
                }],
                visible_field_height: 72,
                anchor_near_top: true,
                suggestions: vec![suggestion_replace(0, 96)],
                initial_popup: OverlayPopupState::Open(0),
            },
        },
        OverlayFixtureSpec {
            id: "overlay-rich-draft",
            label: "Rich draft (mentions & clip)",
            subtitle: "Mentions, attachment chip, wrapped lines, and clipped visible frame",
            scrolls: true,
            fixture: OverlayPreviewFixture {
                app_title: "Slack — #design-review",
                draft_kind: DraftSurfaceKind::Rich,
                lines: vec![
                    FieldLine {
                        runs: vec![
                            FieldRun::Text("Hi "),
                            FieldRun::Mention("@alice"),
                            FieldRun::Text(", please check "),
                            FieldRun::Underlined {
                                text: "teh",
                                span_index: 0,
                            },
                            FieldRun::Text(" spec attached here: "),
                            FieldRun::Attachment("overlay-spec.pdf"),
                        ],
                    },
                    FieldLine {
                        runs: vec![
                            FieldRun::Text("Notice underlines stay strictly inside the clipped "),
                            FieldRun::Text("visible frame and never touch mentions."),
                        ],
                    },
                    FieldLine {
                        runs: vec![
                            FieldRun::Text("Did you "),
                            FieldRun::Underlined {
                                text: "recieve",
                                span_index: 1,
                            },
                            FieldRun::Text(" the follow-up notes from yesterday?"),
                        ],
                    },
                    FieldLine {
                        runs: vec![FieldRun::Text(
                            "Line 4 scrolls inside the visible frame without spilling outside.",
                        )],
                    },
                    FieldLine {
                        runs: vec![FieldRun::Text(
                            "Line 5 confirms clipped scrolling keeps layout bounds clean.",
                        )],
                    },
                ],
                visible_field_height: 92,
                anchor_near_top: false,
                suggestions: vec![suggestion_replace(0, 176), suggestion_receive(1, 64)],
                initial_popup: OverlayPopupState::Closed,
            },
        },
        OverlayFixtureSpec {
            id: "overlay-dismissed",
            label: "Dismissed / hidden",
            subtitle: "Popup dismissed while click-through underlines stay visible",
            scrolls: false,
            fixture: OverlayPreviewFixture {
                app_title: "Notes — Draft",
                draft_kind: DraftSurfaceKind::Plain,
                lines: vec![FieldLine {
                    runs: vec![
                        FieldRun::Text("Please review "),
                        FieldRun::Underlined {
                            text: "teh",
                            span_index: 0,
                        },
                        FieldRun::Text(" updated release notes before Friday."),
                    ],
                }],
                visible_field_height: 76,
                anchor_near_top: false,
                suggestions: vec![suggestion_replace(0, 96)],
                initial_popup: OverlayPopupState::Dismissed,
            },
        },
    ]
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum MeasuredSpanAnchor {
    /// Layout measurements are not yet available for this span.
    Unmeasured,
    /// Span is measured and visible (possibly clipped) inside `overlay-field-scroll`.
    Visible(OverlayRect),
    /// Span is measured, but scrolled outside `overlay-field-scroll`'s visible viewport.
    ScrolledOutOfView,
}

#[derive(Debug, Default, Clone, PartialEq)]
struct MeasuredOverlayGeometry {
    canvas: Option<OverlayRect>,
    field_wrapper_origin: Option<(f64, f64)>,
    field_origin: Option<(f64, f64)>,
    scroll_bounds: Option<OverlayRect>,
    scroll_offset: (f64, f64),
    col_origin: Option<(f64, f64)>,
    row_origins: HashMap<usize, (f64, f64)>,
    span_bounds: HashMap<usize, (usize, OverlayRect)>,
}

impl MeasuredOverlayGeometry {
    fn reset_for_fixture_change(&mut self) {
        self.scroll_bounds = None;
        self.scroll_offset = (0.0, 0.0);
        self.col_origin = None;
        self.row_origins.clear();
        self.span_bounds.clear();
    }

    fn canvas_viewport(&self, font_size: f32) -> OverlayRect {
        self.canvas.unwrap_or_else(|| {
            let chrome_height = f64::from(chrome_bar_height(UiTypeScale::new(font_size)));
            OverlayRect::new(
                0.0,
                chrome_height,
                f64::from(OVERLAY_PREVIEW_WIDTH),
                (f64::from(OVERLAY_PREVIEW_HEIGHT) - chrome_height).max(0.0),
            )
        })
    }

    fn scroll_viewport_rect(&self) -> Option<OverlayRect> {
        let canvas = self.canvas?;
        let (wx, wy) = self.field_wrapper_origin?;
        let (fx, fy) = self.field_origin?;
        let scroll = self.scroll_bounds?;
        OverlayRect::from_bounds(
            canvas.x + wx + fx + scroll.x,
            canvas.y + wy + fy + scroll.y,
            scroll.width,
            scroll.height,
        )
    }

    fn measured_span_anchor(&self, span_index: usize) -> MeasuredSpanAnchor {
        let Some(scroll_viewport) = self.scroll_viewport_rect() else {
            return MeasuredSpanAnchor::Unmeasured;
        };
        let Some((cx, cy)) = self.col_origin else {
            return MeasuredSpanAnchor::Unmeasured;
        };
        let Some(&(line_idx, span)) = self.span_bounds.get(&span_index) else {
            return MeasuredSpanAnchor::Unmeasured;
        };
        let Some(&(rx, ry)) = self.row_origins.get(&line_idx) else {
            return MeasuredSpanAnchor::Unmeasured;
        };
        let (scroll_x, scroll_y) = self.scroll_offset;
        let raw = OverlayRect::new(
            scroll_viewport.x - scroll_x + cx + rx + span.x,
            scroll_viewport.y - scroll_y + cy + ry + span.y,
            span.width,
            span.height,
        );
        match raw.intersect(scroll_viewport) {
            Some(clipped)
                if clipped.width >= MIN_VISIBLE_SPAN_PT
                    && clipped.height >= MIN_VISIBLE_SPAN_PT =>
            {
                MeasuredSpanAnchor::Visible(clipped)
            }
            _ => MeasuredSpanAnchor::ScrolledOutOfView,
        }
    }
}

fn bounds_origin(bounds: &Bounds<Points>) -> (f64, f64) {
    (f64::from(bounds.origin.x.0), f64::from(bounds.origin.y.0))
}

fn overlay_rect_from_bounds(bounds: &Bounds<Points>) -> OverlayRect {
    OverlayRect::new(
        f64::from(bounds.origin.x.0),
        f64::from(bounds.origin.y.0),
        f64::from(bounds.size.width.0),
        f64::from(bounds.size.height.0),
    )
}

fn origin_changed(prev: Option<(f64, f64)>, next: (f64, f64)) -> bool {
    match prev {
        Some((px, py)) => {
            (px - next.0).abs() > LAYOUT_EPSILON_PT || (py - next.1).abs() > LAYOUT_EPSILON_PT
        }
        None => true,
    }
}

fn rect_changed(prev: Option<OverlayRect>, next: OverlayRect) -> bool {
    match prev {
        Some(p) => {
            (p.x - next.x).abs() > LAYOUT_EPSILON_PT
                || (p.y - next.y).abs() > LAYOUT_EPSILON_PT
                || (p.width - next.width).abs() > LAYOUT_EPSILON_PT
                || (p.height - next.height).abs() > LAYOUT_EPSILON_PT
        }
        None => true,
    }
}

fn record_rect(
    geometry: Signal<MeasuredOverlayGeometry>,
    slot: fn(&mut MeasuredOverlayGeometry) -> &mut Option<OverlayRect>,
    read: fn(&MeasuredOverlayGeometry) -> Option<OverlayRect>,
    bounds: &Bounds<Points>,
) {
    let next = overlay_rect_from_bounds(bounds);
    if geometry.with_untracked(|g| rect_changed(read(g), next)) {
        geometry.update(|g| *slot(g) = Some(next));
    }
}

fn record_scroll_offset(geometry: Signal<MeasuredOverlayGeometry>, event: &ScrollEvent) {
    let next = (f64::from(event.offset.x.0), f64::from(event.offset.y.0));
    if !next.0.is_finite() || !next.1.is_finite() {
        return;
    }
    if geometry.with_untracked(|g| origin_changed(Some(g.scroll_offset), next)) {
        geometry.update(|g| g.scroll_offset = next);
    }
}

fn hide_popup_on_scroll(state: Signal<OverlayPreviewState>) {
    if state.with_untracked(|s| s.is_popup_open() || s.hovered_span().is_some()) {
        state.update(|s| {
            s.on_field_scroll();
        });
    }
}

fn record_origin(
    geometry: Signal<MeasuredOverlayGeometry>,
    slot: fn(&mut MeasuredOverlayGeometry) -> &mut Option<(f64, f64)>,
    read: fn(&MeasuredOverlayGeometry) -> Option<(f64, f64)>,
    bounds: &Bounds<Points>,
) {
    let next = bounds_origin(bounds);
    if geometry.with_untracked(|g| origin_changed(read(g), next)) {
        geometry.update(|g| *slot(g) = Some(next));
    }
}

fn record_row_origin(
    geometry: Signal<MeasuredOverlayGeometry>,
    line_idx: usize,
    bounds: &Bounds<Points>,
) {
    let next = bounds_origin(bounds);
    if geometry.with_untracked(|g| origin_changed(g.row_origins.get(&line_idx).copied(), next)) {
        geometry.update(|g| {
            g.row_origins.insert(line_idx, next);
        });
    }
}

fn record_span_bounds(
    geometry: Signal<MeasuredOverlayGeometry>,
    span_index: usize,
    line_idx: usize,
    bounds: &Bounds<Points>,
) {
    let next = overlay_rect_from_bounds(bounds);
    let needs_update = geometry.with_untracked(|g| match g.span_bounds.get(&span_index) {
        Some(&(prev_line, prev_rect)) => {
            prev_line != line_idx || rect_changed(Some(prev_rect), next)
        }
        None => true,
    });
    if needs_update {
        geometry.update(|g| {
            g.span_bounds.insert(span_index, (line_idx, next));
        });
    }
}

fn resolve_popup_layout(
    state: Signal<OverlayPreviewState>,
    geometry: Signal<MeasuredOverlayGeometry>,
    font_size: Signal<f32>,
) -> Option<(OverlayRect, PopupPlacement, OverlayRect)> {
    let current_font_size = font_size.get();
    state.with(|s| {
        let suggestion = s.active_suggestion()?;
        let (anchor, canvas_viewport) = geometry.with(|g| {
            let canvas_viewport = g.canvas_viewport(current_font_size);
            let anchor = match g.measured_span_anchor(suggestion.content.span_index) {
                MeasuredSpanAnchor::Visible(rect) => Some(rect),
                MeasuredSpanAnchor::Unmeasured => Some(
                    s.fixture()
                        .estimated_span_anchor(suggestion, current_font_size),
                ),
                MeasuredSpanAnchor::ScrolledOutOfView => None,
            };
            (anchor, canvas_viewport)
        });
        let anchor = anchor?;
        let (popup_rect, placement) = s.fixture().compute_popup_layout_for_anchor(
            suggestion,
            current_font_size,
            anchor,
            canvas_viewport,
        );
        Some((popup_rect, placement, canvas_viewport))
    })
}

/// Renders the interactive active-editor overlay preview backed by `state`, `font_size`,
/// and `on_post`.
///
/// Forwards `fix_panel.apply` and `fix_panel.dismiss` events emitted by the anchored
/// [`slacker_ui::render_fix_panel`] to `on_post` while keeping local popup visibility synced.
pub fn render_overlay_preview(
    state: Signal<OverlayPreviewState>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let geometry = signal(MeasuredOverlayGeometry::default());
    let scroll_ref = element_ref();
    let active_fixture = computed(move || state.with(|s| s.fixture().clone()));
    watch_scroll(
        move || scroll_ref.node(),
        move |event: &ScrollEvent| record_scroll_offset(geometry, event),
    );
    effect(move || {
        active_fixture.with(|_| ());
        geometry.update(MeasuredOverlayGeometry::reset_for_fixture_change);
    });
    let has_visible_popup = move || resolve_popup_layout(state, geometry, font_size).is_some();
    let push_field_down = move || state.with(|s| !s.fixture().anchor_near_top);

    view()
        .test_id("overlay-preview-root")
        .flex_1()
        .w_full()
        .h_full()
        .flex_col()
        .bg(move || theme().muted)
        .overflow_hidden()
        .child(app_chrome_bar(state, geometry, font_size))
        .child(
            view()
                .test_id("overlay-canvas")
                .relative()
                .flex_1()
                .w_full()
                .flex_col()
                .py(px(pt_f32(CANVAS_PAD_Y_PT)))
                .overflow_hidden()
                .on_layout(move |bounds: &Bounds<Points>| {
                    record_rect(geometry, |g| &mut g.canvas, |g| g.canvas, bounds);
                })
                .child(when(push_field_down, || view().flex_1()))
                .child(
                    view()
                        .w_full()
                        .px(px(FIELD_PAD_X_PT))
                        .on_layout(move |bounds: &Bounds<Points>| {
                            record_origin(
                                geometry,
                                |g| &mut g.field_wrapper_origin,
                                |g| g.field_wrapper_origin,
                                bounds,
                            );
                        })
                        .child(target_text_field(
                            state,
                            active_fixture,
                            geometry,
                            scroll_ref,
                            font_size,
                        )),
                )
                .child(when(has_visible_popup, move || {
                    anchored_popup(state, geometry, font_size, on_post)
                })),
        )
}

fn app_chrome_bar(
    state: Signal<OverlayPreviewState>,
    geometry: Signal<MeasuredOverlayGeometry>,
    font_size: Signal<f32>,
) -> impl IntoElement {
    view()
        .test_id("overlay-app-chrome")
        .h(move || px(chrome_bar_height(type_scale(font_size))))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(14.0))
        .bg(move || theme().card)
        .border_b_1()
        .border_b_color(move || theme().border)
        .child(
            text(move || state.with(|s| s.fixture().app_title))
                .text_size(move || px(type_scale(font_size).secondary()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().card_foreground),
        )
        .child(
            text(
                move || match resolve_popup_layout(state, geometry, font_size) {
                    Some((_, PopupPlacement::Above, _)) => "Popup above span",
                    Some((_, PopupPlacement::Below, _)) => "Popup flipped below span",
                    None => state.with(|s| {
                        if s.is_dismissed() {
                            "Popup dismissed"
                        } else if s.fixture().suggestions.is_empty() {
                            "No issues"
                        } else {
                            "Hover or click an underline"
                        }
                    }),
                },
            )
            .test_id("overlay-chrome-status")
            .text_size(move || px(type_scale(font_size).meta()))
            .text_color(move || theme().muted_foreground),
        )
}

fn target_text_field(
    state: Signal<OverlayPreviewState>,
    active_fixture: Memo<OverlayPreviewFixture>,
    geometry: Signal<MeasuredOverlayGeometry>,
    scroll_ref: ElementRef,
    font_size: Signal<f32>,
) -> impl IntoElement {
    let fixture_epoch = stored(0u64);
    view()
        .test_id("overlay-target-field")
        .w_full()
        .h(move || {
            let current_font_size = font_size.get();
            px(state
                .with(|s| scaled_field_height(s.fixture().visible_field_height, current_font_size)))
        })
        .rounded(px(8.0))
        .border(px(pt_f32(FIELD_BORDER_PT)))
        .border_color(move || theme().border)
        .bg(move || theme().background)
        .overflow_hidden()
        .on_layout(move |bounds: &Bounds<Points>| {
            record_origin(
                geometry,
                |g| &mut g.field_origin,
                |g| g.field_origin,
                bounds,
            );
        })
        .child(dynamic(move || {
            let lines = active_fixture.with(|f| f.lines.clone());
            let epoch = fixture_epoch.with(|n| {
                *n = n.wrapping_add(1);
                *n
            });
            let mut col = view()
                .flex_col()
                .gap(px(pt_f32(FIELD_LINE_GAP_PT)))
                .on_layout(move |bounds: &Bounds<Points>| {
                    record_origin(geometry, |g| &mut g.col_origin, |g| g.col_origin, bounds);
                });
            for (line_idx, line) in lines.into_iter().enumerate() {
                col = col.child(render_field_line(
                    line_idx, line, state, geometry, font_size,
                ));
            }
            scroll()
                .key(format!("overlay-field-scroll-{epoch}"))
                .element_ref(&scroll_ref)
                .test_id("overlay-field-scroll")
                .flex_1()
                .p(px(pt_f32(FIELD_SCROLL_PAD_PT)))
                .on_layout(move |bounds: &Bounds<Points>| {
                    record_rect(
                        geometry,
                        |g| &mut g.scroll_bounds,
                        |g| g.scroll_bounds,
                        bounds,
                    );
                })
                .on_scroll(move |event: &ScrollEvent| {
                    record_scroll_offset(geometry, event);
                    hide_popup_on_scroll(state);
                })
                .on_scroll_drag_start(move |_: &Point<Points>| hide_popup_on_scroll(state))
                .on_wheel(move |_: &WheelEvent| hide_popup_on_scroll(state))
                .child(col)
        }))
}

fn render_field_line(
    line_idx: usize,
    line: FieldLine,
    state: Signal<OverlayPreviewState>,
    geometry: Signal<MeasuredOverlayGeometry>,
    font_size: Signal<f32>,
) -> impl IntoElement {
    let mut row = view()
        .flex_row()
        .flex_wrap()
        .items_end()
        .gap(px(0.0))
        .on_layout(move |bounds: &Bounds<Points>| record_row_origin(geometry, line_idx, bounds));
    for run in line.runs {
        match run {
            FieldRun::Text(slice) => {
                row = row.child(
                    view()
                        .flex_col()
                        .child(
                            text(slice)
                                .text_size(move || px(type_scale(font_size).body()))
                                .line_height(move || px(run_line_height(type_scale(font_size))))
                                .text_color(move || theme().foreground),
                        )
                        .child(view().h(px(pt_f32(UNDERLINE_HEIGHT)))),
                );
            }
            FieldRun::Underlined {
                text: slice,
                span_index,
            } => {
                row = row.child(underline_button(
                    line_idx, slice, span_index, state, geometry, font_size,
                ));
            }
            FieldRun::Insertion { span_index } => {
                row = row.child(insertion_button(
                    line_idx, span_index, state, geometry, font_size,
                ));
            }
            FieldRun::Mention(label) => {
                row = row.child(inline_chip(label, "overlay-mention", font_size));
            }
            FieldRun::Attachment(label) => {
                row = row.child(inline_chip(label, "overlay-attachment", font_size));
            }
        }
    }
    row
}

fn underline_button(
    line_idx: usize,
    slice: &'static str,
    span_index: usize,
    state: Signal<OverlayPreviewState>,
    geometry: Signal<MeasuredOverlayGeometry>,
    font_size: Signal<f32>,
) -> impl IntoElement {
    let issue_label = state.with_untracked(|s| {
        s.fixture()
            .suggestion(span_index)
            .map_or("Underlined issue", |item| item.issue_label)
    });
    let btn_test_id = format!("overlay-underline-{span_index}");
    let bar_test_id = format!("overlay-underline-bar-{span_index}");

    button()
        .test_id(&btn_test_id)
        .accessibility_label(issue_label)
        .accessibility_hint("Hover or press to preview suggested fix")
        .on_layout(move |bounds: &Bounds<Points>| {
            record_span_bounds(geometry, span_index, line_idx, bounds);
        })
        .on_mouse_enter(move |_: &MouseEvent| {
            state.update(|s| s.on_hover_enter(span_index));
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            state.update(|s| s.on_hover_leave(span_index));
        })
        .on_press(move || {
            state.update(|s| s.on_click_underline(span_index));
        })
        .flex_col()
        .rounded(px(2.0))
        .bg(move || {
            let highlighted = state.with(|s| {
                s.hovered_span() == Some(span_index) || s.active_span() == Some(span_index)
            });
            if highlighted {
                theme().accent
            } else {
                theme().background
            }
        })
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            text(slice)
                .text_size(move || px(type_scale(font_size).body()))
                .line_height(move || px(run_line_height(type_scale(font_size))))
                .text_color(move || theme().foreground),
        )
        .child(
            view()
                .test_id(&bar_test_id)
                .w_full()
                .h(px(pt_f32(UNDERLINE_HEIGHT)))
                .rounded(px(pt_f32(UNDERLINE_CORNER_RADIUS)))
                .bg(move || rgba(UNDERLINE_RGBA_HEX)),
        )
}

fn insertion_button(
    line_idx: usize,
    span_index: usize,
    state: Signal<OverlayPreviewState>,
    geometry: Signal<MeasuredOverlayGeometry>,
    font_size: Signal<f32>,
) -> impl IntoElement {
    let issue_label = state.with_untracked(|s| {
        s.fixture()
            .suggestion(span_index)
            .map_or("Insertion issue", |item| item.issue_label)
    });
    let btn_test_id = format!("overlay-underline-{span_index}");
    let bar_test_id = format!("overlay-underline-bar-{span_index}");
    let marker_width = pt_f32(INSERTION_INDICATOR_WIDTH);

    button()
        .test_id(&btn_test_id)
        .accessibility_label(issue_label)
        .accessibility_hint("Hover or press to preview insertion fix")
        .on_layout(move |bounds: &Bounds<Points>| {
            record_span_bounds(geometry, span_index, line_idx, bounds);
        })
        .on_mouse_enter(move |_: &MouseEvent| {
            state.update(|s| s.on_hover_enter(span_index));
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            state.update(|s| s.on_hover_leave(span_index));
        })
        .on_press(move || {
            state.update(|s| s.on_click_underline(span_index));
        })
        .flex_col()
        .items_center()
        .rounded(px(2.0))
        .bg(move || {
            let highlighted = state.with(|s| {
                s.hovered_span() == Some(span_index) || s.active_span() == Some(span_index)
            });
            if highlighted {
                theme().accent
            } else {
                theme().background
            }
        })
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            view()
                .w(px(marker_width))
                .h(move || px(run_line_height(type_scale(font_size)))),
        )
        .child(
            view()
                .test_id(&bar_test_id)
                .w(px(marker_width))
                .h(px(pt_f32(UNDERLINE_HEIGHT)))
                .rounded(px(pt_f32(UNDERLINE_CORNER_RADIUS)))
                .bg(move || rgba(UNDERLINE_RGBA_HEX)),
        )
}

fn inline_chip(
    label: &'static str,
    test_id: &'static str,
    font_size: Signal<f32>,
) -> impl IntoElement {
    view()
        .flex_col()
        .child(
            view()
                .test_id(test_id)
                .px(px(5.0))
                .rounded(px(4.0))
                .bg(move || theme().secondary)
                .child(
                    text(label)
                        .text_size(move || px(type_scale(font_size).secondary()))
                        .line_height(move || px(run_line_height(type_scale(font_size))))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().secondary_foreground),
                ),
        )
        .child(view().h(px(pt_f32(UNDERLINE_HEIGHT))))
}

fn anchored_popup(
    state: Signal<OverlayPreviewState>,
    geometry: Signal<MeasuredOverlayGeometry>,
    font_size: Signal<f32>,
    on_post: impl Fn(&'static str, JsonValue) + Copy + 'static,
) -> impl IntoElement {
    let popup_spec = computed(move || {
        let payload = state.with(|s| {
            s.active_suggestion()
                .map(|item| FixPanelPayload::Suggestion(item.content.clone()))
        })?;
        let (_, placement, _) = resolve_popup_layout(state, geometry, font_size)?;
        let placement = match placement {
            PopupPlacement::Above => PanelPlacement::Above,
            PopupPlacement::Below => PanelPlacement::Below,
        };
        Some((payload, placement))
    });
    view()
        .test_id("overlay-popup-container")
        .role(AccessibilityRole::Group)
        .label("Anchored suggestion popup")
        .absolute()
        .z_index(10)
        .left(move || {
            let left = resolve_popup_layout(state, geometry, font_size)
                .map_or(POPUP_SCREEN_MARGIN, |(rect, _, canvas)| rect.x - canvas.x);
            px(pt_f32(left))
        })
        .top(move || {
            let top = resolve_popup_layout(state, geometry, font_size)
                .map_or(POPUP_SCREEN_MARGIN, |(rect, _, canvas)| rect.y - canvas.y);
            px(pt_f32(top))
        })
        .w(move || {
            let width = resolve_popup_layout(state, geometry, font_size)
                .map_or(MIN_PANEL_WIDTH, |(rect, _, _)| rect.width);
            px(pt_f32(width))
        })
        .h(move || {
            let height = resolve_popup_layout(state, geometry, font_size)
                .map_or(MIN_PANEL_HEIGHT, |(rect, _, _)| rect.height);
            px(pt_f32(height))
        })
        .child(dynamic(move || {
            popup_spec.get().map(|(payload, placement)| {
                let popup_signal = signal(payload);
                let placement_signal = signal(placement);
                render_fix_panel_with_placement(
                    popup_signal,
                    placement_signal,
                    font_size,
                    move |name, payload| {
                        on_post(name, payload);
                        if name == FIX_PANEL_POST_APPLY {
                            state.update(OverlayPreviewState::apply_active);
                        } else if name == FIX_PANEL_POST_DISMISS {
                            state.update(OverlayPreviewState::dismiss_popup);
                        }
                    },
                )
                .into_element()
            })
        }))
}

#[cfg(test)]
mod tests {
    use slacker_ui::{
        DEFAULT_UI_FONT_SIZE, OverlayRect, POPUP_ANCHOR_GAP, POPUP_SCREEN_MARGIN, PopupPlacement,
    };

    use super::{
        CANVAS_PAD_Y_PT, CHROME_HEIGHT_PT, MIN_VISIBLE_SPAN_PT, MeasuredOverlayGeometry,
        MeasuredSpanAnchor, OVERLAY_PREVIEW_WIDTH, OverlayPreviewState, overlay_fixture_specs,
    };

    fn fixture_by_id(id: &str) -> OverlayPreviewState {
        let spec = overlay_fixture_specs()
            .into_iter()
            .find(|spec| spec.id == id)
            .unwrap_or_else(|| panic!("missing overlay fixture {id:?}"));
        OverlayPreviewState::new(spec.fixture)
    }

    #[test]
    fn field_scroll_hides_open_popup_without_marking_dismissed() {
        let mut state = fixture_by_id("overlay-rich-draft");
        assert!(
            !state.on_field_scroll(),
            "scrolling with no popup or hover active should report unchanged"
        );

        state.on_click_underline(1);
        assert_eq!(
            state.active_span(),
            Some(1),
            "clicking underline opens popup"
        );
        assert_eq!(
            state.hovered_span(),
            Some(1),
            "clicking underline sets hover highlight"
        );

        assert!(
            state.on_field_scroll(),
            "scrolling with an open popup should clear popup state"
        );
        assert_eq!(state.active_span(), None, "scroll should close open popup");
        assert_eq!(
            state.hovered_span(),
            None,
            "scroll should clear hover highlight"
        );
        assert!(
            !state.is_dismissed(),
            "scroll should not mark the popup as explicitly dismissed"
        );
        assert!(
            !state.on_field_scroll(),
            "subsequent scroll with popup already closed should report unchanged"
        );

        let mut dismissed = fixture_by_id("overlay-dismissed");
        assert!(
            !dismissed.on_field_scroll(),
            "scrolling an already-dismissed fixture should report unchanged"
        );
        assert!(
            dismissed.is_dismissed(),
            "scrolling must preserve dismissed state when no popup is open"
        );
    }

    #[test]
    fn hover_click_apply_and_dismiss_manage_popup_state_cleanly() {
        let mut state = fixture_by_id("overlay-multiple-underlines");
        assert!(!state.is_popup_open());
        assert!(!state.is_dismissed());

        // Hovering an underline opens its popup; leaving keeps popup open for interaction.
        state.on_hover_enter(1);
        assert_eq!(state.hovered_span(), Some(1));
        assert_eq!(state.active_span(), Some(1));
        state.on_hover_leave(1);
        assert_eq!(state.hovered_span(), None);
        assert_eq!(state.active_span(), Some(1));

        // Dismiss closes popup while keeping underlines available.
        state.dismiss_popup();
        assert!(!state.is_popup_open());
        assert!(state.is_dismissed());

        // Clicking another underline re-opens and clears dismissed flag.
        state.on_click_underline(2);
        assert_eq!(state.active_span(), Some(2));
        assert!(!state.is_dismissed());

        // Apply closes popup without setting dismissed.
        state.apply_active();
        assert!(!state.is_popup_open());
        assert!(!state.is_dismissed());

        // Unknown span indices are ignored.
        state.on_click_underline(99);
        assert!(!state.is_popup_open());
    }

    #[test]
    fn popup_placement_opens_above_and_flips_below_near_top_edge() {
        let above = fixture_by_id("overlay-popup-replace");
        let above_span = above.fixture().estimated_span_anchor(
            above
                .active_suggestion()
                .expect("replace fixture should have active suggestion"),
            DEFAULT_UI_FONT_SIZE,
        );
        let (above_rect, above_placement) = above
            .active_popup_layout()
            .expect("replace fixture should have open popup");
        assert_eq!(above_placement, PopupPlacement::Above);
        assert!(
            (above_rect.x - above_span.x).abs() < f64::EPSILON,
            "expected above popup x ({}) aligned to span x ({})",
            above_rect.x,
            above_span.x
        );
        assert!(
            (above_rect.top() - (above_span.y - POPUP_ANCHOR_GAP)).abs() < f64::EPSILON,
            "expected above popup bottom ({}) directly above span top ({})",
            above_rect.top(),
            above_span.y
        );
        assert!(
            above_rect.x >= POPUP_SCREEN_MARGIN
                && above_rect.right() <= f64::from(OVERLAY_PREVIEW_WIDTH) - POPUP_SCREEN_MARGIN,
            "expected popup horizontally clamped: {above_rect:?}"
        );

        let flipped = fixture_by_id("overlay-popup-flipped-below");
        let below_span = flipped.fixture().estimated_span_anchor(
            flipped
                .active_suggestion()
                .expect("flipped fixture should have active suggestion"),
            DEFAULT_UI_FONT_SIZE,
        );
        let field_bottom =
            CHROME_HEIGHT_PT + CANVAS_PAD_Y_PT + f64::from(flipped.fixture().visible_field_height);
        let (below_rect, below_placement) = flipped
            .active_popup_layout()
            .expect("flipped fixture should have open popup");
        assert_eq!(below_placement, PopupPlacement::Below);
        assert!(
            (below_rect.x - below_span.x).abs() < f64::EPSILON,
            "expected below popup x ({}) aligned to span x ({})",
            below_rect.x,
            below_span.x
        );
        assert!(
            (below_rect.y - (below_span.top() + POPUP_ANCHOR_GAP)).abs() < f64::EPSILON,
            "expected below popup top ({}) directly below span bottom ({})",
            below_rect.y,
            below_span.top()
        );
        assert!(
            below_rect.y < field_bottom,
            "expected below popup top ({}) anchored to span, not pushed below enclosing field ({field_bottom})",
            below_rect.y
        );
        assert!(
            below_rect.x >= POPUP_SCREEN_MARGIN
                && below_rect.right() <= f64::from(OVERLAY_PREVIEW_WIDTH) - POPUP_SCREEN_MARGIN,
            "expected flipped popup horizontally clamped: {below_rect:?}"
        );
    }

    #[test]
    fn no_issues_and_dismissed_fixtures_start_without_popup() {
        let clean = fixture_by_id("overlay-no-issues");
        assert_eq!(clean.fixture().suggestions, []);
        assert!(!clean.is_popup_open());

        let dismissed = fixture_by_id("overlay-dismissed");
        assert_ne!(dismissed.fixture().suggestions, []);
        assert!(!dismissed.is_popup_open());
        assert!(dismissed.is_dismissed());
    }

    #[test]
    fn popup_layout_scales_for_large_font_sizes_and_clamps_to_viewport() {
        let above = fixture_by_id("overlay-popup-replace");
        let (default_rect, default_placement) = above
            .active_popup_layout()
            .expect("replace fixture should have open popup");
        let (min_rect, min_placement) = above
            .active_popup_layout_for_font_size(slacker_ui::MIN_UI_FONT_SIZE)
            .expect("replace fixture should have open popup at min font");
        assert_eq!(min_placement, default_placement);
        assert_eq!(min_rect, default_rect);

        let (max_rect, max_placement) = above
            .active_popup_layout_for_font_size(slacker_ui::MAX_UI_FONT_SIZE)
            .expect("replace fixture should have open popup at max font");
        assert_eq!(max_placement, PopupPlacement::Above);
        assert!(
            max_rect.width > default_rect.width && max_rect.height > default_rect.height,
            "expected max-font popup ({max_rect:?}) larger than default ({default_rect:?})"
        );
        assert!(
            max_rect.x >= POPUP_SCREEN_MARGIN
                && max_rect.right() <= f64::from(OVERLAY_PREVIEW_WIDTH) - POPUP_SCREEN_MARGIN,
            "expected max-font popup horizontally clamped: {max_rect:?}"
        );

        let flipped = fixture_by_id("overlay-popup-flipped-below");
        let (flipped_max_rect, flipped_max_placement) = flipped
            .active_popup_layout_for_font_size(slacker_ui::MAX_UI_FONT_SIZE)
            .expect("flipped fixture should have open popup at max font");
        assert_eq!(flipped_max_placement, PopupPlacement::Below);
        assert!(
            flipped_max_rect.x >= POPUP_SCREEN_MARGIN
                && flipped_max_rect.right()
                    <= f64::from(OVERLAY_PREVIEW_WIDTH) - POPUP_SCREEN_MARGIN,
            "expected max-font flipped popup horizontally clamped: {flipped_max_rect:?}"
        );

        // Non-finite font size falls back cleanly to default scale.
        let (nan_rect, nan_placement) = above
            .active_popup_layout_for_font_size(f32::NAN)
            .expect("non-finite font size should still compute layout");
        assert_eq!(nan_placement, default_placement);
        assert_eq!(nan_rect, default_rect);
    }

    fn sample_measured_geometry() -> MeasuredOverlayGeometry {
        let mut geometry = MeasuredOverlayGeometry {
            canvas: Some(OverlayRect::new(0.0, 32.0, 620.0, 408.0)),
            field_wrapper_origin: Some((0.0, 304.0)),
            field_origin: Some((16.0, 0.0)),
            scroll_bounds: Some(OverlayRect::new(1.0, 1.0, 586.0, 90.0)),
            scroll_offset: (0.0, 0.0),
            col_origin: Some((12.0, 12.0)),
            row_origins: std::collections::HashMap::new(),
            span_bounds: std::collections::HashMap::new(),
        };
        geometry.row_origins.insert(2, (0.0, 56.0));
        geometry
            .span_bounds
            .insert(1, (2, OverlayRect::new(48.0, 0.0, 52.0, 22.0)));
        geometry
    }

    #[test]
    fn measured_span_anchor_tracks_scroll_offset_clips_viewport_and_resets_per_fixture() {
        let empty = MeasuredOverlayGeometry::default();
        assert_eq!(
            empty.measured_span_anchor(1),
            MeasuredSpanAnchor::Unmeasured,
            "default geometry should report Unmeasured"
        );

        let mut geometry = sample_measured_geometry();
        // Scroll viewport origin: (17, 337), size: (586, 90) -> right=603, bottom=427.
        // Unscrolled span: x=17+12+0+48=77, y=337+12+56+0=405, w=52, h=22 -> bottom=427.
        assert_eq!(
            geometry.measured_span_anchor(1),
            MeasuredSpanAnchor::Visible(OverlayRect::new(77.0, 405.0, 52.0, 22.0)),
            "unscrolled span should sit at bottom of scroll viewport"
        );
        assert_eq!(
            geometry.measured_span_anchor(99),
            MeasuredSpanAnchor::Unmeasured,
            "unknown span index should report Unmeasured"
        );

        // Positive scroll_offset moves content left/up inside the viewport.
        geometry.scroll_offset = (4.0, 40.0);
        assert_eq!(
            geometry.measured_span_anchor(1),
            MeasuredSpanAnchor::Visible(OverlayRect::new(73.0, 365.0, 52.0, 22.0)),
            "positive scroll_offset should shift visible span left and up"
        );

        // Partial clip at the top edge keeps only the visible intersection.
        geometry.scroll_offset = (0.0, 78.0);
        assert_eq!(
            geometry.measured_span_anchor(1),
            MeasuredSpanAnchor::Visible(OverlayRect::new(77.0, 337.0, 52.0, 12.0)),
            "partially scrolled span should clip strictly to scroll viewport top"
        );

        // A sliver strictly narrower or shorter than MIN_VISIBLE_SPAN_PT hides the anchor.
        geometry.scroll_offset = (0.0, 68.0 + 22.0 - (MIN_VISIBLE_SPAN_PT - 0.5));
        assert_eq!(
            geometry.measured_span_anchor(1),
            MeasuredSpanAnchor::ScrolledOutOfView,
            "sub-2pt vertical sliver should report ScrolledOutOfView"
        );

        // Fully scrolled above viewport top hides the anchor.
        geometry.scroll_offset = (0.0, 120.0);
        assert_eq!(
            geometry.measured_span_anchor(1),
            MeasuredSpanAnchor::ScrolledOutOfView,
            "span scrolled above viewport should report ScrolledOutOfView"
        );

        // Fixture switch reset clears scroll/content state while preserving outer container frames.
        geometry.reset_for_fixture_change();
        assert_eq!(
            geometry.canvas,
            Some(OverlayRect::new(0.0, 32.0, 620.0, 408.0)),
            "reset should preserve outer canvas rect"
        );
        assert_eq!(
            geometry.field_wrapper_origin,
            Some((0.0, 304.0)),
            "reset should preserve outer field wrapper origin"
        );
        assert_eq!(
            geometry.field_origin,
            Some((16.0, 0.0)),
            "reset should preserve outer field origin"
        );
        assert_eq!(
            geometry.scroll_bounds, None,
            "reset should clear scroll_bounds"
        );
        assert_eq!(
            geometry.scroll_offset,
            (0.0, 0.0),
            "reset should zero scroll_offset"
        );
        assert_eq!(geometry.col_origin, None, "reset should clear col_origin");
        assert!(
            geometry.row_origins.is_empty(),
            "reset should clear row_origins"
        );
        assert!(
            geometry.span_bounds.is_empty(),
            "reset should clear span_bounds"
        );
        assert_eq!(
            geometry.measured_span_anchor(1),
            MeasuredSpanAnchor::Unmeasured,
            "reset geometry should report Unmeasured until re-layout"
        );
    }
}
