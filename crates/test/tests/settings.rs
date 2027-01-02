//! Tier 1 CoreText headless UI-lint tests for [`slacker_ui::SettingsView`].

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use nsh_core::{AccessibilityRole, platform::ColorScheme};
use nsh_engine::{HostChannel, Root};
use nsh_testing::Headless;
use slacker_test::{
    LAYOUT_TOLERANCE, LayoutLintOptions, WCAG_AA_NORMAL, accessibility_tree, assert_clean_layout,
    assert_icon_button_tooltips, assert_labeled_controls, assert_text_contrast,
    assert_theme_differs, find_accessibility_node, measure_work, set_color_scheme, start_core_text,
    start_core_text_macos_windowed, viewport,
};
use slacker_ui::{
    AiBackendChoice, AppleIntelligenceStatusState, ClaudeStatusState, DEFAULT_UI_FONT_SIZE,
    SETTINGS_DEFAULT_HEIGHT, SETTINGS_DEFAULT_WIDTH, SETTINGS_EVENT_SELECT_SECTION,
    SETTINGS_EVENT_SYNC_STATE, SETTINGS_MIN_HEIGHT, SETTINGS_MIN_WIDTH,
    SETTINGS_POST_OPEN_APPLE_INTELLIGENCE_SETTINGS, SETTINGS_POST_RECHECK_CLAUDE,
    SETTINGS_POST_SECTION_CHANGED, SETTINGS_POST_SET_AI_BACKEND, SettingsSection,
    SettingsSyncState, SettingsView, UiTypeScale, settings_capabilities,
};

fn section_marker(section: SettingsSection) -> &'static str {
    match section {
        SettingsSection::ModelBackend => "AI Provider",
        _ => section.placeholder_heading(),
    }
}

fn healthy_model_backend() -> SettingsSyncState {
    let mut state = SettingsSyncState::default();
    state.model_backend.selected = AiBackendChoice::None;
    state.model_backend.apple_intelligence = AppleIntelligenceStatusState {
        available: true,
        status: String::from("Available"),
        detail: None,
    };
    state.model_backend.claude = ClaudeStatusState {
        configured: true,
        status: String::from("Ready"),
        detail: Some(String::from("claude-haiku-5-5")),
    };
    state
}

fn unavailable_model_backend() -> SettingsSyncState {
    let mut state = SettingsSyncState::default();
    state.model_backend.selected = AiBackendChoice::AppleIntelligence;
    state.model_backend.apple_intelligence = AppleIntelligenceStatusState {
        available: false,
        status: String::from("Unavailable"),
        detail: Some(String::from(
            "Apple Intelligence is not enabled in System Settings",
        )),
    };
    state.model_backend.claude = ClaudeStatusState {
        configured: false,
        status: String::from("Not configured"),
        detail: Some(String::from(
            "missing env.ANTHROPIC_BASE_URL in ~/.claude/settings.json",
        )),
    };
    state
}

fn settings_root() -> Root {
    Root::of::<SettingsView>().capabilities(settings_capabilities())
}

fn default_viewport() -> nsh_core::geometry::Size<nsh_core::geometry::Points> {
    viewport(
        f32::from(SETTINGS_DEFAULT_WIDTH),
        f32::from(SETTINGS_DEFAULT_HEIGHT),
    )
}

fn min_viewport() -> nsh_core::geometry::Size<nsh_core::geometry::Points> {
    viewport(
        f32::from(SETTINGS_MIN_WIDTH),
        f32::from(SETTINGS_MIN_HEIGHT),
    )
}

fn start_settings(channel: HostChannel) -> Headless {
    start_core_text(
        settings_root(),
        default_viewport(),
        ColorScheme::Light,
        channel,
    )
}

