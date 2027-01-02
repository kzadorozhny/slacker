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
    assert_theme_differs, collect_accessibility_nodes, find_accessibility_node, measure_work,
    set_color_scheme, start_core_text, start_core_text_macos_windowed, viewport,
};
use slacker_ui::{
    AccessibilitySettingsState, AiBackendChoice, AppleIntelligenceStatusState, ClaudeStatusState,
    DEFAULT_HOTKEY_SHORTCUT, DEFAULT_UI_FONT_SIZE, HotkeyStatusState, LaunchAtLoginState,
    OfflineAppEntry, RunningAppEntry, SETTINGS_DEFAULT_HEIGHT, SETTINGS_DEFAULT_WIDTH,
    SETTINGS_EVENT_SELECT_SECTION, SETTINGS_EVENT_SYNC_STATE, SETTINGS_MIN_HEIGHT,
    SETTINGS_MIN_WIDTH, SETTINGS_POST_ADD_EXCLUDED_HOST, SETTINGS_POST_CHECK_UPDATES,
    SETTINGS_POST_OPEN_ACCESSIBILITY_SETTINGS, SETTINGS_POST_OPEN_APPLE_INTELLIGENCE_SETTINGS,
    SETTINGS_POST_OPEN_LOGIN_ITEMS, SETTINGS_POST_RECHECK_CLAUDE,
    SETTINGS_POST_REMOVE_EXCLUDED_HOST, SETTINGS_POST_RESET_ACCESSIBILITY,
    SETTINGS_POST_SECTION_CHANGED, SETTINGS_POST_SET_AI_BACKEND, SETTINGS_POST_SET_APP_ENABLED,
    SETTINGS_POST_SET_AUTO_UPDATES, SETTINGS_POST_SET_LAUNCH_AT_LOGIN,
    SETTINGS_POST_SET_TRIGGER_MODE, SettingsSection, SettingsSyncState, SettingsView,
    TriggerModeChoice, UiTypeScale, UpdateCheckKind, UpdateStatusState, settings_capabilities,
};

fn section_marker(section: SettingsSection) -> &'static str {
    match section {
        SettingsSection::General => "Launch at Login",
        SettingsSection::ModelBackend => "AI Provider",
        SettingsSection::AppsAndPermissions => "Accessibility Permission",
    }
}

fn populated_apps_permissions() -> SettingsSyncState {
    let mut state = SettingsSyncState::default();
    state.apps_permissions.accessibility = AccessibilitySettingsState {
        trusted: true,
        status: String::from("Trusted"),
        reset_error: None,
        reset_confirm_open: false,
    };
    state.apps_permissions.running_apps = vec![RunningAppEntry {
        bundle_id: String::from("com.apple.Notes"),
        name: String::from("Notes"),
        enabled: true,
    }];
    state.apps_permissions.offline_apps = vec![OfflineAppEntry {
        bundle_id: String::from("com.example.Old"),
        name: String::from("com.example.Old"),
    }];
    state.apps_permissions.excluded_hosts = vec![String::from("github.com")];
    state
}

fn empty_untrusted_apps_permissions() -> SettingsSyncState {
    let mut state = SettingsSyncState::default();
    state.apps_permissions.accessibility = AccessibilitySettingsState {
        trusted: false,
        status: String::from("Permission needed"),
        reset_error: None,
        reset_confirm_open: false,
    };
    state
}

fn healthy_general() -> SettingsSyncState {
    let mut state = SettingsSyncState::default();
    state.general.launch_at_login = LaunchAtLoginState {
        enabled: true,
        requires_approval: false,
        status: String::from("Enabled"),
        error: None,
    };
    state.general.hotkey = HotkeyStatusState {
        shortcut: String::from(DEFAULT_HOTKEY_SHORTCUT),
        ok: true,
        status: String::from("OK"),
    };
    state.general.trigger_mode = TriggerModeChoice::Hover;
    state.general.app_version = String::from("0.1.0");
    state.general.auto_updates = true;
    state.general.update_status = UpdateStatusState {
        state: UpdateCheckKind::UpToDate,
        message: String::from("Up to date"),
    };
    state
}

