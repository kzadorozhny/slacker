//! Tier 1 CoreText headless UI-lint tests for [`slacker_test::StorybookView`].

use std::time::Duration;

use nsh_core::{
    AccessibilityRole,
    geometry::{Point, Points},
    platform::ColorScheme,
};
use nsh_engine::{HostChannel, Root};
use slacker_test::{
    FixtureSurface, LAYOUT_TOLERANCE, LayoutLintOptions, STORYBOOK_POST_COPY_ID, StorybookState,
    StorybookView, WCAG_AA_NORMAL, accessibility_tree, all_fixtures, assert_clean_layout,
    assert_labeled_controls, assert_text_contrast, assert_theme_differs, find_accessibility_node,
    find_layout_node, harness_capabilities, start_core_text, start_core_text_desktop_manual_clock,
    start_core_text_macos_windowed, viewport,
};
use slacker_ui::{
    AppState, DEFAULT_UI_FONT_SIZE, FIX_PANEL_POST_APPLY, FIX_PANEL_POST_COPY,
    FIX_PANEL_POST_DISMISS, FlashStyle, POPUP_ANCHOR_GAP, SETTINGS_POST_SECTION_CHANGED,
    SettingsSection, UNDERLINE_CLARITY_RGBA_HEX, UNDERLINE_GRAMMAR_RGBA_HEX, UNDERLINE_RGBA_HEX,
    UNDERLINE_SPELLING_RGBA_HEX, UiTypeScale,
};

fn storybook_viewport() -> nsh_core::geometry::Size<nsh_core::geometry::Points> {
    viewport(1080.0, 760.0)
}

/// Runs [`assert_clean_layout`] allowing the floating `overlay-popup-container`
/// to overlap the simulated target text field while still verifying that the
/// popup itself has non-zero bounds inside `overlay-canvas` and all of its
/// internal children pass every layout invariant.
fn assert_clean_storybook_layout(
    screen: &nsh_testing::Screen,
    size: nsh_core::geometry::Size<nsh_core::geometry::Points>,
) {
    assert_clean_layout(
        screen,
        size,
        &LayoutLintOptions {
            ignored_test_ids: vec!["overlay-popup-container"],
            ..LayoutLintOptions::default()
        },
    );
    let nodes = screen.layout_nodes();
    if let Some(popup) = nodes
        .iter()
        .find(|node| node.test_id.as_deref() == Some("overlay-popup-container"))
    {
        let canvas = find_layout_node(&nodes, "overlay-canvas");
        assert!(
            popup.bounds.size.width.0 > 0.0 && popup.bounds.size.height.0 > 0.0,
            "floating popup must have non-zero size: {:?}",
            popup.bounds
        );
        assert!(
            popup.bounds.left().0 >= canvas.bounds.left().0 - LAYOUT_TOLERANCE
                && popup.bounds.top().0 >= canvas.bounds.top().0 - LAYOUT_TOLERANCE
                && popup.bounds.right().0 <= canvas.bounds.right().0 + LAYOUT_TOLERANCE
                && popup.bounds.bottom().0 <= canvas.bounds.bottom().0 + LAYOUT_TOLERANCE,
            "floating popup {:?} overflows overlay-canvas {:?}",
            popup.bounds,
            canvas.bounds
        );
    }
}

#[test]
fn storybook_passes_layout_contrast_a11y_and_theme_toggle() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    assert!(
        app.shows("Slacker Storybook"),
        "expected Storybook heading rendered"
    );
    for surface in FixtureSurface::ALL {
        assert!(
            app.shows(surface.title()),
            "expected sidebar group heading {:?}",
            surface.title()
        );
    }
    assert!(
        app.shows("Theme: Light"),
        "expected Light theme label initially"
    );
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    let a11y = accessibility_tree(app.screen(), None).expect("accessibility root should exist");
    assert_labeled_controls(&a11y);

    let (light_text, light_sidebar_bg) = assert_text_contrast(
        app.screen(),
        "id:storybook-sidebar >> text:Slacker Storybook",
        "id:storybook-sidebar",
        WCAG_AA_NORMAL,
        "Storybook Light sidebar heading",
    );
    let (_, light_stage_bg) = assert_text_contrast(
        app.screen(),
        "id:storybook-toolbar >> text:No issues",
        "id:storybook-toolbar",
        WCAG_AA_NORMAL,
        "Storybook Light toolbar title",
    );

    app.press("id:storybook-theme-toggle")
        .expect("theme toggle button should be pressable");
    app.wait_for("Theme: Dark")
        .expect("expected Dark theme label after toggle");
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    let (dark_text, dark_sidebar_bg) = assert_text_contrast(
        app.screen(),
        "id:storybook-sidebar >> text:Slacker Storybook",
        "id:storybook-sidebar",
        WCAG_AA_NORMAL,
        "Storybook Dark sidebar heading",
    );
    let (_, dark_stage_bg) = assert_text_contrast(
        app.screen(),
        "id:storybook-toolbar >> text:No issues",
        "id:storybook-toolbar",
        WCAG_AA_NORMAL,
        "Storybook Dark toolbar title",
    );

    assert_theme_differs(
        light_sidebar_bg,
        dark_sidebar_bg,
        "Storybook sidebar background",
    );
    assert_theme_differs(light_text, dark_text, "Storybook sidebar heading");
    assert_theme_differs(
        light_stage_bg,
        dark_stage_bg,
        "Storybook toolbar background",
    );
}

#[test]
fn storybook_logs_all_host_actions_and_clears_log() {
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        storybook_viewport(),
        ColorScheme::Light,
        HostChannel::new(),
    );

    app.press("id:storybook-fixture-fix-panel-suggestion-replace")
        .expect("select suggestion replace fixture");
    app.wait_for("Spelling")
        .expect("expected suggestion card rendered");

    app.press("role:button[Apply suggested fix]")
        .expect("press Apply button");
    app.wait_for(FIX_PANEL_POST_APPLY)
        .expect("expected fix_panel.apply logged");

    app.press("role:button[Close]").expect("press Close button");
    app.wait_for(FIX_PANEL_POST_DISMISS)
        .expect("expected fix_panel.dismiss logged");

    app.press("id:storybook-fixture-fix-panel-mention-guard")
        .expect("select mention guard fallback fixture");
    app.wait_for("Mention protected")
        .expect("expected fallback panel rendered");

    app.press("role:button[Copy suggested fix]")
        .expect("press Copy button");
    app.wait_for(FIX_PANEL_POST_COPY)
        .expect("expected fix_panel.copy logged");

    app.press("id:storybook-fixture-settings-default-general")
        .expect("select default settings fixture");
    app.wait_for(SettingsSection::General.placeholder_heading())
        .expect("expected Settings General pane rendered");

    app.press("role:tab[Model / Backend]")
        .expect("switch Settings tab inside preview stage");
    app.wait_for(SettingsSection::ModelBackend.placeholder_heading())
        .expect("expected Settings Model / Backend pane rendered");
    app.wait_for(SETTINGS_POST_SECTION_CHANGED)
        .expect("expected settings.section_changed logged");

    app.press("id:storybook-clear-log")
        .expect("clear host action log");
    app.wait_for("No host actions yet — press Apply, Copy, Dismiss, or a Settings tab.")
        .expect("expected empty log placeholder after clearing");
}

#[test]
fn storybook_steps_through_every_fixture_at_target_viewport() {
    let fixtures = all_fixtures();
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    for (idx, fixture) in fixtures.iter().enumerate() {
        let expected_pos = format!("{} / {}", idx + 1, fixtures.len());
        app.wait_for(&expected_pos)
            .expect("expected toolbar position updated");

        let nodes = app.screen().layout_nodes();
        let frame = find_layout_node(&nodes, "storybook-viewport-frame");
        assert!(
            (frame.bounds.size.width.0 - f32::from(fixture.viewport_width)).abs()
                <= LAYOUT_TOLERANCE
                && (frame.bounds.size.height.0 - f32::from(fixture.viewport_height)).abs()
                    <= LAYOUT_TOLERANCE,
            "fixture {:?}: expected frame {}x{}, got {:?}",
            fixture.id,
            fixture.viewport_width,
            fixture.viewport_height,
            frame.bounds.size
        );
        assert_clean_storybook_layout(app.screen(), size);

        if idx + 1 < fixtures.len() {
            app.press("id:storybook-next")
                .expect("press Next button to advance fixture");
        }
    }
}

#[test]
fn storybook_supports_keyboard_prev_next_stepping_on_macos() {
    let total = all_fixtures().len();
    let mut app = start_core_text_macos_windowed::<StorybookView>(
        storybook_viewport(),
        ColorScheme::Light,
        HostChannel::new(),
    );

    assert!(
        app.shows(&format!("1 / {total}")),
        "expected initial fixture position 1 / {total}"
    );

    app.press_key("]")
        .expect("] should advance to next fixture");
    app.wait_for(&format!("2 / {total}"))
        .expect("expected position 2 after ]");

    app.press_key("[")
        .expect("[ should step back to previous fixture");
    app.wait_for(&format!("1 / {total}"))
        .expect("expected position 1 after [");

    app.press_key("alt+up")
        .expect("alt+up should wrap to last fixture");
    app.wait_for(&format!("{total} / {total}"))
        .expect("expected wrap to last fixture after alt+up");

    app.press_key("alt+down")
        .expect("alt+down should wrap back to first fixture");
    app.wait_for(&format!("1 / {total}"))
        .expect("expected wrap back to first fixture after alt+down");

    app.press_key("cmd+shift+c")
        .expect("cmd+shift+c should copy active fixture ID");
    app.wait_for(STORYBOOK_POST_COPY_ID)
        .expect("expected storybook.copy_id logged after cmd+shift+c");
    assert_eq!(
        app.screen().clipboard(),
        Some("overlay-no-issues"),
        "expected cmd+shift+c to copy active fixture ID to clipboard"
    );
}