/// Moved from `crates/app/src/settings_window.rs::tests::headless_renders_shell_with_all_sections_and_default_general_pane`.
#[test]
fn headless_renders_shell_with_all_sections_and_default_general_pane() {
    let app = start_settings(HostChannel::new());

    let texts = app.screen().texts();
    assert!(
        texts.contains(&"Slacker") && texts.contains(&"Settings"),
        "expected sidebar brand heading in rendered texts: {texts:?}"
    );
    for section in SettingsSection::ALL {
        assert!(
            app.shows(section.title()),
            "expected sidebar item {:?} in rendered texts: {texts:?}",
            section.title()
        );
    }
    assert!(
        app.screen()
            .selected("role:tab[General]")
            .expect("General tab should be queryable"),
        "expected General tab selected by default"
    );
    assert!(
        !app.screen()
            .selected("role:tab[Model / Backend]")
            .expect("Model / Backend tab should be queryable"),
        "expected Model / Backend tab unselected by default"
    );
    assert!(
        !app.screen()
            .selected("role:tab[Apps & Permissions]")
            .expect("Apps & Permissions tab should be queryable"),
        "expected Apps & Permissions tab unselected by default"
    );
    assert!(
        app.shows(SettingsSection::General.placeholder_heading()),
        "expected General placeholder pane visible initially: {texts:?}"
    );
    assert!(
        !app.shows("AI Provider"),
        "expected Model / Backend pane hidden initially"
    );
    assert!(
        !app.shows(SettingsSection::AppsAndPermissions.placeholder_heading()),
        "expected Apps & Permissions placeholder hidden initially"
    );

    let scale = UiTypeScale::new(DEFAULT_UI_FONT_SIZE);
    let checks = [
        (
            "id:settings-sidebar >> text:Slacker",
            scale.heading(),
            "sidebar brand",
        ),
        (
            "id:settings-sidebar >> text:Settings",
            scale.secondary(),
            "sidebar subtitle",
        ),
        (
            "id:settings-tab-general >> text:General",
            scale.body(),
            "sidebar tab",
        ),
        (
            "id:settings-content >> text:/^General$/",
            scale.title(),
            "section title",
        ),
        (
            "id:settings-content >> text:Shortcuts, launch behavior, and check preferences.",
            scale.body(),
            "section summary",
        ),
        (
            "id:settings-content >> text:General preferences plug in here",
            scale.body(),
            "placeholder heading",
        ),
    ];
    for (selector, expected, label) in checks {
        let actual = app
            .screen()
            .span_style(selector)
            .unwrap_or_else(|err| panic!("failed to read span_style({selector:?}): {err}"))
            .font_size
            .0;
        assert!(
            (actual - expected).abs() <= LAYOUT_TOLERANCE,
            "SettingsView default {label}: expected {expected}pt, got {actual}pt"
        );
    }
}

/// Moved from `crates/app/src/settings_window.rs::tests::headless_switches_sections_on_tab_press_and_posts_to_host`.
#[test]
fn headless_switches_sections_on_tab_press_and_posts_to_host() {
    let channel = HostChannel::new();
    let posted = Arc::new(Mutex::new(Vec::<SettingsSection>::new()));
    let posted_slot = Arc::clone(&posted);
    channel.handle(SETTINGS_POST_SECTION_CHANGED, move |call| {
        if let Some(section) = SettingsSection::from_json(call.data()) {
            posted_slot
                .lock()
                .expect("posted sections lock")
                .push(section);
        }
    });

    let mut app = start_settings(channel);

    app.press("role:tab[Model / Backend]")
        .expect("Model / Backend tab should be pressable");
    app.wait_for(section_marker(SettingsSection::ModelBackend))
        .expect("expected Model / Backend pane after clicking tab");
    assert!(
        app.screen()
            .selected("role:tab[Model / Backend]")
            .expect("Model / Backend tab should be queryable"),
        "expected Model / Backend tab marked selected"
    );
    assert!(
        !app.shows(SettingsSection::General.placeholder_heading()),
        "expected General placeholder hidden after switching"
    );

    app.press("role:tab[Apps & Permissions]")
        .expect("Apps & Permissions tab should be pressable");
    app.wait_for(SettingsSection::AppsAndPermissions.placeholder_heading())
        .expect("expected Apps & Permissions pane after clicking tab");
    assert!(
        app.screen()
            .selected("role:tab[Apps & Permissions]")
            .expect("Apps & Permissions tab should be queryable"),
        "expected Apps & Permissions tab marked selected"
    );

    app.wait_until(
        "both section changes arrive on HostChannel",
        Duration::from_secs(1),
        |_| posted.lock().expect("posted sections lock").len() == 2,
    )
    .expect("section change posts should arrive on HostChannel");
    assert_eq!(
        *posted.lock().expect("posted sections lock"),
        vec![
            SettingsSection::ModelBackend,
            SettingsSection::AppsAndPermissions,
        ],
        "expected host posts to match pressed tabs in order"
    );
}

