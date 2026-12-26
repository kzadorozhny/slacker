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
    FIX_PANEL_POST_APPLY, FIX_PANEL_POST_COPY, FIX_PANEL_POST_DISMISS,
    SETTINGS_POST_SECTION_CHANGED, SettingsSection,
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