#[test]
fn storybook_overlay_preview_passes_layout_contrast_a11y_and_uses_shared_tokens() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    app.press("id:storybook-fixture-overlay-rich-draft")
        .expect("select rich draft overlay fixture");
    app.wait_for("Slack — #design-review")
        .expect("expected simulated Slack window chrome");
    assert!(app.shows("@alice"), "expected mention chip rendered");
    assert!(
        app.shows("overlay-spec.pdf"),
        "expected attachment chip rendered"
    );
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    // Confirm shared underline color token from slacker_ui::overlay is painted.
    let bar_bg = app
        .screen()
        .view_style("id:overlay-underline-bar-0")
        .expect("read underline bar style")
        .and_then(|style| style.background_color)
        .expect("underline bar should have background color");
    assert_eq!(
        bar_bg, UNDERLINE_RGBA_HEX,
        "expected underline bar color #{bar_bg:08x} to match UNDERLINE_RGBA_HEX #{UNDERLINE_RGBA_HEX:08x}"
    );

    // ADR 0009: no floating field badge or button inside the target text field.
    let field_a11y = accessibility_tree(app.screen(), Some("id:overlay-target-field"))
        .expect("target field accessibility subtree");
    for node in slacker_test::collect_accessibility_nodes(&field_a11y) {
        if node.role == Some(nsh_core::AccessibilityRole::Button) {
            assert!(
                node.name.starts_with("Issue:"),
                "unexpected non-underline button inside target field: {:?}",
                node.name
            );
        }
    }

    let (light_chrome_text, light_chrome_bg) = assert_text_contrast(
        app.screen(),
        "id:overlay-app-chrome >> text:Slack — #design-review",
        "id:overlay-app-chrome",
        WCAG_AA_NORMAL,
        "Overlay preview Light chrome title",
    );
    let (light_chip_text, light_chip_bg) = assert_text_contrast(
        app.screen(),
        "id:overlay-target-field >> text:@alice",
        "id:overlay-mention",
        WCAG_AA_NORMAL,
        "Overlay preview Light mention chip",
    );
    let a11y_light = accessibility_tree(app.screen(), None).expect("light a11y root");
    assert_labeled_controls(&a11y_light);

    app.press("id:storybook-theme-toggle")
        .expect("toggle to Dark theme");
    app.wait_for("Theme: Dark")
        .expect("expected Dark theme label");
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    let (dark_chrome_text, dark_chrome_bg) = assert_text_contrast(
        app.screen(),
        "id:overlay-app-chrome >> text:Slack — #design-review",
        "id:overlay-app-chrome",
        WCAG_AA_NORMAL,
        "Overlay preview Dark chrome title",
    );
    let (dark_chip_text, dark_chip_bg) = assert_text_contrast(
        app.screen(),
        "id:overlay-target-field >> text:@alice",
        "id:overlay-mention",
        WCAG_AA_NORMAL,
        "Overlay preview Dark mention chip",
    );
    let a11y_dark = accessibility_tree(app.screen(), None).expect("dark a11y root");
    assert_labeled_controls(&a11y_dark);

    assert_theme_differs(light_chrome_bg, dark_chrome_bg, "Overlay chrome background");
    assert_theme_differs(light_chrome_text, dark_chrome_text, "Overlay chrome title");
    assert_theme_differs(light_chip_bg, dark_chip_bg, "Overlay mention background");
    assert_theme_differs(light_chip_text, dark_chip_text, "Overlay mention text");
}

#[test]
fn storybook_overlay_preview_interactive_select_apply_and_dismiss() {
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        storybook_viewport(),
        ColorScheme::Light,
        HostChannel::new(),
    );

    app.press("id:storybook-fixture-overlay-multiple-underlines")
        .expect("select multiple underlines fixture");
    app.wait_for("Hover or click an underline")
        .expect("expected popup closed initially");

    // Click first underline to open real FixPanelView suggestion card.
    app.press("id:overlay-underline-0")
        .expect("press first underline bar");
    app.wait_for("Spelling")
        .expect("expected anchored suggestion popup opened");
    // Single-word replacement renders as a letter-level inline diff ("recieve" -> "receive").
    assert!(
        app.shows("recieive"),
        "expected letter-level diff shown: {:?}",
        app.screen().texts()
    );
    assert!(
        app.screen()
            .span_style("id:fix-panel-apply >> id:fix-panel-original")
            .is_ok()
            && app
                .screen()
                .span_style("id:fix-panel-apply >> id:fix-panel-replacement")
                .is_ok(),
        "expected removed/added letter spans inside Apply row"
    );

    app.press("role:button[Apply suggested fix]")
        .expect("press Apply in anchored suggestion popup");
    app.wait_for(FIX_PANEL_POST_APPLY)
        .expect("expected fix_panel.apply logged");

    // Click deletion underline and dismiss popup; underlines stay visible.
    app.press("id:overlay-underline-2")
        .expect("press deletion underline bar");
    app.wait_for("Suggestion")
        .expect("expected deletion suggestion popup opened");
    app.press("role:button[Close]")
        .expect("press Close in anchored suggestion popup");
    app.wait_for(FIX_PANEL_POST_DISMISS)
        .expect("expected fix_panel.dismiss logged");
    app.wait_for("Popup dismissed")
        .expect("expected dismissed status after pressing Close");

    let nodes = app.screen().layout_nodes();
    assert!(
        nodes
            .iter()
            .any(|node| node.test_id.as_deref() == Some("overlay-underline-bar-2")),
        "expected underline bar to remain visible after dismissing popup"
    );
}

fn popup_anchor_gap_pt() -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "POPUP_ANCHOR_GAP is a small finite point constant"
    )]
    {
        POPUP_ANCHOR_GAP as f32
    }
}

fn assert_popup_anchored_above_span(screen: &nsh_testing::Screen, span_id: &str, context: &str) {
    let nodes = screen.layout_nodes();
    let span = find_layout_node(&nodes, span_id);
    let popup = find_layout_node(&nodes, "overlay-popup-container");
    let gap = popup_anchor_gap_pt();
    assert!(
        (popup.bounds.bottom().0 - (span.bounds.top().0 - gap)).abs() <= LAYOUT_TOLERANCE,
        "{context}: expected popup bottom directly above {span_id} (gap={gap}): span={:?}, popup={:?}",
        span.bounds,
        popup.bounds
    );
    assert!(
        (popup.bounds.left().0 - span.bounds.left().0).abs() <= LAYOUT_TOLERANCE,
        "{context}: expected popup left aligned to {span_id} left: span={:?}, popup={:?}",
        span.bounds,
        popup.bounds
    );
    assert!(
        popup.bounds.bottom().0 <= span.bounds.top().0 + LAYOUT_TOLERANCE,
        "{context}: expected popup not to overlap {span_id}: span={:?}, popup={:?}",
        span.bounds,
        popup.bounds
    );
}

#[test]
fn storybook_overlay_preview_anchors_popup_above_and_flips_below() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    app.press("id:storybook-fixture-overlay-popup-replace")
        .expect("select above-anchored popup fixture");
    app.wait_for("Popup above span")
        .expect("expected above placement status");
    assert_clean_storybook_layout(app.screen(), size);

    let gap = popup_anchor_gap_pt();
    assert_popup_anchored_above_span(app.screen(), "overlay-underline-0", "overlay-popup-replace");

    app.press("id:storybook-fixture-overlay-popup-flipped-below")
        .expect("select flipped-below popup fixture");
    app.wait_for("Popup flipped below span")
        .expect("expected below placement status");
    assert_clean_storybook_layout(app.screen(), size);

    let below_nodes = app.screen().layout_nodes();
    let below_field = find_layout_node(&below_nodes, "overlay-target-field");
    let below_span = find_layout_node(&below_nodes, "overlay-underline-0");
    let below_popup = find_layout_node(&below_nodes, "overlay-popup-container");
    assert!(
        (below_popup.bounds.top().0 - (below_span.bounds.bottom().0 + gap)).abs()
            <= LAYOUT_TOLERANCE,
        "expected below popup top directly below underlined span (gap={gap}): span={:?}, popup={:?}",
        below_span.bounds,
        below_popup.bounds
    );
    assert!(
        (below_popup.bounds.left().0 - below_span.bounds.left().0).abs() <= LAYOUT_TOLERANCE,
        "expected below popup left aligned to underlined span left: span={:?}, popup={:?}",
        below_span.bounds,
        below_popup.bounds
    );
    assert!(
        below_popup.bounds.top().0 < below_field.bounds.bottom().0,
        "expected below popup anchored to underlined span, not pushed below enclosing field: field={:?}, span={:?}, popup={:?}",
        below_field.bounds,
        below_span.bounds,
        below_popup.bounds
    );
}

fn assert_span_within_scroll_viewport(screen: &nsh_testing::Screen, span_id: &str, context: &str) {
    let nodes = screen.layout_nodes();
    let scroll_bounds = find_layout_node(&nodes, "overlay-field-scroll").bounds;
    let span_bounds = find_layout_node(&nodes, span_id).bounds;
    assert!(
        span_bounds.top().0 >= scroll_bounds.top().0 - LAYOUT_TOLERANCE
            && span_bounds.bottom().0 <= scroll_bounds.bottom().0 + LAYOUT_TOLERANCE,
        "{context}: expected {span_id} within visible scroll viewport: scroll={scroll_bounds:?}, span={span_bounds:?}"
    );
}

