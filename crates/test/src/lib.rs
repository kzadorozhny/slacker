//! Shared test harness, headless UI-lint helpers, visual fixture catalog, and
//! interactive Storybook previews for Slacker.
//!
//! # Module layout
//!
//! - `harness`: [`VisualHarness`] root component for `nsh test` (Tier 2) and
//!   Storybook (`nsh run`), plus [`HarnessView`] switching and least-privilege
//!   capabilities.
//! - `lint`: Tier 1 headless `CoreTextEngine` helpers for layout bounds,
//!   WCAG contrast, accessibility trees, render-work deltas, and batch tracing.
//! - `fixtures`: Shared visual-state fixture catalog reused by Storybook and
//!   Tier 1 suites.
//! - `storybook`: Interactive Storybook walkthrough shell ([`StorybookView`])
//!   with `storybook::menu_bar` and `storybook::overlay` preview components.

use nsh_core::element::{Registry, native_module};

mod fixtures;
mod harness;
mod lint;
mod storybook;

pub use fixtures::{
    Fixture, FixtureContent, FixtureSurface, MEDIUM_WRAPPING_TEXT, all_fixtures, fallback_contents,
    find_fixture, fixture_viewport, fixtures_for_surface, long_scrolling_text, suggestion_contents,
};
pub use harness::{HARNESS_EVENT_SHOW, HarnessView, VisualHarness, harness_capabilities};
pub use lint::{
    A11yNode, LAYOUT_TOLERANCE, LayoutLintOptions, WCAG_AA_LARGE, WCAG_AA_NORMAL, WorkDelta,
    accessibility_tree, assert_clean_layout, assert_icon_button_tooltips, assert_labeled_controls,
    assert_text_contrast, assert_theme_differs, collect_accessibility_nodes, contrast_ratio,
    find_accessibility_node, find_layout_node, format_batch_trace, is_icon_only_label,
    measure_work, relative_luminance, set_color_scheme, start_core_text,
    start_core_text_desktop_manual_clock, start_core_text_macos_windowed, trace_batches, viewport,
    work_delta,
};
pub use storybook::{
    HostEventEntry, MAX_EVENT_LOG, STORYBOOK_POST_COPY_ID, StorybookState, StorybookView,
    format_event_payload,
    menu_bar::{
        MENU_BAR_STRIP_HEIGHT, MENU_DROPDOWN_WIDTH, MenuBarPreviewPayload, StatusIconPreview,
        default_status_icon_previews, render_menu_bar_preview,
        render_menu_bar_preview_with_font_size,
    },
    overlay::{
        DraftSurfaceKind, FieldLine, FieldRun, OVERLAY_PREVIEW_HEIGHT, OVERLAY_PREVIEW_WIDTH,
        OverlayFixtureSpec, OverlayPopupState, OverlayPreviewFixture, OverlayPreviewState,
        OverlaySuggestion, overlay_fixture_specs, render_overlay_preview,
    },
};

/// Registers [`VisualHarness`] as this crate's NSH UI set for `nsh test`.
#[native_module("slacker-test/native")]
fn native(registry: &mut Registry) {
    registry.register::<VisualHarness>();
}