fn degraded_general() -> SettingsSyncState {
    let mut state = SettingsSyncState::default();
    state.general.launch_at_login = LaunchAtLoginState {
        enabled: false,
        requires_approval: true,
        status: String::from("Requires approval in System Settings"),
        error: None,
    };
    state.general.hotkey = HotkeyStatusState {
        shortcut: String::from(DEFAULT_HOTKEY_SHORTCUT),
        ok: false,
        status: String::from("Hotkey unavailable"),
    };
    state.general.trigger_mode = TriggerModeChoice::RightClick;
    state.general.app_version = String::from("0.1.0");
    state.general.auto_updates = false;
    state.general.update_status = UpdateStatusState {
        state: UpdateCheckKind::Error,
        message: String::from("Unable to reach update server"),
    };
    state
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
        app.shows("Launch at Login"),
        "expected General pane visible initially: {texts:?}"
    );
    assert!(
        !app.shows("AI Provider"),
        "expected Model / Backend pane hidden initially"
    );
    assert!(
        !app.shows("Accessibility Permission"),
        "expected Apps & Permissions pane hidden initially"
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
            "id:settings-content >> text:Launch at Login",
            scale.body(),
            "card heading",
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
        !app.shows("Launch at Login"),
        "expected General pane hidden after switching"
    );

    app.press("role:tab[Apps & Permissions]")
        .expect("Apps & Permissions tab should be pressable");
    app.wait_for("Accessibility Permission")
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
    app.wait_for("Accessibility Permission")
        .expect("expected Apps & Permissions pane after host event");
    assert!(
        app.screen()
            .selected("role:tab[Apps & Permissions]")
            .expect("Apps & Permissions tab should be queryable"),
        "expected Apps & Permissions tab selected after host event"
    );
    assert!(
        !app.shows("Launch at Login"),
        "expected General pane hidden after host event"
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
    app.wait_for("Accessibility Permission")
        .expect("expected Apps & Permissions pane after second Down arrow");

    app.press_key("down")
        .expect("Down arrow should wrap back to General");
    app.wait_for("Launch at Login")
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
            let radio_group =
                find_accessibility_node(&a11y, AccessibilityRole::Radiogroup, "AI backend")
                    .unwrap_or_else(|| {
                        panic!("{vp_label} {scheme:?}: expected AI backend Radiogroup")
                    });
            let radio_labels: Vec<&str> = collect_accessibility_nodes(radio_group)
                .into_iter()
                .filter(|node| node.role == Some(AccessibilityRole::Radio))
                .map(|node| node.name.as_str())
                .collect();
            assert_eq!(
                radio_labels,
                vec!["None", "Apple Intelligence (On-Device)", "Claude"],
                "{vp_label} {scheme:?}: expected AI backend radio order"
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

    // Apple Intelligence starts selected & expanded: its troubleshooting link is accessible.
    assert!(
        app.shows("Apple Intelligence & Siri Settings"),
        "expected selected Apple Intelligence section expanded"
    );
    assert!(
        !app.shows("Re-check"),
        "expected unselected Claude section collapsed"
    );
    app.press("id:settings-open-apple-intelligence-settings")
        .expect("Apple Intelligence & Siri link enabled");

    // Selecting Claude expands Claude's controls and collapses Apple Intelligence.
    app.press("id:settings-backend-claude")
        .expect("Claude radio should remain selectable");
    app.wait_for("Re-check")
        .expect("expected selected Claude section expanded");
    assert!(
        !app.shows("Apple Intelligence & Siri Settings"),
        "expected deselected Apple Intelligence section collapsed"
    );
    app.press("id:settings-claude-recheck")
        .expect("Claude Re-check enabled");

    // Selecting None collapses both provider detail areas.
    app.press("id:settings-backend-none")
        .expect("None radio should be selectable");
    app.wait_until(
        "provider details collapse when None is selected",
        Duration::from_secs(1),
        |screen| {
            let texts = screen.texts();
            !texts.contains(&"Re-check") && !texts.contains(&"Apple Intelligence & Siri Settings")
        },
    )
    .expect("expected provider detail sections collapsed when None is selected");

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

#[test]
fn general_pane_renders_healthy_and_degraded_states() {
    for scheme in [ColorScheme::Light, ColorScheme::Dark] {
        for (vp_label, size) in [
            ("default-680x460", default_viewport()),
            ("min-560x380", min_viewport()),
        ] {
            let mut app = start_core_text(settings_root(), size, scheme, HostChannel::new());
            app.send_host_event(SETTINGS_EVENT_SYNC_STATE, healthy_general().to_json())
                .expect("sync healthy general");
            app.wait_for("Up to date").expect("update status text");
            assert!(app.shows("✓ OK"), "hotkey OK checkmark");
            assert!(
                !app.shows("Open Login Items Settings"),
                "Login Items button hidden when not requiring approval"
            );
            assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
            let a11y = accessibility_tree(app.screen(), None).expect("a11y root");
            assert_labeled_controls(&a11y);
            assert!(
                find_accessibility_node(&a11y, AccessibilityRole::Radiogroup, "Suggestion popup")
                    .is_some(),
                "{vp_label} {scheme:?}: expected Suggestion popup Radiogroup"
            );
            assert_text_contrast(
                app.screen(),
                "id:settings-hotkey-status >> text:✓ OK",
                "id:settings-hotkey-status",
                WCAG_AA_NORMAL,
                &format!("{vp_label} {scheme:?} hotkey OK badge"),
            );
            assert_text_contrast(
                app.screen(),
                "id:settings-update-status >> text:Up to date",
                "id:settings-card-updates",
                WCAG_AA_NORMAL,
                &format!("{vp_label} {scheme:?} update status"),
            );

            app.send_host_event(SETTINGS_EVENT_SYNC_STATE, degraded_general().to_json())
                .expect("sync degraded general");
            app.wait_for("Hotkey unavailable")
                .expect("degraded hotkey status");
            assert!(
                app.shows("Open Login Items Settings"),
                "Login Items button visible when approval required"
            );
            assert!(app.shows("Unable to reach update server"));
            assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
            assert_text_contrast(
                app.screen(),
                "id:settings-hotkey-status >> text:Hotkey unavailable",
                "id:settings-hotkey-status",
                WCAG_AA_NORMAL,
                &format!("{vp_label} {scheme:?} hotkey unavailable badge"),
            );
            assert_text_contrast(
                app.screen(),
                "id:settings-update-status >> text:Unable to reach update server",
                "id:settings-card-updates",
                WCAG_AA_NORMAL,
                &format!("{vp_label} {scheme:?} update error"),
            );
        }
    }
}

#[test]
fn general_pane_posts_actions_to_host() {
    let channel = HostChannel::new();
    let launch_posts = Arc::new(Mutex::new(Vec::<bool>::new()));
    let launch_slot = Arc::clone(&launch_posts);
    channel.handle(SETTINGS_POST_SET_LAUNCH_AT_LOGIN, move |call| {
        if let Some(enabled) = call
            .data()
            .get("enabled")
            .and_then(serde_json::Value::as_bool)
        {
            launch_slot.lock().expect("launch lock").push(enabled);
        }
    });
    let login_items_hits = Arc::new(Mutex::new(0usize));
    let login_items_slot = Arc::clone(&login_items_hits);
    channel.handle(SETTINGS_POST_OPEN_LOGIN_ITEMS, move |_| {
        *login_items_slot.lock().expect("login items lock") += 1;
    });
    let trigger_posts = Arc::new(Mutex::new(Vec::<TriggerModeChoice>::new()));
    let trigger_slot = Arc::clone(&trigger_posts);
    channel.handle(SETTINGS_POST_SET_TRIGGER_MODE, move |call| {
        if let Some(mode) = call
            .data()
            .get("mode")
            .and_then(serde_json::Value::as_str)
            .and_then(TriggerModeChoice::from_id)
        {
            trigger_slot.lock().expect("trigger lock").push(mode);
        }
    });
    let auto_update_posts = Arc::new(Mutex::new(Vec::<bool>::new()));
    let auto_update_slot = Arc::clone(&auto_update_posts);
    channel.handle(SETTINGS_POST_SET_AUTO_UPDATES, move |call| {
        if let Some(enabled) = call
            .data()
            .get("enabled")
            .and_then(serde_json::Value::as_bool)
        {
            auto_update_slot.lock().expect("auto lock").push(enabled);
        }
    });
    let check_updates_hits = Arc::new(Mutex::new(0usize));
    let check_updates_slot = Arc::clone(&check_updates_hits);
    channel.handle(SETTINGS_POST_CHECK_UPDATES, move |_| {
        *check_updates_slot.lock().expect("check updates lock") += 1;
    });

    let mut app = start_settings(channel);
    app.send_host_event(SETTINGS_EVENT_SYNC_STATE, degraded_general().to_json())
        .expect("sync degraded general");
    app.wait_for("Open Login Items Settings")
        .expect("Login Items button visible");

    app.press("id:settings-launch-at-login-toggle")
        .expect("toggle launch at login");
    app.press("id:settings-open-login-items")
        .expect("open login items");
    app.press("id:settings-trigger-hover")
        .expect("select hover trigger mode");
    app.press("id:settings-auto-updates-checkbox")
        .expect("toggle auto updates");
    app.press("id:settings-check-updates")
        .expect("check updates");

    app.wait_until(
        "general host posts delivered",
        Duration::from_secs(1),
        |_| {
            *launch_posts.lock().expect("launch lock") == vec![true]
                && *login_items_hits.lock().expect("login items lock") == 1
                && *trigger_posts.lock().expect("trigger lock") == vec![TriggerModeChoice::Hover]
                && *auto_update_posts.lock().expect("auto lock") == vec![true]
                && *check_updates_hits.lock().expect("check updates lock") == 1
        },
    )
    .expect("general pane actions should post to HostChannel");
}

#[test]
fn apps_permissions_pane_renders_populated_and_empty_states() {
    for scheme in [ColorScheme::Light, ColorScheme::Dark] {
        for (vp_label, size) in [
            ("default-680x460", default_viewport()),
            ("min-560x380", min_viewport()),
        ] {
            let mut app = start_core_text(settings_root(), size, scheme, HostChannel::new());
            app.send_host_event(
                SETTINGS_EVENT_SELECT_SECTION,
                SettingsSection::AppsAndPermissions.to_json(),
            )
            .expect("select apps & permissions");
            app.send_host_event(
                SETTINGS_EVENT_SYNC_STATE,
                populated_apps_permissions().to_json(),
            )
            .expect("sync populated state");
            app.wait_for("Trusted").expect("Trusted badge");
            assert!(app.shows("Not running"));
            assert!(app.shows("github.com"));
            assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
            assert_text_contrast(
                app.screen(),
                "id:settings-accessibility-status >> text:Trusted",
                "id:settings-accessibility-status",
                WCAG_AA_NORMAL,
                &format!("{vp_label} {scheme:?} Trusted badge"),
            );

            app.send_host_event(
                SETTINGS_EVENT_SYNC_STATE,
                empty_untrusted_apps_permissions().to_json(),
            )
            .expect("sync empty untrusted state");
            app.wait_for("Permission needed")
                .expect("Permission needed badge");
            assert!(app.shows("No other regular apps are currently running."));
            assert!(app.shows("No excluded websites."));
            assert_clean_layout(app.screen(), size, &LayoutLintOptions::default());
            assert_text_contrast(
                app.screen(),
                "id:settings-accessibility-status >> text:Permission needed",
                "id:settings-accessibility-status",
                WCAG_AA_NORMAL,
                &format!("{vp_label} {scheme:?} Permission needed badge"),
            );
        }
    }
}

#[test]
fn apps_permissions_pane_posts_actions_and_handles_reset_confirm() {
    let channel = HostChannel::new();
    let app_posts = Arc::new(Mutex::new(Vec::<(String, bool)>::new()));
    let app_slot = Arc::clone(&app_posts);
    channel.handle(SETTINGS_POST_SET_APP_ENABLED, move |call| {
        if let (Some(id), Some(enabled)) = (
            call.data()
                .get("bundleId")
                .and_then(serde_json::Value::as_str),
            call.data()
                .get("enabled")
                .and_then(serde_json::Value::as_bool),
        ) {
            app_slot
                .lock()
                .expect("app lock")
                .push((id.to_owned(), enabled));
        }
    });
    let (add_host_posts, rem_host_posts) = (
        record_host_posts(&channel, SETTINGS_POST_ADD_EXCLUDED_HOST),
        record_host_posts(&channel, SETTINGS_POST_REMOVE_EXCLUDED_HOST),
    );
    let (open_ax_hits, reset_hits) = (
        count_posts(&channel, SETTINGS_POST_OPEN_ACCESSIBILITY_SETTINGS),
        count_posts(&channel, SETTINGS_POST_RESET_ACCESSIBILITY),
    );

    let mut app = start_settings(channel);
    app.send_host_event(
        SETTINGS_EVENT_SELECT_SECTION,
        SettingsSection::AppsAndPermissions.to_json(),
    )
    .expect("select apps & permissions");
    app.send_host_event(
        SETTINGS_EVENT_SYNC_STATE,
        populated_apps_permissions().to_json(),
    )
    .expect("sync populated");
    app.wait_for("Accessibility Permission")
        .expect("pane ready");

    app.press("id:settings-open-accessibility-settings")
        .expect("open ax settings");
    app.press("id:settings-reset-accessibility")
        .expect("open reset confirmation");
    app.wait_for("Confirm Reset").expect("confirm button");
    app.press("id:settings-reset-accessibility-cancel")
        .expect("cancel reset");
    app.press("id:settings-reset-accessibility")
        .expect("reopen reset confirmation");
    app.wait_for("Confirm Reset").expect("confirm button again");
    app.press("id:settings-reset-accessibility-confirm")
        .expect("confirm reset");
    app.press("id:settings-app-toggle-com.apple.Notes")
        .expect("toggle running app");
    app.press("id:settings-offline-app-remove-com.example.Old")
        .expect("remove offline app");
    app.press("id:settings-excluded-host-remove-github.com")
        .expect("remove host");
    app.type_text("id:settings-excluded-host-input", "docs.example.com")
        .expect("type host");
    app.press("id:settings-excluded-host-add")
        .expect("add host");

    app.wait_until(
        "apps & permissions host posts delivered",
        Duration::from_secs(1),
        |_| {
            *open_ax_hits.lock().expect("open ax lock") == 1
                && *reset_hits.lock().expect("reset lock") == 1
                && *rem_host_posts.lock().expect("rem host lock") == vec!["github.com"]
                && *add_host_posts.lock().expect("add host lock") == vec!["docs.example.com"]
                && app_posts.lock().expect("app lock").len() == 2
        },
    )
    .expect("apps & permissions posts should arrive");
    assert_eq!(
        *app_posts.lock().expect("app lock"),
        vec![
            (String::from("com.apple.Notes"), false),
            (String::from("com.example.Old"), false),
        ]
    );
}

fn record_host_posts(channel: &HostChannel, event: &'static str) -> Arc<Mutex<Vec<String>>> {
    let posts = Arc::new(Mutex::new(Vec::new()));
    let slot = Arc::clone(&posts);
    channel.handle(event, move |call| {
        if let Some(host) = call.data().get("host").and_then(serde_json::Value::as_str) {
            slot.lock().expect("host lock").push(host.to_owned());
        }
    });
    posts
}

fn count_posts(channel: &HostChannel, event: &'static str) -> Arc<Mutex<usize>> {
    let count = Arc::new(Mutex::new(0));
    let slot = Arc::clone(&count);
    channel.handle(event, move |_| {
        *slot.lock().expect("count lock") += 1;
    });
    count
}