#[test]
fn storybook_overlay_rich_draft_anchors_popup_above_scrolled_span_and_hides_on_scroll() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    // 1. Scroll rich draft down to reveal line 3 ("recieve") and press it (H1).
    app.press("id:storybook-fixture-overlay-rich-draft")
        .expect("select rich draft overlay fixture");
    app.wait_for("Slack — #design-review")
        .expect("expected rich draft chrome title");
    let unscrolled_recieve_top =
        find_layout_node(&app.screen().layout_nodes(), "overlay-underline-1")
            .bounds
            .top()
            .0;

    app.scroll("id:overlay-field-scroll", Points(80.0))
        .expect("scroll rich draft down to reveal recieve");
    let scrolled_recieve =
        find_layout_node(&app.screen().layout_nodes(), "overlay-underline-1").bounds;
    assert!(
        scrolled_recieve.top().0 < unscrolled_recieve_top,
        "expected recieve to move up after scrolling: before={unscrolled_recieve_top}, after={scrolled_recieve:?}"
    );
    assert_span_within_scroll_viewport(app.screen(), "overlay-underline-1", "scrolled recieve");

    app.press("id:overlay-underline-1")
        .expect("press scrolled recieve underline");
    app.wait_for("Popup above span")
        .expect("expected above placement status for scrolled recieve");
    app.wait_for("Spelling")
        .expect("expected spelling fix panel open for scrolled recieve");
    assert_clean_storybook_layout(app.screen(), size);
    assert_popup_anchored_above_span(
        app.screen(),
        "overlay-underline-1",
        "scrolled recieve (press)",
    );

    // 2. Small scroll while popup is open hides popup immediately even though recieve stays visible.
    app.scroll("id:overlay-field-scroll", Points(-10.0))
        .expect("scroll slightly while recieve popup is open");
    app.wait_for("Hover or click an underline")
        .expect("expected popup status cleared immediately on scroll");
    assert!(
        !has_layout_test_id(app.screen(), "overlay-popup-container"),
        "expected popup hidden immediately on scroll even while span remains visible"
    );
    assert_span_within_scroll_viewport(
        app.screen(),
        "overlay-underline-1",
        "recieve after small scroll",
    );
    assert!(
        has_layout_test_id(app.screen(), "overlay-underline-bar-1"),
        "expected underline bar to remain visible after scroll hides popup"
    );

    // Scrolling back does not re-open the hidden popup; clicking re-opens and re-anchors cleanly.
    app.scroll("id:overlay-field-scroll", Points(10.0))
        .expect("scroll back after popup hid");
    assert!(
        !has_layout_test_id(app.screen(), "overlay-popup-container"),
        "expected popup to stay hidden after scrolling back"
    );
    app.press("id:overlay-underline-1")
        .expect("press recieve underline again after scroll");
    app.wait_for("Popup above span")
        .expect("expected popup to re-open above recieve");
    assert_clean_storybook_layout(app.screen(), size);
    assert_popup_anchored_above_span(
        app.screen(),
        "overlay-underline-1",
        "scrolled recieve (re-opened after scroll)",
    );

    // 3. Open popup on "teh" at top, scroll down -> popup hides and stays hidden on scroll back.
    app.press("role:button[Close]")
        .expect("close recieve popup before scrolling back to teh");
    app.scroll("id:overlay-field-scroll", Points(-200.0))
        .expect("scroll rich draft back to top");
    app.press("id:overlay-underline-0")
        .expect("press teh underline at top of rich draft");
    app.wait_for("Popup above span")
        .expect("expected popup above teh at top");
    assert_clean_storybook_layout(app.screen(), size);
    assert_popup_anchored_above_span(app.screen(), "overlay-underline-0", "unscrolled teh");

    app.scroll("id:overlay-field-scroll", Points(80.0))
        .expect("scroll teh out of the clipped field viewport");
    app.wait_for("Hover or click an underline")
        .expect("expected popup status cleared immediately on scroll");
    assert!(
        !has_layout_test_id(app.screen(), "overlay-popup-container"),
        "expected popup hidden when scrolling teh out of view"
    );
    assert!(
        has_layout_test_id(app.screen(), "overlay-underline-bar-0"),
        "expected teh underline bar to stay in tree after scroll"
    );

    app.scroll("id:overlay-field-scroll", Points(-200.0))
        .expect("scroll teh back into view");
    assert!(
        !has_layout_test_id(app.screen(), "overlay-popup-container"),
        "expected popup not to restore automatically after scrolling teh back into view"
    );
}

#[test]
fn storybook_overlay_rich_draft_resets_scroll_on_switch_and_anchors_on_hover() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    // 3. Switching away from a scrolled fixture resets geometry and scroll offset (H2).
    app.press("id:storybook-fixture-overlay-rich-draft")
        .expect("select rich draft overlay fixture");
    app.wait_for("Slack — #design-review")
        .expect("expected rich draft chrome title");
    let unscrolled_teh_top = find_layout_node(&app.screen().layout_nodes(), "overlay-underline-0")
        .bounds
        .top()
        .0;

    app.scroll("id:overlay-field-scroll", Points(80.0))
        .expect("scroll rich draft down before switching fixtures");
    app.press("id:overlay-underline-1")
        .expect("open scrolled recieve popup before switching fixtures");
    app.wait_for("Popup above span")
        .expect("expected scrolled popup open before switching");

    app.press("id:storybook-fixture-overlay-popup-replace")
        .expect("switch to overlay-popup-replace from scrolled rich draft");
    app.wait_for("Notes — Draft")
        .expect("expected overlay-popup-replace chrome title");
    app.wait_for("Popup above span")
        .expect("expected popup above span after switching fixtures");
    assert_clean_storybook_layout(app.screen(), size);
    assert_popup_anchored_above_span(
        app.screen(),
        "overlay-underline-0",
        "overlay-popup-replace after scrolled rich draft",
    );

    app.press("id:storybook-fixture-overlay-rich-draft")
        .expect("switch back to overlay-rich-draft");
    app.wait_for("Slack — #design-review")
        .expect("expected rich draft chrome title after switching back");
    let reset_teh_top = find_layout_node(&app.screen().layout_nodes(), "overlay-underline-0")
        .bounds
        .top()
        .0;
    assert!(
        (reset_teh_top - unscrolled_teh_top).abs() <= LAYOUT_TOLERANCE,
        "expected rich draft scroll position reset to top: initial={unscrolled_teh_top}, after_switch={reset_teh_top}"
    );

    // 4. Desktop hover trigger on scrolled "recieve" also anchors cleanly above span (H1).
    let mut desktop = start_core_text_desktop_manual_clock(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );
    desktop
        .press("id:storybook-fixture-overlay-rich-draft")
        .expect("select rich draft fixture in desktop session");
    desktop
        .wait_for("Slack — #design-review")
        .expect("expected rich draft chrome title in desktop session");
    desktop
        .scroll("id:overlay-field-scroll", Points(80.0))
        .expect("scroll rich draft down in desktop session");
    desktop
        .hover("id:overlay-underline-1")
        .expect("hover scrolled recieve underline");
    desktop
        .wait_for("Popup above span")
        .expect("expected popup above scrolled recieve on hover");
    desktop
        .wait_for("Spelling")
        .expect("expected spelling card on hover over scrolled recieve");
    assert_clean_storybook_layout(desktop.screen(), size);
    assert_popup_anchored_above_span(
        desktop.screen(),
        "overlay-underline-1",
        "scrolled recieve (hover)",
    );

    desktop
        .wheel(
            "id:overlay-field-scroll",
            Point::new(Points(0.0), Points(-10.0)),
        )
        .expect("wheel scroll should hide hovered popup");
    desktop
        .wait_for("Hover or click an underline")
        .expect("expected hovered popup status cleared after wheel scroll");
    assert!(
        !has_layout_test_id(desktop.screen(), "overlay-popup-container"),
        "expected hovered popup hidden immediately on wheel scroll"
    );
    assert!(
        has_layout_test_id(desktop.screen(), "overlay-underline-bar-1"),
        "expected underline bar to remain visible after wheel scroll"
    );
}

