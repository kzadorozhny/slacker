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

use crate::{
    active_editor::ActiveEditorCoordinator,
    app_test_hook,
    hotkey::{GlobalHotkey, HotkeySpec},
    menu::{MenuHooks, StatusMenu},
    prefs::AppPrefs,
    system,
    windows::{FixPanel, SettingsWindow},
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

    let coordinator_slot: Rc<RefCell<Option<Weak<ActiveEditorCoordinator>>>> =
        Rc::new(RefCell::new(None));
    let coord_for_toggle = Rc::clone(&coordinator_slot);
    let coord_for_host_toggle = Rc::clone(&coordinator_slot);
    let coord_for_trust = Rc::clone(&coordinator_slot);
    let settings_for_menu = Rc::clone(&settings_window);
    let settings_for_section = Rc::clone(&settings_window);
    let hooks = MenuHooks {
        on_toggle: Some(Rc::new(move |bundle_id, state| {
            log::info!("Toggled app opt-in: {bundle_id} -> {state:?}");
            if let Some(coord) = coord_for_toggle.borrow().as_ref().and_then(Weak::upgrade) {
                coord.on_app_toggle(bundle_id, state);
            }
        })),
        on_toggle_host: Some(Rc::new(move |host, state| {
            log::info!("Toggled browser host: {host} -> {state:?}");
            if let Some(coord) = coord_for_host_toggle
                .borrow()
                .as_ref()
                .and_then(Weak::upgrade)
            {
                coord.on_host_toggle(host, state);
            }
        })),
        on_trust_change: Some(Rc::new(move |trust| {
            log::info!("Accessibility trust changed: {trust:?}");
            if let Some(coord) = coord_for_trust.borrow().as_ref().and_then(Weak::upgrade) {
                coord.on_trust_change();
            }
        })),
        on_open_settings: Some(Rc::new(move || settings_for_menu.open())),
        on_open_settings_section: Some(Rc::new(move |section| {
            settings_for_section.show_section(section);
        })),
        on_open_accessibility_settings: Some(Rc::new(|| {
            if let Err(err) = system::open_accessibility_settings() {
                log::warn!("Failed to open Accessibility settings: {err}");
            }
        })),
    };
    let status_menu = Rc::new(StatusMenu::new(mtm, AppPrefs::standard(), hooks));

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

    let coord_for_hotkey = Rc::clone(&coordinator_slot);
    let hotkey = match GlobalHotkey::register(mtm, HotkeySpec::DEFAULT, move || {
        if let Some(coord) = coord_for_hotkey.borrow().as_ref().and_then(Weak::upgrade) {
            coord.on_global_hotkey();
        }
    }) {
        Ok(reg) => {
            log::info!("Registered global hotkey (Ctrl+Option+G)");
            Some(reg)
        }
        Err(err) => {
            log::warn!("Global hotkey unavailable: {err}");
            status_menu.set_last_failure(Some(String::from("Hotkey unavailable")));
            None
        }
    };

    let _app_test_hook = app_test_hook::maybe_start(
        mtm,
        Rc::clone(&fix_panel),
        coordinator.as_ref().map(Rc::clone),
    );

    app.run();
    if let Some(coord) = coordinator {
        coord.shutdown();
    }
    drop(hotkey);
    log::info!("Slacker menu bar host exited");
}
