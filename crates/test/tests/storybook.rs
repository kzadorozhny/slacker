//! Tier 1 CoreText headless UI-lint tests for [`slacker_test::StorybookView`].

use nsh_core::platform::ColorScheme;
use nsh_engine::{HostChannel, Root};
use slacker_test::{
    FixtureSurface, LAYOUT_TOLERANCE, LayoutLintOptions, StorybookView, WCAG_AA_NORMAL,
    accessibility_tree, all_fixtures, assert_clean_layout, assert_labeled_controls,
    assert_text_contrast, assert_theme_differs, find_layout_node, start_core_text,
    start_core_text_macos_windowed, viewport,
};
use slacker_ui::{
    AppState, FIX_PANEL_POST_APPLY, FIX_PANEL_POST_COPY, FIX_PANEL_POST_DISMISS, FlashStyle,
    POPUP_ANCHOR_GAP, SETTINGS_POST_SECTION_CHANGED, SettingsSection, UNDERLINE_RGBA_HEX,
};

fn storybook_viewport() -> nsh_core::geometry::Size<nsh_core::geometry::Points> {
    viewport(1080.0, 760.0)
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
        "id:storybook-toolbar >> text:Ready",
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
        "id:storybook-toolbar >> text:Ready",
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
    app.wait_for("Suggested fix")
        .expect("expected suggestion card rendered");

    app.press("role:button[Apply suggested fix]")
        .expect("press Apply button");
    app.wait_for(FIX_PANEL_POST_APPLY)
        .expect("expected fix_panel.apply logged");

    app.press("role:button[Dismiss]")
        .expect("press Dismiss button");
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
        assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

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
    app.wait_for("Suggested fix")
        .expect("expected anchored suggestion popup opened");
    assert!(app.shows("recieve"), "expected original typo shown");
    assert!(app.shows("receive"), "expected replacement shown");

    app.press("role:button[Apply suggested fix]")
        .expect("press Apply in anchored suggestion popup");
    app.wait_for(FIX_PANEL_POST_APPLY)
        .expect("expected fix_panel.apply logged");

    // Click deletion underline and dismiss popup; underlines stay visible.
    app.press("id:overlay-underline-2")
        .expect("press deletion underline bar");
    app.wait_for("Suggested fix")
        .expect("expected deletion suggestion popup opened");
    app.press("role:button[Dismiss]")
        .expect("press Dismiss in anchored suggestion popup");
    app.wait_for(FIX_PANEL_POST_DISMISS)
        .expect("expected fix_panel.dismiss logged");
    app.wait_for("Popup dismissed")
        .expect("expected dismissed status after pressing Dismiss");

    let nodes = app.screen().layout_nodes();
    assert!(
        nodes
            .iter()
            .any(|node| node.test_id.as_deref() == Some("overlay-underline-bar-2")),
        "expected underline bar to remain visible after dismissing popup"
    );
}

#[test]
fn storybook_overlay_preview_anchors_popup_below_and_flips_above() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    app.press("id:storybook-fixture-overlay-popup-replace")
        .expect("select below-anchored popup fixture");
    app.wait_for("Popup below span")
        .expect("expected below placement status");
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    let below_nodes = app.screen().layout_nodes();
    let below_field = find_layout_node(&below_nodes, "overlay-target-field");
    let below_popup = find_layout_node(&below_nodes, "overlay-popup-container");
    let gap = {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "POPUP_ANCHOR_GAP is a small finite point constant"
        )]
        {
            POPUP_ANCHOR_GAP as f32
        }
    };
    assert!(
        below_popup.bounds.top().0 >= below_field.bounds.bottom().0 + gap - LAYOUT_TOLERANCE,
        "expected popup below field: field={:?}, popup={:?}",
        below_field.bounds,
        below_popup.bounds
    );

    app.press("id:storybook-fixture-overlay-popup-flipped-above")
        .expect("select flipped-above popup fixture");
    app.wait_for("Popup flipped above span")
        .expect("expected above placement status");
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    let above_nodes = app.screen().layout_nodes();
    let above_field = find_layout_node(&above_nodes, "overlay-target-field");
    let above_popup = find_layout_node(&above_nodes, "overlay-popup-container");
    assert!(
        above_popup.bounds.bottom().0 <= above_field.bounds.top().0 - gap + LAYOUT_TOLERANCE,
        "expected popup flipped above field: field={:?}, popup={:?}",
        above_field.bounds,
        above_popup.bounds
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

    // Status icon strip renders every AppState and FlashStyle from slacker_ui::menu.
    app.press("id:storybook-fixture-menu-bar-status-strip")
        .expect("select menu bar status strip fixture");
    app.wait_for("App States (template icon)")
        .expect("expected status strip heading");
    for flash in FlashStyle::ALL {
        assert!(
            app.shows(flash.label()),
            "expected FlashStyle label {:?} in status strip",
            flash.label()
        );
        assert!(
            app.shows(flash.appearance().symbol_name),
            "expected FlashStyle symbol {:?} in status strip",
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

    // Ready dropdown uses shared MenuSnapshot labels in Light and Dark.
    app.press("id:storybook-fixture-menu-bar-dropdown-ready")
        .expect("select ready dropdown fixture");
    app.wait_for("Enable for Slack")
        .expect("expected frontmost toggle label");
    assert!(app.shows(AppState::Ready.label()));
    assert!(app.shows("Open Editor"));
    assert!(app.shows("Settings…"));
    assert!(app.shows("Quit Slacker"));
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
fn storybook_menu_bar_failure_and_submenu_states_render_cleanly() {
    let size = storybook_viewport();
    let mut app = start_core_text(
        Root::of::<StorybookView>(),
        size,
        ColorScheme::Light,
        HostChannel::new(),
    );

    // Accessibility Needed dropdown surfaces trust override and last failure line.
    app.press("id:storybook-fixture-menu-bar-dropdown-accessibility")
        .expect("select accessibility dropdown fixture");
    app.wait_for(AppState::AccessibilityNeeded.label())
        .expect("expected Accessibility needed label");
    assert!(app.shows("Last failure: permission revoked"));
    assert!(app.shows("Enable for current app"));
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    // Expanded Apps submenu (mixed running + non-running).
    app.press("id:storybook-fixture-menu-bar-dropdown-apps-submenu")
        .expect("select mixed Apps submenu fixture");
    app.wait_for("com.apple.mail")
        .expect("expected non-running enabled app in submenu");
    assert!(app.shows("Notes"));
    assert!(app.shows("TextEdit"));
    assert!(app.shows("Not running"));
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

    // Expanded Apps submenu (empty state).
    app.press("id:storybook-fixture-menu-bar-dropdown-apps-empty")
        .expect("select empty Apps submenu fixture");
    app.wait_for("No apps")
        .expect("expected empty Apps submenu placeholder");
    assert!(app.shows(AppState::Waiting.label()));
    assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
}