#[test]
fn storybook_menu_bar_fixtures_render_in_light_and_dark_with_contrast_and_a11y() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    // Status icon strip renders all four custom caret+badge template icons.
    app.press("id:storybook-fixture-menu-bar-status-strip")
        .expect("select menu bar status strip fixture");
    app.wait_for("App States (3 template icons)")
        .expect("expected status strip heading");
    for state in AppState::ALL {
        assert!(
            app.shows(state.icon_appearance().symbol_name),
            "expected AppState icon identifier {:?} in status strip",
            state.icon_appearance().symbol_name
        );
    }
    for flash in FlashStyle::ALL {
        assert!(
            app.shows(flash.label()),
            "expected FlashStyle label {:?} in status strip",
            flash.label()
        );
        assert!(
            app.shows(flash.appearance().symbol_name),
            "expected FlashStyle icon identifier {:?} in status strip",
            flash.appearance().symbol_name
        );
    }
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    let (light_strip_text, light_strip_background) = assert_text_contrast(
        app.screen(),
        "id:menu-bar-strip >> text:Slack",
        "id:menu-bar-strip",
        WCAG_AA_NORMAL,
        "Menu Bar Light strip label",
    );

    // Ready dropdown uses flat 4-group layout without Open Editor or Apps submenu.
    app.press("id:storybook-fixture-menu-bar-dropdown-ready")
        .expect("select ready dropdown fixture");
    app.wait_for("Manage Apps…")
        .expect("expected Manage Apps row");
    assert!(app.shows(AppState::Ready.label()));
    assert!(app.shows("Checking"));
    assert!(app.shows("Slack"));
    assert!(!app.shows("Open Editor"));
    assert!(!app.shows("Enable for Slack"));
    assert!(app.shows("Settings…"));
    assert!(app.shows("Quit Slacker"));
    assert!(has_layout_test_id(app.screen(), "menu-bar-checking-header"));
    assert!(has_layout_test_id(app.screen(), "menu-bar-manage-apps"));
    assert!(has_layout_test_id(app.screen(), "menu-bar-settings"));
    assert!(has_layout_test_id(app.screen(), "menu-bar-quit"));
    assert!(!has_layout_test_id(app.screen(), "menu-bar-apps-submenu"));
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    let a11y = accessibility_tree(app.screen(), None).expect("accessibility root should exist");
    assert_labeled_controls(&a11y);

    let (light_menu_text, light_menu_background) = assert_text_contrast(
        app.screen(),
        "id:menu-bar-state-line >> text:Ready",
        "id:menu-bar-dropdown",
        WCAG_AA_NORMAL,
        "Menu Bar Light dropdown state line",
    );

    // Toggle to Dark and verify colors adapt with valid contrast.
    app.press("id:storybook-theme-toggle")
        .expect("toggle to Dark theme");
    app.wait_for("Theme: Dark")
        .expect("expected Dark theme label");
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    let (dark_menu_text, dark_menu_background) = assert_text_contrast(
        app.screen(),
        "id:menu-bar-state-line >> text:Ready",
        "id:menu-bar-dropdown",
        WCAG_AA_NORMAL,
        "Menu Bar Dark dropdown state line",
    );
    let (dark_strip_text, dark_strip_background) = assert_text_contrast(
        app.screen(),
        "id:menu-bar-strip >> text:Slack",
        "id:menu-bar-strip",
        WCAG_AA_NORMAL,
        "Menu Bar Dark strip label",
    );
    assert_theme_differs(
        light_strip_background,
        dark_strip_background,
        "Menu bar strip background",
    );
    assert_theme_differs(light_strip_text, dark_strip_text, "Menu bar strip label");
    assert_theme_differs(
        light_menu_background,
        dark_menu_background,
        "Menu dropdown background",
    );
    assert_theme_differs(light_menu_text, dark_menu_text, "Menu dropdown state line");
}

#[test]
fn storybook_menu_bar_failure_and_browser_host_states_render_cleanly() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    // Browser enabled with readable website host.
    app.press("id:storybook-fixture-menu-bar-dropdown-browser-enabled")
        .expect("select browser enabled fixture");
    app.wait_for("github.com")
        .expect("expected active browser host row");
    assert!(app.shows("Google Chrome"));
    assert!(has_layout_test_id(app.screen(), "menu-bar-host-toggle"));
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    // Browser enabled with excluded host.
    app.press("id:storybook-fixture-menu-bar-dropdown-browser-host-excluded")
        .expect("select browser host excluded fixture");
    app.wait_for("docs.example.com")
        .expect("expected excluded browser host row");
    assert!(app.shows("Safari"));
    assert!(has_layout_test_id(app.screen(), "menu-bar-host-toggle"));
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    // Browser enabled on non-host page.
    app.press("id:storybook-fixture-menu-bar-dropdown-browser-non-host")
        .expect("select browser non-host fixture");
    app.wait_for(slacker_ui::NON_HOST_PAGE_LABEL)
        .expect("expected disabled non-host row");
    assert!(has_layout_test_id(app.screen(), "menu-bar-host-toggle"));
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    // Browser disabled hides host row.
    app.press("id:storybook-fixture-menu-bar-dropdown-browser-disabled")
        .expect("select browser disabled fixture");
    app.wait_for("Google Chrome")
        .expect("expected browser toggle");
    assert!(!has_layout_test_id(app.screen(), "menu-bar-host-toggle"));
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    // No external frontmost app shows disabled placeholder.
    app.press("id:storybook-fixture-menu-bar-dropdown-no-active-app")
        .expect("select no active app fixture");
    app.wait_for(slacker_ui::NO_ACTIVE_APP_LABEL)
        .expect("expected No active app placeholder");
    assert!(!has_layout_test_id(app.screen(), "menu-bar-host-toggle"));
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    // Highlights unavailable state.
    app.press("id:storybook-fixture-menu-bar-dropdown-highlights-unavailable")
        .expect("select highlights unavailable fixture");
    app.wait_for(AppState::HighlightsUnavailable.label())
        .expect("expected Highlights unavailable label");
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    // Accessibility needed state with last failure line.
    app.press("id:storybook-fixture-menu-bar-dropdown-accessibility")
        .expect("select accessibility dropdown fixture");
    app.wait_for(AppState::AccessibilityNeeded.label())
        .expect("expected Accessibility needed label");
    assert!(app.shows("Last failure: permission revoked"));
    assert!(app.shows(slacker_ui::NO_ACTIVE_APP_LABEL));
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    // Claude unconfigured state.
    app.press("id:storybook-fixture-menu-bar-dropdown-claude-unconfigured")
        .expect("select claude unconfigured fixture");
    app.wait_for(AppState::ClaudeNotConfigured.label())
        .expect("expected Claude not configured label");
    assert!(app.shows("Last failure: missing API key"));
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    // Apple Intelligence unavailable state.
    app.press("id:storybook-fixture-menu-bar-dropdown-apple-intelligence-unavailable")
        .expect("select apple intelligence unavailable fixture");
    app.wait_for(AppState::AppleIntelligenceUnavailable.label())
        .expect("expected Apple Intelligence unavailable label");
    assert!(app.shows("Last failure: model unavailable"));
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    // Check font scaling across min (12pt) and max (24pt).
    app.press("id:storybook-fixture-menu-bar-dropdown-ready")
        .expect("return to ready dropdown fixture");
    app.wait_for("Ready").expect("expected Ready state");
    app.press("id:storybook-font-decrease")
        .expect("step down font size");
    app.press("id:storybook-font-decrease")
        .expect("step down font size to 12pt");
    let min_scale = slacker_ui::UiTypeScale::new(slacker_ui::MIN_UI_FONT_SIZE);
    assert_font_pt(
        span_font_size(app.screen(), "id:menu-bar-state-line >> text:Ready"),
        min_scale.secondary(),
        "menu bar state line at 12pt base",
    );
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    for _ in 0..6 {
        app.press("id:storybook-font-increase")
            .expect("step up font size");
    }
    let max_scale = slacker_ui::UiTypeScale::new(slacker_ui::MAX_UI_FONT_SIZE);
    assert_font_pt(
        span_font_size(app.screen(), "id:menu-bar-state-line >> text:Ready"),
        max_scale.secondary(),
        "menu bar state line at 24pt base",
    );
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
}

fn span_font_size(screen: &nsh_testing::Screen, selector: &str) -> f32 {
    screen
        .span_style(selector)
        .unwrap_or_else(|err| panic!("failed to read span_style({selector:?}): {err}"))
        .font_size
        .0
}

fn assert_font_pt(actual: f32, expected: f32, label: &str) {
    assert!(
        (actual - expected).abs() <= LAYOUT_TOLERANCE,
        "{label}: expected {expected}pt, got {actual}pt"
    );
}

fn assert_chrome_font_scale_and_contrast(
    screen: &nsh_testing::Screen,
    size: nsh_core::geometry::Size<nsh_core::geometry::Points>,
    base_pt: f32,
    label: &str,
) {
    assert_font_pt(
        span_font_size(screen, "id:storybook-sidebar >> text:Slacker Storybook"),
        base_pt,
        &format!("{label} sidebar heading"),
    );
    assert_font_pt(
        span_font_size(screen, "id:storybook-toolbar >> text:No issues"),
        base_pt,
        &format!("{label} toolbar title"),
    );
    assert_font_pt(
        span_font_size(screen, "id:storybook-group-fix-panel >> text:Fix Panel"),
        base_pt * 0.75,
        &format!("{label} sidebar group heading"),
    );
    assert_font_pt(
        span_font_size(screen, "id:storybook-group-fix-panel >> text:▾"),
        base_pt * 0.75,
        &format!("{label} sidebar group chevron"),
    );
    assert_font_pt(
        span_font_size(screen, "id:storybook-event-log >> text:Host Actions"),
        base_pt * 0.875,
        &format!("{label} event log heading"),
    );
    assert_clean_layout(screen, size, &LayoutLintOptions::default());
    assert_text_contrast(
        screen,
        "id:storybook-sidebar >> text:Slacker Storybook",
        "id:storybook-sidebar",
        WCAG_AA_NORMAL,
        &format!("{label} sidebar heading"),
    );
    assert_text_contrast(
        screen,
        "id:storybook-toolbar >> text:No issues",
        "id:storybook-toolbar",
        WCAG_AA_NORMAL,
        &format!("{label} toolbar title"),
    );
}

#[derive(Clone, Copy)]
enum FontControlBounds {
    Middle,
    AtMin,
    AtMax,
}

fn assert_font_buttons_state(screen: &nsh_testing::Screen, bounds: FontControlBounds) {
    let a11y = accessibility_tree(screen, None).expect("accessibility root");
    let dec = find_accessibility_node(&a11y, AccessibilityRole::Button, "Decrease UI font size")
        .expect("decrease font size button should exist");
    let inc = find_accessibility_node(&a11y, AccessibilityRole::Button, "Increase UI font size")
        .expect("increase font size button should exist");
    let (dec_disabled, inc_disabled) = match bounds {
        FontControlBounds::Middle => (false, false),
        FontControlBounds::AtMin => (true, false),
        FontControlBounds::AtMax => (false, true),
    };
    assert_eq!(dec.disabled, dec_disabled, "decrease button disabled state");
    assert_eq!(inc.disabled, inc_disabled, "increase button disabled state");
}