/// Moved from `crates/app/src/settings_window.rs::tests::headless_switches_sections_on_host_event`.
#[test]
fn headless_switches_sections_on_host_event() {
    let mut app = start_settings(HostChannel::new());

    app.send_host_event(
        SETTINGS_EVENT_SELECT_SECTION,
        SettingsSection::AppsAndPermissions.to_json(),
    )
    .expect("host select event should send");
    app.wait_for(SettingsSection::AppsAndPermissions.placeholder_heading())
        .expect("expected Apps & Permissions pane after host event");
    assert!(
        app.screen()
            .selected("role:tab[Apps & Permissions]")
            .expect("Apps & Permissions tab should be queryable"),
        "expected Apps & Permissions tab selected after host event"
    );
    assert!(
        !app.shows(SettingsSection::General.placeholder_heading()),
        "expected General placeholder hidden after host event"
    );
}

/// Moved from `crates/app/src/settings_window.rs::tests::headless_supports_keyboard_arrow_navigation_on_macos`.
#[test]
fn headless_supports_keyboard_arrow_navigation_on_macos() {
    let mut app = start_core_text_macos_windowed::<SettingsView>(
        default_viewport(),
        ColorScheme::Light,
        HostChannel::new(),
    );

    app.press_key("tab")
        .expect("Tab should enter the sidebar tablist");
    app.press_key("down")
        .expect("Down arrow should select Model / Backend");
    app.wait_for(section_marker(SettingsSection::ModelBackend))
        .expect("expected Model / Backend pane after Down arrow");

    app.press_key("down")
        .expect("Down arrow should select Apps & Permissions");
    app.wait_for(SettingsSection::AppsAndPermissions.placeholder_heading())
        .expect("expected Apps & Permissions pane after second Down arrow");

    app.press_key("down")
        .expect("Down arrow should wrap back to General");
    app.wait_for(SettingsSection::General.placeholder_heading())
        .expect("expected General pane after wrap");
}

#[test]
fn settings_passes_layout_contrast_a11y_and_work_invariants() {
    let viewports = [
        ("min-560x380", min_viewport()),
        ("default-680x460", default_viewport()),
    ];

    for (vp_label, size) in viewports {
        for scheme in [ColorScheme::Light, ColorScheme::Dark] {
            let mut app = start_core_text(settings_root(), size, scheme, HostChannel::new());

            for section in SettingsSection::ALL {
                app.send_host_event(SETTINGS_EVENT_SELECT_SECTION, section.to_json())
                    .expect("select section event");
                app.wait_for(section_marker(section))
                    .expect("expected section pane visible");

                assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());

                let a11y = accessibility_tree(app.screen(), None)
                    .expect("accessibility root should exist");
                assert_labeled_controls(&a11y);
                assert_icon_button_tooltips(&mut app);
                assert!(
                    find_accessibility_node(&a11y, AccessibilityRole::Tablist, "Settings sections")
                        .is_some(),
                    "{vp_label} {scheme:?} {section:?}: expected Tablist in a11y tree"
                );
                let active_tab =
                    find_accessibility_node(&a11y, AccessibilityRole::Tab, section.title())
                        .unwrap_or_else(|| {
                            panic!(
                                "{vp_label} {scheme:?} {section:?}: expected Tab {:?} in a11y tree",
                                section.title()
                            )
                        });
                assert!(
                    active_tab.selected,
                    "{vp_label} {scheme:?} {section:?}: expected active tab marked selected"
                );
                assert!(
                    find_accessibility_node(&a11y, AccessibilityRole::TabPanel, section.title())
                        .is_some(),
                    "{vp_label} {scheme:?} {section:?}: expected TabPanel labeled {:?}",
                    section.title()
                );

                assert_text_contrast(
                    app.screen(),
                    "id:settings-sidebar >> text:Slacker",
                    "id:settings-sidebar",
                    WCAG_AA_NORMAL,
                    &format!("{vp_label} {scheme:?} {section:?} sidebar title"),
                );
                assert_text_contrast(
                    app.screen(),
                    &format!("id:{} >> text:{}", section.tab_test_id(), section.title()),
                    &format!("id:{}", section.tab_test_id()),
                    WCAG_AA_NORMAL,
                    &format!("{vp_label} {scheme:?} {section:?} active tab"),
                );
                assert_text_contrast(
                    app.screen(),
                    &format!("id:settings-content >> text:/^{}$/", section.title()),
                    "id:settings-content",
                    WCAG_AA_NORMAL,
                    &format!("{vp_label} {scheme:?} {section:?} heading"),
                );
                assert_text_contrast(
                    app.screen(),
                    &format!("id:settings-content >> text:{}", section.summary()),
                    "id:settings-content",
                    WCAG_AA_NORMAL,
                    &format!("{vp_label} {scheme:?} {section:?} summary"),
                );
            }
        }
    }
}

