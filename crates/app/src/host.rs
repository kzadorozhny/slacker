//! `AppKit` `LSUIElement` host lifecycle wiring menu bar, global hotkey, and windows.

use std::rc::Rc;

use nsh_platform_macos::{
    objc2::MainThreadMarker,
    objc2_app_kit::{NSApplication, NSApplicationActivationPolicy},
    set_ui_sets,
};

use crate::{
    hotkey::{GlobalHotkey, HotkeySpec},
    menu::{AppState, MenuHooks, StatusMenu},
    prefs::AppPrefs,
    windows::{EditorWindow, SettingsWindow},
};

/// Launches the `AppKit` event loop as an `LSUIElement` menu bar app.
pub(crate) fn run() {
    log::info!("Launching Slacker menu bar host");
    let mtm = MainThreadMarker::new().expect("Slacker must run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    set_ui_sets(vec![nsh_base::registry()]);

    let editor_window = Rc::new(EditorWindow::new(mtm));
    let settings_window = Rc::new(SettingsWindow::new(mtm));

    let editor_for_menu = Rc::clone(&editor_window);
    let settings_for_menu = Rc::clone(&settings_window);
    let hooks = MenuHooks {
        on_toggle: Some(Rc::new(|bundle_id, state| {
            log::info!("Toggled app opt-in: {bundle_id} -> {state:?}");
        })),
        on_trust_change: Some(Rc::new(|trust| {
            log::info!("Accessibility trust changed: {trust:?}");
        })),
        on_open_editor: Some(Rc::new(move || editor_for_menu.open())),
        on_open_settings: Some(Rc::new(move || settings_for_menu.open())),
    };
    let status_menu = StatusMenu::new(mtm, AppPrefs::standard(), hooks);

    let editor_for_hotkey = Rc::clone(&editor_window);
    let hotkey = match GlobalHotkey::register(mtm, HotkeySpec::DEFAULT, move || {
        editor_for_hotkey.open();
    }) {
        Ok(reg) => {
            log::info!("Registered global hotkey (Ctrl+Option+G)");
            Some(reg)
        }
        Err(err) => {
            log::warn!("Global hotkey unavailable: {err}");
            status_menu.set_state(AppState::HotkeyUnavailable);
            None
        }
    };

    app.run();
    drop(hotkey);
    log::info!("Slacker menu bar host exited");
}