fn assert_preview_ui_font_scale(
    app: &mut nsh_testing::Headless,
    size: nsh_core::geometry::Size<nsh_core::geometry::Points>,
    base_pt: f32,
    label: &str,
) {
    let scale = UiTypeScale::new(base_pt);

    // Chrome scale check on initial Active Editor Overlay fixture.
    app.press("id:storybook-fixture-overlay-no-issues")
        .expect("select initial overlay fixture");
    app.wait_for("Notes — Draft")
        .expect("expected initial overlay fixture rendered");
    assert_chrome_font_scale_and_contrast(
        app.screen(),
        size,
        DEFAULT_UI_FONT_SIZE,
        &format!("{label} chrome on overlay"),
    );

    // FixPanel preview
    app.press("id:storybook-fixture-fix-panel-mention-guard")
        .expect("select fix panel mention guard fixture");
    app.wait_for("Mention protected")
        .expect("expected fix panel fixture rendered");
    assert_font_pt(
        span_font_size(app.screen(), "id:fix-panel-meta >> text:Mention protected"),
        scale.meta(),
        &format!("{label} fix panel meta label"),
    );
    assert_font_pt(
        span_font_size(app.screen(), "id:fix-panel-body >> text:Hi @alice"),
        scale.body(),
        &format!("{label} fix panel body"),
    );
    assert_font_pt(
        span_font_size(app.screen(), "id:fix-panel-dismiss >> text:×"),
        scale.body(),
        &format!("{label} fix panel close button"),
    );

    // Settings preview
    app.press("id:storybook-fixture-settings-default-general")
        .expect("select settings default general fixture");
    app.wait_for(SettingsSection::General.placeholder_heading())
        .expect("expected settings fixture rendered");
    assert_font_pt(
        span_font_size(app.screen(), "id:settings-sidebar >> text:Slacker"),
        scale.heading(),
        &format!("{label} settings sidebar brand"),
    );
    assert_font_pt(
        span_font_size(app.screen(), "id:settings-content >> text:/^General$/"),
        scale.title(),
        &format!("{label} settings content title"),
    );
    assert_font_pt(
        span_font_size(
            app.screen(),
            "id:settings-content >> text:General preferences plug in here",
        ),
        scale.body(),
        &format!("{label} settings placeholder heading"),
    );

    // Restore initial overlay fixture so toolbar title matches "No issues" for subsequent assertions.
    app.press("id:storybook-fixture-overlay-no-issues")
        .expect("restore initial overlay fixture");
    app.wait_for("Notes — Draft")
        .expect("expected initial overlay fixture restored");
}

#[test]
fn storybook_font_size_controls_scale_native_ui_without_affecting_chrome() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    assert_preview_ui_font_scale(
        &mut app,
        size,
        StorybookState::DEFAULT_FONT_SIZE,
        "Storybook default UI font",
    );
    assert_font_buttons_state(app.screen(), FontControlBounds::Middle);
    assert_labeled_controls(&accessibility_tree(app.screen(), None).expect("default a11y root"));

    for _ in 0..2 {
        app.press("id:storybook-font-decrease")
            .expect("decrease button should be pressable above minimum");
    }
    assert_preview_ui_font_scale(
        &mut app,
        size,
        StorybookState::MIN_FONT_SIZE,
        "Storybook min UI font",
    );
    assert_font_buttons_state(app.screen(), FontControlBounds::AtMin);
    assert!(
        app.press("id:storybook-font-decrease").is_err(),
        "pressing disabled decrease button at min bound should fail"
    );

    for _ in 0..6 {
        app.press("id:storybook-font-increase")
            .expect("increase button should be pressable below maximum");
    }
    assert_preview_ui_font_scale(
        &mut app,
        size,
        StorybookState::MAX_FONT_SIZE,
        "Storybook max UI font",
    );
    assert_font_buttons_state(app.screen(), FontControlBounds::AtMax);
    assert!(
        app.press("id:storybook-font-increase").is_err(),
        "pressing disabled increase button at max bound should fail"
    );
}

#[test]
fn storybook_all_fixtures_fit_cleanly_at_max_font_size() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    for _ in 0..4 {
        app.press("id:storybook-font-increase")
            .expect("step font size up to maximum");
    }
    assert_font_buttons_state(app.screen(), FontControlBounds::AtMax);

    app.press("id:storybook-theme-toggle")
        .expect("toggle to Dark theme at max font size");
    app.wait_for("Theme: Dark")
        .expect("expected Dark theme label at max font size");
    assert_chrome_font_scale_and_contrast(
        app.screen(),
        size,
        DEFAULT_UI_FONT_SIZE,
        "Storybook Dark chrome at max UI font",
    );

    let total = all_fixtures().len();
    for idx in 0..total {
        app.wait_for(&format!("{} / {total}", idx + 1))
            .expect("expected toolbar position updated at max font size");
        assert_clean_storybook_layout(app.screen(), size);
        if idx + 1 < total {
            app.press("id:storybook-next")
                .expect("press Next button at max font size");
        }
    }
}

fn assert_popup_diff_font_scale(screen: &nsh_testing::Screen, scale: UiTypeScale, label: &str) {
    for (selector, what) in [
        ("id:fix-panel-original", "original"),
        ("id:fix-panel-replacement", "replacement"),
    ] {
        assert_font_pt(
            span_font_size(screen, &format!("id:overlay-popup-container >> {selector}")),
            scale.body(),
            &format!("{label} anchored fix panel {what}"),
        );
    }
}

fn assert_overlay_preview_font_scale(
    app: &mut nsh_testing::Headless,
    size: nsh_core::geometry::Size<nsh_core::geometry::Points>,
    base_pt: f32,
    label: &str,
) {
    let scale = UiTypeScale::new(base_pt);

    app.press("id:storybook-fixture-overlay-popup-replace")
        .expect("select overlay popup replace fixture");
    app.wait_for("Popup above span")
        .expect("expected above-anchored overlay popup rendered");
    assert_font_pt(
        span_font_size(app.screen(), "id:overlay-app-chrome >> text:Notes — Draft"),
        scale.secondary(),
        &format!("{label} overlay chrome title"),
    );
    assert_font_pt(
        span_font_size(
            app.screen(),
            "id:overlay-chrome-status >> text:Popup above span",
        ),
        scale.meta(),
        &format!("{label} overlay chrome status"),
    );
    assert_font_pt(
        span_font_size(
            app.screen(),
            "id:overlay-target-field >> text:Please review",
        ),
        scale.body(),
        &format!("{label} overlay field plain text"),
    );
    assert_font_pt(
        span_font_size(app.screen(), "id:overlay-underline-0 >> text:teh"),
        scale.body(),
        &format!("{label} overlay underlined text"),
    );
    assert_font_pt(
        span_font_size(app.screen(), "id:overlay-popup-container >> text:Spelling"),
        scale.meta(),
        &format!("{label} anchored fix panel meta"),
    );
    assert_popup_diff_font_scale(app.screen(), scale, label);
    assert_font_pt(
        span_font_size(app.screen(), "id:overlay-popup-container >> text:×"),
        scale.body(),
        &format!("{label} anchored fix panel close button"),
    );
    assert_clean_storybook_layout(app.screen(), size);

    app.press("id:storybook-fixture-overlay-rich-draft")
        .expect("select overlay rich draft fixture");
    app.wait_for("@alice")
        .expect("expected rich draft mention chip rendered");
    assert_font_pt(
        span_font_size(app.screen(), "id:overlay-mention >> text:@alice"),
        scale.secondary(),
        &format!("{label} overlay mention chip"),
    );
    assert_font_pt(
        span_font_size(
            app.screen(),
            "id:overlay-attachment >> text:overlay-spec.pdf",
        ),
        scale.secondary(),
        &format!("{label} overlay attachment chip"),
    );
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    app.press("id:storybook-fixture-overlay-popup-flipped-below")
        .expect("select overlay flipped-below popup fixture");
    app.wait_for("Popup flipped below span")
        .expect("expected flipped-below overlay popup rendered");
    assert_font_pt(
        span_font_size(app.screen(), "id:overlay-popup-container >> text:Spelling"),
        scale.meta(),
        &format!("{label} flipped-below fix panel meta"),
    );
    assert_font_pt(
        span_font_size(
            app.screen(),
            "id:overlay-popup-container >> id:fix-panel-original",
        ),
        scale.body(),
        &format!("{label} flipped-below fix panel original"),
    );
    assert_clean_storybook_layout(app.screen(), size);

    assert_font_pt(
        span_font_size(
            app.screen(),
            "id:storybook-sidebar >> text:Slacker Storybook",
        ),
        DEFAULT_UI_FONT_SIZE,
        &format!("{label} storybook sidebar heading stays fixed"),
    );
}

#[test]
fn storybook_font_size_controls_scale_active_editor_overlay_preview() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    assert_overlay_preview_font_scale(
        &mut app,
        size,
        StorybookState::DEFAULT_FONT_SIZE,
        "Overlay default UI font",
    );

    for _ in 0..2 {
        app.press("id:storybook-font-decrease")
            .expect("decrease font size to minimum");
    }
    assert_font_buttons_state(app.screen(), FontControlBounds::AtMin);
    assert_overlay_preview_font_scale(
        &mut app,
        size,
        StorybookState::MIN_FONT_SIZE,
        "Overlay min UI font",
    );

    for _ in 0..6 {
        app.press("id:storybook-font-increase")
            .expect("increase font size to maximum");
    }
    assert_font_buttons_state(app.screen(), FontControlBounds::AtMax);
    assert_overlay_preview_font_scale(
        &mut app,
        size,
        StorybookState::MAX_FONT_SIZE,
        "Overlay max UI font",
    );
}

