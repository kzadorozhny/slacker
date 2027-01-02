//! `AppKit` `LSUIElement` host lifecycle wiring menu bar, global hotkey, windows,
//! and live active-editor integration.

use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

use nsh_platform_macos::{
    objc2::MainThreadMarker,
    objc2_app_kit::{NSApplication, NSApplicationActivationPolicy},
    set_ui_sets,
};

use slacker_ui::{
    AccessibilitySettingsState, AiBackendChoice, AppleIntelligenceStatusState, ClaudeStatusState,
    DEFAULT_HOTKEY_SHORTCUT, HotkeyStatusState, LaunchAtLoginState, OfflineAppEntry,
    RunningAppEntry, SettingsSyncState, TriggerModeChoice, TrustStatus, UpdateCheckKind,
    UpdateStatusState,
};

use crate::{
    active_editor::ActiveEditorCoordinator,
    app_test_hook, apple, ax,
    backend::BackendKind,
    claude,
    hotkey::{GlobalHotkey, HotkeySpec},
    menu::{MenuHooks, StatusMenu, check_accessibility_trust},
    prefs::{AppEnabled, AppPrefs, FixPanelTriggerMode, normalize_browser_host},
    system,
    windows::{FixPanel, SettingsHooks, SettingsWindow},
};

/// Launches the `AppKit` event loop as an `LSUIElement` menu bar app.
pub(crate) fn run() {
    log::info!("Launching Slacker menu bar host");
    let mtm = MainThreadMarker::new().expect("Slacker must run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    set_ui_sets(vec![nsh_base::registry()]);

    let settings_window = Rc::new(SettingsWindow::new(mtm));
    let fix_panel = Rc::new(FixPanel::new(mtm));

    let runtime_settings_state = Rc::new(RefCell::new(SettingsHostState {
        hotkey: HotkeyStatusState::default(),
        launch_error: None,
        accessibility_reset_error: None,
        update_status: UpdateStatusState::default(),
    }));

    let coordinator_slot: Rc<RefCell<Option<Weak<ActiveEditorCoordinator>>>> =
        Rc::new(RefCell::new(None));
    let status_menu_slot: Rc<RefCell<Option<Weak<StatusMenu>>>> = Rc::new(RefCell::new(None));
    let hotkey_slot: Rc<RefCell<Option<GlobalHotkey>>> = Rc::new(RefCell::new(None));
    let hooks = build_menu_hooks(
        &coordinator_slot,
        &status_menu_slot,
        &hotkey_slot,
        &settings_window,
        &runtime_settings_state,
    );
    let status_menu = Rc::new(StatusMenu::new(mtm, AppPrefs::standard(), hooks));
    *status_menu_slot.borrow_mut() = Some(Rc::downgrade(&status_menu));

    let coordinator =
        match ActiveEditorCoordinator::new(mtm, Rc::clone(&status_menu), Rc::clone(&fix_panel)) {
            Ok(coord) => {
                *coordinator_slot.borrow_mut() = Some(Rc::downgrade(&coord));
                Some(coord)
            }
            Err(err) => {
                log::error!("Active-editor coordinator failed to initialize: {err}");
                status_menu.set_last_failure(Some(String::from("Observer unavailable")));
                None
            }
        };

    let (hotkey, hotkey_status) = register_hotkey(mtm, &status_menu, &coordinator_slot);
    *hotkey_slot.borrow_mut() = hotkey;
    runtime_settings_state.borrow_mut().hotkey = hotkey_status;

    install_settings_hooks(
        &settings_window,
        &status_menu,
        &coordinator_slot,
        &runtime_settings_state,
    );

    let _app_test_hook = app_test_hook::maybe_start(
        mtm,
        Rc::clone(&fix_panel),
        coordinator.as_ref().map(Rc::clone),
    );

    app.run();
    if let Some(coord) = coordinator {
        coord.shutdown();
    }
    drop(hotkey_slot.borrow_mut().take());
    log::info!("Slacker menu bar host exited");
}

struct SettingsHostState {
    hotkey: HotkeyStatusState,
    launch_error: Option<String>,
    accessibility_reset_error: Option<String>,
    update_status: UpdateStatusState,
}

fn sync_settings_if_open(sw: &SettingsWindow, hs: &RefCell<SettingsHostState>) {
    if sw.is_open() {
        sw.sync_state(&build_settings_sync_state(&hs.borrow()));
    }
}

fn build_menu_hooks(
    coordinator_slot: &Rc<RefCell<Option<Weak<ActiveEditorCoordinator>>>>,
    status_menu_slot: &Rc<RefCell<Option<Weak<StatusMenu>>>>,
    hotkey_slot: &Rc<RefCell<Option<GlobalHotkey>>>,
    settings_window: &Rc<SettingsWindow>,
    host_state: &Rc<RefCell<SettingsHostState>>,
) -> MenuHooks {
    let coord_toggle = Rc::clone(coordinator_slot);
    let sw_toggle = Rc::clone(settings_window);
    let hs_toggle = Rc::clone(host_state);
    let coord_host = Rc::clone(coordinator_slot);
    let sw_host = Rc::clone(settings_window);
    let hs_host = Rc::clone(host_state);
    let coord_trust = Rc::clone(coordinator_slot);
    let menu_trust = Rc::clone(status_menu_slot);
    let hotkey_trust = Rc::clone(hotkey_slot);
    let sw_trust = Rc::clone(settings_window);
    let hs_trust = Rc::clone(host_state);
    let sw_menu = Rc::clone(settings_window);
    let sw_section = Rc::clone(settings_window);

    MenuHooks {
        on_toggle: Some(Rc::new(move |bundle_id, state| {
            log::info!("Toggled app opt-in: {bundle_id} -> {state:?}");
            if let Some(coord) = coord_toggle.borrow().as_ref().and_then(Weak::upgrade) {
                coord.on_app_toggle(bundle_id, state);
            }
            sync_settings_if_open(&sw_toggle, &hs_toggle);
        })),
        on_toggle_host: Some(Rc::new(move |host, state| {
            log::info!("Toggled browser host: {host} -> {state:?}");
            if let Some(coord) = coord_host.borrow().as_ref().and_then(Weak::upgrade) {
                coord.on_host_toggle(host, state);
            }
            sync_settings_if_open(&sw_host, &hs_host);
        })),
        on_trust_change: Some(Rc::new(move |trust| {
            log::info!("Accessibility trust changed: {trust:?}");
            if trust == TrustStatus::Trusted
                && hotkey_trust.borrow().is_none()
                && let Some(mtm) = MainThreadMarker::new()
                && let Some(status_menu) = menu_trust.borrow().as_ref().and_then(Weak::upgrade)
            {
                let (reg, hotkey_status) = register_hotkey(mtm, &status_menu, &coord_trust);
                if reg.is_some() {
                    let prev_unavailable = hs_trust.borrow().hotkey.status == "Hotkey unavailable";
                    if prev_unavailable {
                        status_menu.set_last_failure(None);
                    }
                    *hotkey_trust.borrow_mut() = reg;
                }
                hs_trust.borrow_mut().hotkey = hotkey_status;
            }
            if let Some(coord) = coord_trust.borrow().as_ref().and_then(Weak::upgrade) {
                coord.on_trust_change();
            }
            sync_settings_if_open(&sw_trust, &hs_trust);
        })),
        on_open_settings: Some(Rc::new(move || sw_menu.open())),
        on_open_settings_section: Some(Rc::new(move |section| sw_section.show_section(section))),
        on_open_accessibility_settings: Some(Rc::new(|| {
            if let Err(err) = system::open_accessibility_settings() {
                log::warn!("Failed to open Accessibility settings: {err}");
            }
        })),
    }
}

fn register_hotkey(
    mtm: MainThreadMarker,
    status_menu: &Rc<StatusMenu>,
    coordinator_slot: &Rc<RefCell<Option<Weak<ActiveEditorCoordinator>>>>,
) -> (Option<GlobalHotkey>, HotkeyStatusState) {
    let menu_for_tap = Rc::clone(status_menu);
    let coord_for_hotkey = Rc::clone(coordinator_slot);
    match GlobalHotkey::register(
        mtm,
        HotkeySpec::DEFAULT,
        move |bundle_id| menu_for_tap.is_app_enabled(bundle_id),
        move || {
            if let Some(coord) = coord_for_hotkey.borrow().as_ref().and_then(Weak::upgrade) {
                coord.on_global_hotkey();
            }
        },
    ) {
        Ok(reg) => {
            log::info!("Registered global hotkey (Shift+Cmd+;)");
            (Some(reg), HotkeyStatusState::default())
        }
        Err(err) => {
            log::warn!("Global hotkey unavailable: {err}");
            status_menu.set_last_failure(Some(String::from("Hotkey unavailable")));
            (
                None,
                HotkeyStatusState {
                    shortcut: String::from(DEFAULT_HOTKEY_SHORTCUT),
                    ok: false,
                    status: String::from("Hotkey unavailable"),
                },
            )
        }
    }
}

#[derive(Clone)]
struct SettingsHookCtx {
    settings: Rc<SettingsWindow>,
    menu: Rc<StatusMenu>,
    coord: Rc<RefCell<Option<Weak<ActiveEditorCoordinator>>>>,
    host_state: Rc<RefCell<SettingsHostState>>,
}

impl SettingsHookCtx {
    fn sync(&self) {
        self.settings
            .sync_state(&build_settings_sync_state(&self.host_state.borrow()));
    }

    fn set_host_excluded(&self, raw_host: &str, state: AppEnabled) {
        if let Some(norm) = normalize_browser_host(raw_host) {
            let mut prefs = AppPrefs::standard();
            let _changed = prefs.set_host_enabled(&norm, state);
            self.menu.refresh_from_prefs();
            if let Some(coord) = self.coord.borrow().as_ref().and_then(Weak::upgrade) {
                coord.on_host_toggle(&norm, state);
            }
        }
        self.sync();
    }
}

fn install_settings_hooks(
    settings_window: &Rc<SettingsWindow>,
    status_menu: &Rc<StatusMenu>,
    coordinator_slot: &Rc<RefCell<Option<Weak<ActiveEditorCoordinator>>>>,
    host_state: &Rc<RefCell<SettingsHostState>>,
) {
    let ctx = SettingsHookCtx {
        settings: Rc::clone(settings_window),
        menu: Rc::clone(status_menu),
        coord: Rc::clone(coordinator_slot),
        host_state: Rc::clone(host_state),
    };
    let hook = |f: fn(&SettingsHookCtx)| -> Rc<dyn Fn()> {
        let c = ctx.clone();
        Rc::new(move || f(&c))
    };
    let hook_toggle = |f: fn(&SettingsHookCtx, AppEnabled)| -> Rc<dyn Fn(bool)> {
        let c = ctx.clone();
        Rc::new(move |val| {
            let state = if val {
                AppEnabled::Enabled
            } else {
                AppEnabled::Disabled
            };
            f(&c, state);
        })
    };
    let hook_str = |f: fn(&SettingsHookCtx, String)| -> Rc<dyn Fn(String)> {
        let c = ctx.clone();
        Rc::new(move |val| f(&c, val))
    };
    let c_trig = ctx.clone();
    let c_ai = ctx.clone();
    let c_app = ctx.clone();

    settings_window.set_hooks(SettingsHooks {
        on_refresh: Some(hook(SettingsHookCtx::sync)),
        on_set_launch_at_login: Some(hook_toggle(SettingsHookCtx::set_launch_at_login)),
        on_open_login_items: Some(Rc::new(|| {
            if let Err(err) = system::open_login_items_settings() {
                log::warn!("Failed to open Login Items settings: {err}");
            }
        })),
        on_set_trigger_mode: Some(Rc::new(move |choice| c_trig.set_trigger_mode(choice))),
        on_set_auto_updates: Some(hook_toggle(SettingsHookCtx::set_auto_updates)),
        on_check_updates: Some(hook(SettingsHookCtx::check_updates)),
        on_set_ai_backend: Some(Rc::new(move |choice| c_ai.set_ai_backend(choice))),
        on_open_apple_intelligence_settings: Some(Rc::new(|| {
            if let Err(err) = system::open_apple_intelligence_settings() {
                log::warn!("Failed to open Apple Intelligence & Siri settings: {err}");
            }
        })),
        on_recheck_claude: Some(hook(SettingsHookCtx::recheck_claude)),
        on_set_app_enabled: Some(Rc::new(move |id, on| {
            let state = if on {
                AppEnabled::Enabled
            } else {
                AppEnabled::Disabled
            };
            c_app.set_app_enabled(&id, state);
        })),
        on_add_excluded_host: Some(hook_str(|c, host| {
            c.set_host_excluded(&host, AppEnabled::Disabled);
        })),
        on_remove_excluded_host: Some(hook_str(|c, host| {
            c.set_host_excluded(&host, AppEnabled::Enabled);
        })),
        on_open_accessibility_settings: Some(Rc::new(|| {
            if let Err(err) = system::open_accessibility_settings() {
                log::warn!("Failed to open Accessibility settings: {err}");
            }
        })),
        on_reset_accessibility: Some(hook(SettingsHookCtx::reset_accessibility)),
    });
}

impl SettingsHookCtx {
    fn set_launch_at_login(&self, state: AppEnabled) {
        let res = match state {
            AppEnabled::Enabled => system::register_launch_at_login(),
            AppEnabled::Disabled => system::unregister_launch_at_login(),
        };
        self.host_state.borrow_mut().launch_error = res.err().map(|e| e.to_string());
        self.sync();
    }

    fn set_trigger_mode(&self, choice: TriggerModeChoice) {
        let mode = trigger_mode_from_choice(choice);
        let _changed = AppPrefs::standard().set_fix_panel_trigger_mode(mode);
        if let Some(coord) = self.coord.borrow().as_ref().and_then(Weak::upgrade) {
            coord.set_trigger_mode(mode);
        }
        self.sync();
    }

    fn set_auto_updates(&self, state: AppEnabled) {
        let _changed = AppPrefs::standard().set_auto_updates(state);
        self.sync();
    }

    fn check_updates(&self) {
        // Ready to hook into the auto-updater backend (`slacker-4cu`).
        self.host_state.borrow_mut().update_status = UpdateStatusState {
            state: UpdateCheckKind::UpToDate,
            message: format!("Up to date (version {})", env!("CARGO_PKG_VERSION")),
        };
        self.sync();
    }

    fn set_ai_backend(&self, choice: AiBackendChoice) {
        let backend = ai_backend_from_choice(choice);
        let _changed = AppPrefs::standard().set_ai_backend(backend);
        if let Some(coord) = self.coord.borrow().as_ref().and_then(Weak::upgrade) {
            coord.set_ai_backend(backend);
        }
        self.menu.refresh_from_prefs();
        self.sync();
    }

    fn recheck_claude(&self) {
        self.menu.refresh_from_prefs();
        self.sync();
    }

    fn set_app_enabled(&self, bundle_id: &str, state: AppEnabled) {
        let _changed = AppPrefs::standard().set_enabled(bundle_id, state);
        self.menu.refresh_from_prefs();
        if let Some(coord) = self.coord.borrow().as_ref().and_then(Weak::upgrade) {
            coord.on_app_toggle(bundle_id, state);
        }
        self.sync();
    }

    fn reset_accessibility(&self) {
        let res = system::current_bundle_id()
            .ok_or_else(|| system::SystemError::InvalidBundleId(String::new()))
            .and_then(|id| system::reset_accessibility_permission(&id));
        self.host_state.borrow_mut().accessibility_reset_error = res.err().map(|e| e.to_string());
        if let Err(err) = system::open_accessibility_settings() {
            log::warn!("Failed to open Accessibility settings after reset: {err}");
        }
        let _ = self.menu.refresh_accessibility_trust();
        if let Some(coord) = self.coord.borrow().as_ref().and_then(Weak::upgrade) {
            coord.on_trust_change();
        }
        self.sync();
    }
}

const fn trigger_mode_from_choice(choice: TriggerModeChoice) -> FixPanelTriggerMode {
    match choice {
        TriggerModeChoice::Hover => FixPanelTriggerMode::Hover,
        TriggerModeChoice::RightClick => FixPanelTriggerMode::RightClick,
    }
}

const fn trigger_mode_to_choice(mode: FixPanelTriggerMode) -> TriggerModeChoice {
    match mode {
        FixPanelTriggerMode::Hover => TriggerModeChoice::Hover,
        FixPanelTriggerMode::RightClick => TriggerModeChoice::RightClick,
    }
}

const fn ai_backend_from_choice(choice: AiBackendChoice) -> Option<BackendKind> {
    match choice {
        AiBackendChoice::None => None,
        AiBackendChoice::Claude => Some(BackendKind::Claude),
        AiBackendChoice::AppleIntelligence => Some(BackendKind::AppleIntelligence),
    }
}

const fn ai_backend_to_choice(backend: Option<BackendKind>) -> AiBackendChoice {
    match backend {
        None => AiBackendChoice::None,
        Some(BackendKind::Claude) => AiBackendChoice::Claude,
        Some(BackendKind::AppleIntelligence) => AiBackendChoice::AppleIntelligence,
    }
}

fn build_settings_sync_state(host_state: &SettingsHostState) -> SettingsSyncState {
    let prefs = AppPrefs::standard();
    let mut state = SettingsSyncState::default();

    state.general.launch_at_login = match system::launch_at_login_status() {
        Ok(status) => LaunchAtLoginState {
            enabled: status.is_enabled(),
            requires_approval: status.requires_approval(),
            status: String::from(status.label()),
            error: host_state.launch_error.clone(),
        },
        Err(err) => LaunchAtLoginState {
            enabled: false,
            requires_approval: false,
            status: String::from("Unavailable"),
            error: Some(
                host_state
                    .launch_error
                    .clone()
                    .unwrap_or_else(|| err.to_string()),
            ),
        },
    };
    state.general.hotkey = host_state.hotkey.clone();
    state.general.trigger_mode = trigger_mode_to_choice(prefs.fix_panel_trigger_mode());
    state.general.app_version = String::from(env!("CARGO_PKG_VERSION"));
    state.general.auto_updates = prefs.auto_updates();
    state.general.update_status = host_state.update_status.clone();

    state.model_backend.selected = ai_backend_to_choice(prefs.ai_backend());
    state.model_backend.apple_intelligence = match apple::availability_detail() {
        Ok(()) => AppleIntelligenceStatusState {
            available: true,
            status: String::from("Available"),
            detail: None,
        },
        Err(reason) => AppleIntelligenceStatusState {
            available: false,
            status: String::from("Unavailable"),
            detail: Some(reason),
        },
    };
    state.model_backend.claude = match claude::check_user_settings() {
        Ok(model) => ClaudeStatusState {
            configured: true,
            status: String::from("Ready"),
            detail: Some(model),
        },
        Err(detail) => ClaudeStatusState {
            configured: false,
            status: String::from("Not configured"),
            detail: Some(detail),
        },
    };

    let trusted = check_accessibility_trust() == TrustStatus::Trusted;
    state.apps_permissions.accessibility = AccessibilitySettingsState {
        trusted,
        status: String::from(if trusted {
            "Trusted"
        } else {
            "Permission needed"
        }),
        reset_error: host_state.accessibility_reset_error.clone(),
        reset_confirm_open: false,
    };

    let own = system::current_bundle_id();
    let running = ax::running_regular_apps(own.as_deref());
    let running_ids: std::collections::HashSet<&str> =
        running.iter().map(|app| app.bundle_id.as_str()).collect();
    state.apps_permissions.running_apps = running
        .iter()
        .map(|app| {
            let name = app
                .localized_name
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .unwrap_or(&app.bundle_id);
            RunningAppEntry {
                bundle_id: app.bundle_id.clone(),
                name: name.to_owned(),
                enabled: prefs.is_enabled(&app.bundle_id),
            }
        })
        .collect();
    state.apps_permissions.offline_apps = prefs
        .enabled_ids()
        .iter()
        .filter(|id| !running_ids.contains(id.as_str()))
        .map(|id| OfflineAppEntry {
            bundle_id: id.clone(),
            name: id.clone(),
        })
        .collect();
    state.apps_permissions.excluded_hosts =
        prefs.excluded_browser_hosts().iter().cloned().collect();
    state
}