#[test]
fn settings_theme_colors_differ_and_render_work_stays_bounded() {
    let mut app = start_core_text(
        settings_root(),
        default_viewport(),
        ColorScheme::Light,
        HostChannel::new(),
    );

    let (light_text, light_bg) = assert_text_contrast(
        app.screen(),
        "id:settings-content >> text:/^General$/",
        "id:settings-content",
        WCAG_AA_NORMAL,
        "Settings Light content",
    );
    let (_, light_sidebar) = assert_text_contrast(
        app.screen(),
        "id:settings-sidebar >> text:Slacker",
        "id:settings-sidebar",
        WCAG_AA_NORMAL,
        "Settings Light sidebar",
    );

    let ((), theme_work) = measure_work(&mut app, |app| {
        set_color_scheme(app, ColorScheme::Dark);
    });
    assert!(
        theme_work.commits > 0,
        "expected Light->Dark switch to commit updates: {theme_work:?}"
    );
    assert_eq!(
        theme_work.text_measures, 0,
        "expected Light->Dark switch not to re-measure unchanged text: {theme_work:?}"
    );

    let (dark_text, dark_bg) = assert_text_contrast(
        app.screen(),
        "id:settings-content >> text:/^General$/",
        "id:settings-content",
        WCAG_AA_NORMAL,
        "Settings Dark content",
    );
    let (_, dark_sidebar) = assert_text_contrast(
        app.screen(),
        "id:settings-sidebar >> text:Slacker",
        "id:settings-sidebar",
        WCAG_AA_NORMAL,
        "Settings Dark sidebar",
    );
    assert_theme_differs(light_bg, dark_bg, "Settings content background");
    assert_theme_differs(light_text, dark_text, "Settings content foreground");
    assert_theme_differs(light_sidebar, dark_sidebar, "Settings sidebar background");

    let ((), same_section_work) = measure_work(&mut app, |app| {
        app.send_host_event(
            SETTINGS_EVENT_SELECT_SECTION,
            SettingsSection::General.to_json(),
        )
        .expect("reselect active section");
    });
    assert_eq!(
        same_section_work.commits, 0,
        "expected reselecting active section to commit nothing: {same_section_work:?}"
    );

    let ((), switch_section_work) = measure_work(&mut app, |app| {
        app.press("role:tab[Model / Backend]")
            .expect("switch to Model / Backend");
        app.wait_for(section_marker(SettingsSection::ModelBackend))
            .expect("expected Model / Backend pane");
    });
    assert!(
        switch_section_work.commits > 0 && switch_section_work.mount_items > 0,
        "expected section switch to commit updates: {switch_section_work:?}"
    );
}