#[derive(Clone, Copy)]
enum SectionState {
    Expanded,
    Collapsed,
}

fn assert_group_header_state(
    screen: &nsh_testing::Screen,
    surface: FixtureSurface,
    expected: SectionState,
) {
    let header_id = format!("id:storybook-group-{}", surface.id());
    let (expanded, state_word) = match expected {
        SectionState::Expanded => (true, "expanded"),
        SectionState::Collapsed => (false, "collapsed"),
    };
    let node = screen
        .accessibility(Some(&header_id))
        .expect("query group header accessibility")
        .expect("group header accessibility node should exist");
    assert_eq!(
        node.role,
        Some(nsh_core::AccessibilityRole::Button),
        "expected button role for {surface:?} group header"
    );
    assert_eq!(
        node.expanded,
        Some(expanded),
        "expected expanded={expanded} for {surface:?} group header"
    );
    assert_eq!(
        node.label.as_deref(),
        Some(format!("{} section, {state_word}", surface.title()).as_str()),
        "expected {state_word} accessible label for {surface:?}"
    );
}

fn has_layout_test_id(screen: &nsh_testing::Screen, test_id: &str) -> bool {
    screen
        .layout_nodes()
        .iter()
        .any(|node| node.test_id.as_deref() == Some(test_id))
}

#[test]
fn storybook_sidebar_sections_collapse_expand_and_contrast() {
    let size = storybook_viewport();
    let fixtures = all_fixtures();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    // Every surface group starts expanded with stable test_id, disclosure chevron, and a11y state.
    for surface in FixtureSurface::ALL {
        assert_group_header_state(app.screen(), surface, SectionState::Expanded);
    }

    let (light_header_text, light_header_bg) = assert_text_contrast(
        app.screen(),
        "id:storybook-group-active-editor-overlay >> text:Active Editor Overlay",
        "id:storybook-group-active-editor-overlay",
        WCAG_AA_NORMAL,
        "Storybook Light sidebar group header",
    );

    // Collapse the Active Editor Overlay section and confirm its fixtures disappear.
    let overlay_fixture_id = fixtures
        .iter()
        .find(|f| f.group == FixtureSurface::ActiveEditorOverlay)
        .expect("overlay fixture should exist")
        .id;
    let overlay_row_id = format!("storybook-fixture-{overlay_fixture_id}");
    assert!(
        has_layout_test_id(app.screen(), &overlay_row_id),
        "expected overlay fixture row visible before collapsing"
    );

    app.press("id:storybook-group-active-editor-overlay")
        .expect("press Active Editor Overlay group header to collapse");
    app.wait_for("▸")
        .expect("expected collapsed disclosure chevron rendered");
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
    assert_group_header_state(
        app.screen(),
        FixtureSurface::ActiveEditorOverlay,
        SectionState::Collapsed,
    );
    assert!(
        !has_layout_test_id(app.screen(), &overlay_row_id),
        "expected overlay fixture row hidden after collapsing"
    );

    let a11y_light = accessibility_tree(app.screen(), None).expect("light a11y root");
    assert_labeled_controls(&a11y_light);

    // Stepping forward within the collapsed Active Editor Overlay section auto-expands it.
    app.press("id:storybook-next")
        .expect("step next into collapsed Active Editor Overlay section");
    app.wait_for(&format!("2 / {}", fixtures.len()))
        .expect("expected position updated to second fixture");
    assert_group_header_state(
        app.screen(),
        FixtureSurface::ActiveEditorOverlay,
        SectionState::Expanded,
    );
    assert!(
        has_layout_test_id(app.screen(), &overlay_row_id),
        "expected overlay fixture row visible again after auto-expand"
    );
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    // Manually collapse and re-expand the Settings section via the header button.
    let settings_row_id = "storybook-fixture-settings-default-general";
    app.press("id:storybook-group-settings")
        .expect("press Settings group header to collapse");
    assert!(
        !has_layout_test_id(app.screen(), settings_row_id),
        "expected Settings fixture row hidden after collapsing"
    );
    app.press("id:storybook-group-settings")
        .expect("press Settings group header to re-expand");
    assert!(
        has_layout_test_id(app.screen(), settings_row_id),
        "expected Settings fixture row visible after re-expanding"
    );

    // Toggle theme to Dark and verify group header contrast and distinct colors.
    app.press("id:storybook-theme-toggle")
        .expect("toggle to Dark theme");
    app.wait_for("Theme: Dark")
        .expect("expected Dark theme label");
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    let (dark_header_text, dark_header_bg) = assert_text_contrast(
        app.screen(),
        "id:storybook-group-active-editor-overlay >> text:Active Editor Overlay",
        "id:storybook-group-active-editor-overlay",
        WCAG_AA_NORMAL,
        "Storybook Dark sidebar group header",
    );
    assert_theme_differs(
        light_header_text,
        dark_header_text,
        "Storybook sidebar group header text",
    );
    assert_theme_differs(
        light_header_bg,
        dark_header_bg,
        "Storybook sidebar group header background",
    );
}

#[test]
fn storybook_sidebar_auto_expands_collapsed_section_on_keyboard_wrap() {
    let fixtures = all_fixtures();
    let mut mac_app = start_core_text_macos_windowed::<StorybookView>(
        storybook_viewport(),
        ColorScheme::Light,
        HostChannel::new(),
    );
    mac_app
        .press("id:storybook-group-settings")
        .expect("collapse Settings section");
    assert_group_header_state(
        mac_app.screen(),
        FixtureSurface::Settings,
        SectionState::Collapsed,
    );

    mac_app
        .press_key("alt+up")
        .expect("alt+up wraps to last fixture in Settings section");
    mac_app
        .wait_for(&format!("{} / {}", fixtures.len(), fixtures.len()))
        .expect("expected wrapped position on last fixture");
    assert_group_header_state(
        mac_app.screen(),
        FixtureSurface::Settings,
        SectionState::Expanded,
    );
}

#[test]
fn storybook_state_select_index_and_id_respect_bounds_and_expand_collapsed_groups() {
    let fixtures = all_fixtures();
    let total = fixtures.len();
    let mut state = StorybookState::new(fixtures, nsh_core::platform::Appearance::Light);

    assert!(state.toggle_surface_collapsed(FixtureSurface::MenuBar));
    assert!(!state.select_index(total + 10));
    assert!(
        state.is_surface_collapsed(FixtureSurface::MenuBar),
        "out-of-bounds select_index must not expand unrelated surface"
    );
    assert!(!state.select_id("nonexistent-fixture"));
    assert!(state.is_surface_collapsed(FixtureSurface::MenuBar));
}

fn assert_sidebar_row_visible(screen: &nsh_testing::Screen, fixture_id: &str, context: &str) {
    let nodes = screen.layout_nodes();
    let scroll = find_layout_node(&nodes, "storybook-sidebar-scroll").bounds;
    let row = find_layout_node(&nodes, &format!("storybook-fixture-{fixture_id}")).bounds;
    assert!(
        row.top().0 >= scroll.top().0 - LAYOUT_TOLERANCE
            && row.bottom().0 <= scroll.bottom().0 + LAYOUT_TOLERANCE,
        "{context}: expected sidebar row {fixture_id:?} visible within scroll viewport: scroll={scroll:?}, row={row:?}"
    );
}

#[test]
fn storybook_sidebar_scrolls_active_fixture_into_view_without_unnecessary_jumps() {
    let fixtures = all_fixtures();
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    let first_id = fixtures[0].id;
    assert_sidebar_row_visible(app.screen(), first_id, "initial fixture 0");
    let first_top_before = find_layout_node(
        &app.screen().layout_nodes(),
        &format!("storybook-fixture-{first_id}"),
    )
    .bounds
    .top()
    .0;

    // Stepping to an already-visible fixture must not jump the sidebar scroll position.
    app.press("id:storybook-next")
        .expect("step to already-visible fixture 1");
    app.wait_for(&format!("2 / {}", fixtures.len()))
        .expect("expected position updated to 2");
    assert_sidebar_row_visible(app.screen(), fixtures[1].id, "already-visible fixture 1");
    let first_top_after = find_layout_node(
        &app.screen().layout_nodes(),
        &format!("storybook-fixture-{first_id}"),
    )
    .bounds
    .top()
    .0;
    assert!(
        (first_top_after - first_top_before).abs() <= LAYOUT_TOLERANCE,
        "expected no unnecessary scroll when stepping to visible row: before={first_top_before}, after={first_top_after}"
    );

    // Stepping through every fixture keeps the active row visible and scrolls down.
    for (idx, fixture) in fixtures.iter().enumerate().skip(2) {
        app.press("id:storybook-next")
            .expect("press Next to advance fixture");
        app.wait_for(&format!("{} / {}", idx + 1, fixtures.len()))
            .expect("expected position updated while stepping");
        assert_sidebar_row_visible(
            app.screen(),
            fixture.id,
            &format!("stepped to fixture {idx}"),
        );
    }

    let first_top_at_end = find_layout_node(
        &app.screen().layout_nodes(),
        &format!("storybook-fixture-{first_id}"),
    )
    .bounds
    .top()
    .0;
    assert!(
        first_top_at_end < first_top_before - LAYOUT_TOLERANCE,
        "expected sidebar to have scrolled down by final fixture: initial={first_top_before}, at_end={first_top_at_end}"
    );

    // Wrapping back to fixture 0 reveals both fixture 0 and its top group header.
    app.press("id:storybook-next")
        .expect("press Next at end to wrap to fixture 0");
    app.wait_for(&format!("1 / {}", fixtures.len()))
        .expect("expected wrap back to position 1");
    assert_sidebar_row_visible(app.screen(), first_id, "wrapped to fixture 0");
    let wrap_nodes = app.screen().layout_nodes();
    let wrap_scroll = find_layout_node(&wrap_nodes, "storybook-sidebar-scroll").bounds;
    let top_header = find_layout_node(&wrap_nodes, "storybook-group-active-editor-overlay").bounds;
    assert!(
        top_header.top().0 >= wrap_scroll.top().0 - LAYOUT_TOLERANCE,
        "expected top group header visible after wrapping to fixture 0: scroll={wrap_scroll:?}, header={top_header:?}"
    );

    // Manual scrolling stays put until the user steps again.
    app.scroll("id:storybook-sidebar-scroll", Points(300.0))
        .expect("manually scroll sidebar down");
    let scrolled_nodes = app.screen().layout_nodes();
    let scrolled_viewport = find_layout_node(&scrolled_nodes, "storybook-sidebar-scroll").bounds;
    let first_after_manual_scroll =
        find_layout_node(&scrolled_nodes, &format!("storybook-fixture-{first_id}")).bounds;
    assert!(
        first_after_manual_scroll.bottom().0 <= scrolled_viewport.top().0 + LAYOUT_TOLERANCE,
        "expected manual scroll to move fixture 0 above viewport without snapping back: scroll={scrolled_viewport:?}, row={first_after_manual_scroll:?}"
    );

    app.press("id:storybook-next")
        .expect("step to fixture 1 after manual scroll");
    app.wait_for(&format!("2 / {}", fixtures.len()))
        .expect("expected position updated to 2 after manual scroll");
    assert_sidebar_row_visible(
        app.screen(),
        fixtures[1].id,
        "fixture 1 revealed after manual scroll",
    );
}

#[test]
fn storybook_sidebar_keyboard_wrap_and_auto_expand_scroll_into_view() {
    let fixtures = all_fixtures();
    let last_id = fixtures.last().expect("fixtures non-empty").id;
    let first_id = fixtures[0].id;
    let mut mac_app = start_core_text_macos_windowed::<StorybookView>(
        storybook_viewport(),
        ColorScheme::Light,
        HostChannel::new(),
    );

    mac_app
        .press("id:storybook-group-settings")
        .expect("collapse Settings section");
    assert_group_header_state(
        mac_app.screen(),
        FixtureSurface::Settings,
        SectionState::Collapsed,
    );

    mac_app
        .press_key("alt+up")
        .expect("alt+up wraps to last fixture in collapsed Settings section");
    mac_app
        .wait_for(&format!("{} / {}", fixtures.len(), fixtures.len()))
        .expect("expected wrapped position on last fixture");
    assert_group_header_state(
        mac_app.screen(),
        FixtureSurface::Settings,
        SectionState::Expanded,
    );
    assert_sidebar_row_visible(
        mac_app.screen(),
        last_id,
        "wrapped to auto-expanded Settings last fixture",
    );

    mac_app
        .press_key("alt+down")
        .expect("alt+down wraps back to fixture 0");
    mac_app
        .wait_for(&format!("1 / {}", fixtures.len()))
        .expect("expected wrapped position back on fixture 0");
    assert_sidebar_row_visible(mac_app.screen(), first_id, "wrapped back to fixture 0");
}

fn assert_copy_id_button_a11y(screen: &nsh_testing::Screen, expected_label: &str, context: &str) {
    let node = screen
        .accessibility(Some("id:storybook-copy-id"))
        .expect("query Copy ID accessibility")
        .expect("Copy ID accessibility node should exist");
    assert_eq!(
        node.role,
        Some(AccessibilityRole::Button),
        "{context}: expected Copy ID control to expose button role"
    );
    assert_eq!(
        node.label.as_deref(),
        Some(expected_label),
        "{context}: unexpected Copy ID accessible label"
    );
}

#[test]
fn storybook_toolbar_copies_active_fixture_id_with_feedback_contrast_and_layout() {
    let size = storybook_viewport();
    let root = Root::of::<StorybookView>().capabilities(harness_capabilities());
    let mut app =
        start_core_text_desktop_manual_clock(root, size, ColorScheme::Light, HostChannel::new());

    assert!(
        app.shows("Copy ID: overlay-no-issues"),
        "expected Copy ID button to show active fixture ID initially"
    );
    assert_copy_id_button_a11y(
        app.screen(),
        "Copy fixture ID overlay-no-issues",
        "initial state",
    );
    assert_text_contrast(
        app.screen(),
        "id:storybook-copy-id >> text:Copy ID: overlay-no-issues",
        "id:storybook-copy-id",
        WCAG_AA_NORMAL,
        "Storybook Light Copy ID button",
    );
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    app.press("id:storybook-copy-id")
        .expect("press Copy ID button");
    app.wait_for("Copied: overlay-no-issues")
        .expect("expected Copied confirmation label");
    app.wait_for(STORYBOOK_POST_COPY_ID)
        .expect("expected storybook.copy_id logged in host action log");
    assert_eq!(
        app.screen().clipboard(),
        Some("overlay-no-issues"),
        "expected clipboard to receive initial fixture ID"
    );
    assert_copy_id_button_a11y(
        app.screen(),
        "Copied fixture ID overlay-no-issues",
        "after copy",
    );
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    app.fast_forward(Duration::from_millis(1600))
        .expect("fast-forward past Copy ID confirmation timeout");
    app.wait_for("Copy ID: overlay-no-issues")
        .expect("expected Copy ID label restored after timeout");
    assert_copy_id_button_a11y(
        app.screen(),
        "Copy fixture ID overlay-no-issues",
        "after timeout",
    );

    // Switch fixture, copy new ID, then switch again before timeout to confirm feedback clears.
    app.press("id:storybook-fixture-overlay-rich-draft")
        .expect("select overlay-rich-draft fixture");
    app.wait_for("Copy ID: overlay-rich-draft")
        .expect("expected Copy ID button updated for overlay-rich-draft");
    app.press("id:storybook-copy-id")
        .expect("press Copy ID for overlay-rich-draft");
    app.wait_for("Copied: overlay-rich-draft")
        .expect("expected Copied confirmation for overlay-rich-draft");
    assert_eq!(
        app.screen().clipboard(),
        Some("overlay-rich-draft"),
        "expected clipboard updated to overlay-rich-draft"
    );

    app.press("id:storybook-fixture-fix-panel-mention-guard")
        .expect("switch to fix-panel-mention-guard before timeout");
    app.wait_for("Copy ID: fix-panel-mention-guard")
        .expect("expected switching fixture to clear Copied feedback immediately");

    let (light_text, light_surface) = assert_text_contrast(
        app.screen(),
        "id:storybook-copy-id >> text:Copy ID: fix-panel-mention-guard",
        "id:storybook-copy-id",
        WCAG_AA_NORMAL,
        "Storybook Light Copy ID button on mention guard",
    );

    app.press("id:storybook-theme-toggle")
        .expect("toggle to Dark theme");
    app.wait_for("Theme: Dark")
        .expect("expected Dark theme label");
    let (dark_text, dark_surface) = assert_text_contrast(
        app.screen(),
        "id:storybook-copy-id >> text:Copy ID: fix-panel-mention-guard",
        "id:storybook-copy-id",
        WCAG_AA_NORMAL,
        "Storybook Dark Copy ID button on mention guard",
    );
    assert_theme_differs(light_text, dark_text, "Storybook Copy ID foreground");
    assert_theme_differs(light_surface, dark_surface, "Storybook Copy ID background");
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
}

#[test]
fn storybook_overlay_palette_and_placeholder_hint() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    // Multi-category underline palette: Spelling (coral-red), Grammar (blue), Clarity (green).
    app.press("id:storybook-fixture-overlay-multiple-underlines")
        .expect("select multiple underlines fixture");
    app.wait_for("Notes — Quarterly Update")
        .expect("expected multiple underlines chrome title");
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    for (bar_id, expected_hex, label) in [
        (
            "id:overlay-underline-bar-0",
            UNDERLINE_SPELLING_RGBA_HEX,
            "spelling coral-red",
        ),
        (
            "id:overlay-underline-bar-1",
            UNDERLINE_GRAMMAR_RGBA_HEX,
            "grammar blue",
        ),
        (
            "id:overlay-underline-bar-2",
            UNDERLINE_CLARITY_RGBA_HEX,
            "clarity green",
        ),
    ] {
        let actual = app
            .screen()
            .view_style(bar_id)
            .expect("read underline bar style")
            .and_then(|s| s.background_color)
            .expect("underline bar should have background color");
        assert_eq!(
            actual, expected_hex,
            "{label}: expected #{expected_hex:08x}, got #{actual:08x}"
        );
    }

    // Placeholder hint fixture: treated as empty (zero underlines, zero buttons in field).
    app.press("id:storybook-fixture-overlay-placeholder-hint")
        .expect("select placeholder hint fixture");
    app.wait_for("Ask Gemini")
        .expect("expected placeholder hint text rendered");
    assert!(app.shows("No issues"), "expected No issues status");
    assert!(
        !has_layout_test_id(app.screen(), "overlay-underline-bar-0"),
        "placeholder fixture must render zero underlines"
    );
    assert!(
        !has_layout_test_id(app.screen(), "overlay-popup-container"),
        "placeholder fixture must render no popup"
    );
    let placeholder_a11y = accessibility_tree(app.screen(), Some("id:overlay-target-field"))
        .expect("placeholder target field accessibility tree");
    for node in slacker_test::collect_accessibility_nodes(&placeholder_a11y) {
        assert_ne!(
            node.role,
            Some(AccessibilityRole::Button),
            "placeholder target field must contain zero buttons, found {:?}",
            node.name
        );
    }
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
}