#[test]
fn model_backend_pane_renders_healthy_and_unavailable_states() {
    for scheme in [ColorScheme::Light, ColorScheme::Dark] {
        for (vp_label, size) in [
            ("default-680x460", default_viewport()),
            ("min-560x380", min_viewport()),
        ] {
            let mut app = start_core_text(settings_root(), size, scheme, HostChannel::new());
            app.send_host_event(
                SETTINGS_EVENT_SELECT_SECTION,
                SettingsSection::ModelBackend.to_json(),
            )
            .expect("select model backend");
            app.send_host_event(SETTINGS_EVENT_SYNC_STATE, healthy_model_backend().to_json())
                .expect("sync healthy state");
            app.wait_for("Available")
                .expect("Apple Intelligence Available badge");
            assert!(app.shows("Ready"), "Claude Ready badge");
            assert!(
                !app.shows("AI is disabled"),
                "ADR 0016: must not show separate AI-disabled status banner"
            );
            assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
            let a11y = accessibility_tree(app.screen(), None).expect("a11y root");
            assert_labeled_controls(&a11y);
            assert!(
                find_accessibility_node(&a11y, AccessibilityRole::Radiogroup, "AI backend")
                    .is_some(),
                "{vp_label} {scheme:?}: expected AI backend Radiogroup"
            );
            assert_text_contrast(
                app.screen(),
                "id:settings-apple-intelligence-status >> text:Available",
                "id:settings-apple-intelligence-status",
                WCAG_AA_NORMAL,
                &format!("{vp_label} {scheme:?} AI Available badge"),
            );
            assert_text_contrast(
                app.screen(),
                "id:settings-claude-status >> text:Ready",
                "id:settings-claude-status",
                WCAG_AA_NORMAL,
                &format!("{vp_label} {scheme:?} Claude Ready badge"),
            );

            app.send_host_event(
                SETTINGS_EVENT_SYNC_STATE,
                unavailable_model_backend().to_json(),
            )
            .expect("sync unavailable state");
            app.wait_for("Not configured")
                .expect("Claude Not configured badge");
            assert!(app.shows("Unavailable"), "AI Unavailable badge");
            assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
            assert_text_contrast(
                app.screen(),
                "id:settings-apple-intelligence-status >> text:Unavailable",
                "id:settings-apple-intelligence-status",
                WCAG_AA_NORMAL,
                &format!("{vp_label} {scheme:?} AI Unavailable badge"),
            );
            assert_text_contrast(
                app.screen(),
                "id:settings-claude-status >> text:Not configured",
                "id:settings-claude-status",
                WCAG_AA_NORMAL,
                &format!("{vp_label} {scheme:?} Claude Not configured badge"),
            );
        }
    }
}

#[test]
fn model_backend_pane_posts_actions_to_host() {
    let channel = HostChannel::new();
    let backend_posts = Arc::new(Mutex::new(Vec::<AiBackendChoice>::new()));
    let backend_slot = Arc::clone(&backend_posts);
    channel.handle(SETTINGS_POST_SET_AI_BACKEND, move |call| {
        if let Some(choice) = AiBackendChoice::from_json(call.data()) {
            backend_slot.lock().expect("backend lock").push(choice);
        }
    });
    let ai_link_hits = Arc::new(Mutex::new(0usize));
    let ai_link_slot = Arc::clone(&ai_link_hits);
    channel.handle(SETTINGS_POST_OPEN_APPLE_INTELLIGENCE_SETTINGS, move |_| {
        *ai_link_slot.lock().expect("ai link lock") += 1;
    });
    let recheck_hits = Arc::new(Mutex::new(0usize));
    let recheck_slot = Arc::clone(&recheck_hits);
    channel.handle(SETTINGS_POST_RECHECK_CLAUDE, move |_| {
        *recheck_slot.lock().expect("recheck lock") += 1;
    });

    let mut app = start_settings(channel);
    app.send_host_event(
        SETTINGS_EVENT_SELECT_SECTION,
        SettingsSection::ModelBackend.to_json(),
    )
    .expect("select model backend");
    app.send_host_event(
        SETTINGS_EVENT_SYNC_STATE,
        unavailable_model_backend().to_json(),
    )
    .expect("sync unavailable state");
    app.wait_for("AI Provider").expect("Model / Backend pane");

    // Unavailable providers remain selectable with troubleshooting actions enabled.
    app.press("id:settings-backend-claude")
        .expect("Claude radio should remain selectable");
    app.press("id:settings-backend-none")
        .expect("None radio should be selectable");
    app.press("id:settings-open-apple-intelligence-settings")
        .expect("Apple Intelligence & Siri link enabled");
    app.press("id:settings-claude-recheck")
        .expect("Claude Re-check enabled");

    app.wait_until(
        "model/backend host posts delivered",
        Duration::from_secs(1),
        |_| {
            backend_posts.lock().expect("backend lock").len() == 2
                && *ai_link_hits.lock().expect("ai link lock") == 1
                && *recheck_hits.lock().expect("recheck lock") == 1
        },
    )
    .expect("model/backend actions should post to HostChannel");
    assert_eq!(
        *backend_posts.lock().expect("backend lock"),
        vec![AiBackendChoice::Claude, AiBackendChoice::None]
    );
}