#[test]
fn storybook_overlay_hotkey_keyboard_and_ai_rewrite() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    // Hotkey keyboard navigation fixture: FixPanel opens above first underline with choices.
    app.press("id:storybook-fixture-overlay-hotkey-keyboard")
        .expect("select hotkey keyboard fixture");
    app.wait_for("Popup above span")
        .expect("expected hotkey keyboard popup above first underline");
    assert!(
        app.shows("Spelling · \"recieve\""),
        "expected dictionary choices metadata in hotkey keyboard fixture"
    );
    assert_clean_storybook_layout(app.screen(), size);
    assert_popup_anchored_above_span(
        app.screen(),
        "overlay-underline-0",
        "overlay-hotkey-keyboard",
    );

    // Hotkey inline AI rewrite fixture: FixPanel opens in AI Rewrite mode above selection.
    app.press("id:storybook-fixture-overlay-hotkey-ai-rewrite")
        .expect("select hotkey inline AI rewrite fixture");
    app.wait_for("AI Rewrite")
        .expect("expected AI Rewrite metadata in inline rewrite fixture");
    assert!(
        has_layout_test_id(app.screen(), "fix-panel-next-variant"),
        "expected variant navigation controls in AI Rewrite fixture"
    );
    assert_clean_storybook_layout(app.screen(), size);
    assert_popup_anchored_above_span(
        app.screen(),
        "overlay-selected-0",
        "overlay-hotkey-ai-rewrite",
    );

    // Toggle Dark theme and verify layout & contrast remain clean on AI rewrite fixture.
    app.press("id:storybook-theme-toggle")
        .expect("toggle to Dark theme");
    app.wait_for("Theme: Dark")
        .expect("expected Dark theme label");
    assert_clean_storybook_layout(app.screen(), size);
    assert_text_contrast(
        app.screen(),
        "id:overlay-selected-0 >> text:We should schedule",
        "id:overlay-selected-0",
        WCAG_AA_NORMAL,
        "Overlay Dark selected text",
    );
}

#[test]
fn storybook_overlay_hotkey_keyboard_navigation_and_reset() {
    let size = storybook_viewport();
    let mut app = start_core_text_macos_windowed::<StorybookView>(
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    app.press("id:storybook-fixture-overlay-hotkey-keyboard")
        .expect("select hotkey keyboard fixture");
    app.wait_for("Popup above span")
        .expect("expected hotkey popup above first underline");

    // Down/Up wrap across dictionary choices without stepping Storybook fixtures.
    app.press_key("down").expect("down steps dictionary choice");
    app.press_key("up")
        .expect("up steps dictionary choice back to 0");
    app.press_key("up")
        .expect("up wraps dictionary choice to 'deceive'");
    assert!(
        app.shows("Notes — Quarterly Update"),
        "Up/Down must keep focus on hotkey keyboard fixture"
    );

    // Right/Left wrap across unresolved underlines and re-anchor the popup.
    app.press_key("right").expect("right moves to span 1");
    app.wait_for("very")
        .expect("expected insertion suggestion 'very' on span 1");
    app.press_key("left").expect("left moves back to span 0");
    app.wait_for("Spelling · \"recieve\"")
        .expect("expected dictionary choices metadata back on span 0");
    app.press_key("up")
        .expect("up wraps dictionary choice to 'deceive' after re-anchor");

    // Enter applies chosen replacement ('deceive') and advances to span 1.
    app.press_key("enter").expect("enter applies 'deceive'");
    app.wait_for("deceive")
        .expect("expected applied text 'deceive' rendered in field");
    app.wait_for("very")
        .expect("expected popup to advance to span 1");
    assert!(
        !has_layout_test_id(app.screen(), "overlay-underline-bar-0"),
        "resolved span 0 underline bar must disappear"
    );

    // Backspace soft-ignores span 1 and advances to span 2.
    app.press_key("backspace")
        .expect("backspace ignores span 1");
    app.wait_for("Suggestion")
        .expect("expected popup to remain open on span 2");
    assert!(
        !has_layout_test_id(app.screen(), "overlay-underline-bar-1"),
        "ignored span 1 underline bar must disappear"
    );

    // Esc dismisses while keeping span 2 underline visible; Ctrl+Alt+G re-opens it.
    app.press_key("escape").expect("escape dismisses popup");
    app.wait_for("Popup dismissed")
        .expect("expected Popup dismissed status");
    assert!(
        has_layout_test_id(app.screen(), "overlay-underline-bar-2"),
        "span 2 underline bar must stay visible after Esc"
    );
    app.press_key("ctrl+alt+g")
        .expect("ctrl+alt+g re-opens remaining span 2");
    app.wait_for("Popup above span")
        .expect("expected span 2 popup re-opened");
    assert!(
        app.shows("Suggestion"),
        "expected span 2 suggestion metadata after re-trigger"
    );

    // Delete soft-ignores final span 2 and closes with 'All resolved'.
    app.press_key("delete").expect("delete ignores final span");
    app.wait_for("All resolved")
        .expect("expected All resolved status after final span");
    assert!(
        !has_layout_test_id(app.screen(), "overlay-underline-bar-2"),
        "all underline bars must disappear once resolved"
    );

    // Reset button restores all 3 spans and re-opens popup on span 0.
    app.press("id:overlay-hotkey-reset")
        .expect("press reset button");
    app.wait_for("Spelling · \"recieve\"")
        .expect("expected reset to restore span 0 popup");
    for bar_id in [
        "overlay-underline-bar-0",
        "overlay-underline-bar-1",
        "overlay-underline-bar-2",
    ] {
        assert!(
            has_layout_test_id(app.screen(), bar_id),
            "expected {bar_id} restored after reset"
        );
    }
    assert_clean_storybook_layout(app.screen(), size);
    let root_a11y = accessibility_tree(app.screen(), None).expect("storybook accessibility tree");
    assert_labeled_controls(&root_a11y);

    // After closing via Esc, Down resumes Storybook fixture stepping.
    app.press_key("escape").expect("escape closes popup");
    app.wait_for("Popup dismissed")
        .expect("expected popup closed before stepping fixture");
    app.press_key("down")
        .expect("down resumes stepping to next Storybook fixture");
    app.wait_for("Notes — Proposal")
        .expect("expected Storybook to advance to overlay-hotkey-ai-rewrite");
}

#[test]
fn storybook_overlay_hotkey_ai_rewrite_keyboard_flow() {
    let size = storybook_viewport();
    let mut app = start_core_text_macos_windowed::<StorybookView>(
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    app.press("id:storybook-fixture-overlay-hotkey-ai-rewrite")
        .expect("select hotkey AI rewrite fixture");
    app.wait_for("AI Rewrite")
        .expect("expected AI Rewrite popup");

    // Left/Right are no-ops; Up is bounded at variant 0; Down moves to variant 1.
    app.press_key("left").expect("left is a no-op");
    app.press_key("right").expect("right is a no-op");
    app.press_key("up").expect("up stays bounded at variant 0");
    app.wait_for("We should schedule a quick meeting Let's meet briefly to discuss. review this.")
        .expect("expected variant 0 word-diff text");
    app.press_key("down").expect("down steps to variant 1");
    app.wait_for("We should schedule a quick meeting Can we meet briefly to discuss. discuss?")
        .expect("expected variant 1 word-diff text");

    // Enter applies variant 1 and replaces the selected text cleanly.
    app.press_key("enter").expect("enter applies variant 1");
    app.wait_for("All resolved")
        .expect("expected All resolved after applying rewrite");
    assert!(
        !has_layout_test_id(app.screen(), "overlay-selected-0"),
        "selected highlight must be replaced with plain applied text"
    );
    assert!(
        app.shows("Can we meet briefly to discuss?"),
        "applied rewrite text must remain visible in field"
    );

    // Reset button restores original selection and opens popup back at variant 0.
    app.press("id:overlay-hotkey-reset")
        .expect("press reset on AI rewrite fixture");
    app.wait_for("We should schedule a quick meeting Let's meet briefly to discuss. review this.")
        .expect("expected reset to restore variant 0");
    assert!(
        has_layout_test_id(app.screen(), "overlay-selected-0"),
        "original selected span must return after reset"
    );

    // Verify Light/Dark contrast and theme difference on the reset button.
    let (light_text, light_surface) = assert_text_contrast(
        app.screen(),
        "id:overlay-hotkey-reset >> text:Reset",
        "id:overlay-hotkey-reset",
        WCAG_AA_NORMAL,
        "Light hotkey reset button",
    );

    app.press("id:storybook-theme-toggle")
        .expect("toggle to Dark theme");
    app.wait_for("Theme: Dark")
        .expect("expected Dark theme label");
    let (dark_text, dark_surface) = assert_text_contrast(
        app.screen(),
        "id:overlay-hotkey-reset >> text:Reset",
        "id:overlay-hotkey-reset",
        WCAG_AA_NORMAL,
        "Dark hotkey reset button",
    );
    assert_theme_differs(light_text, dark_text, "Hotkey reset foreground");
    assert_theme_differs(light_surface, dark_surface, "Hotkey reset background");
    assert_clean_storybook_layout(app.screen(), size);
}
