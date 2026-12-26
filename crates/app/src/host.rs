//! `AppKit` `LSUIElement` host lifecycle wiring menu bar, global hotkey, and windows.

use std::{cell::RefCell, rc::Rc};

use nsh_platform_macos::{
    AppOptions, AppView, Root,
    objc2::{MainThreadMarker, MainThreadOnly as _, rc::Retained},
    objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSWindow,
        NSWindowCollectionBehavior, NSWindowStyleMask,
    },
    objc2_foundation::{NSPoint, NSRect, NSSize, NSString},
    set_ui_sets,
};
use slacker_ui::{EDITOR_DEFAULT_HEIGHT, EDITOR_DEFAULT_WIDTH};

use crate::{
    hotkey::{GlobalHotkey, HotkeySpec},
    menu::{AppState, MenuHooks, StatusMenu},
    prefs::AppPrefs,
    settings_window::SettingsWindow,
};

const EDITOR_TITLE: &str = "Slacker";

struct LiveEditor {
    window: Retained<NSWindow>,
    app_view: Rc<AppView>,
}

/// Lazy single-instance standalone editor window hosting [`slacker_ui::App`].
struct EditorWindow {
    mtm: MainThreadMarker,
    live: RefCell<Option<LiveEditor>>,
}

impl EditorWindow {
    const fn new(mtm: MainThreadMarker) -> Self {
        Self {
            mtm,
            live: RefCell::new(None),
        }
    }

    fn ensure_window(&self) {
        if self.live.borrow().is_some() {
            return;
        }
        let rect = NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(
                f64::from(EDITOR_DEFAULT_WIDTH),
                f64::from(EDITOR_DEFAULT_HEIGHT),
            ),
        );
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::Resizable;
        // SAFETY: `self.mtm` proves execution on the AppKit main thread, the style mask
        // and backing store are valid constants, and `defer: false` initializes the
        // window immediately for the lifetime of `LiveEditor`.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(self.mtm),
                rect,
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: `EditorWindow` retains `window` via `Retained` and reuses it across
        // close/reopen cycles rather than letting AppKit release it on close.
        unsafe {
            window.setReleasedWhenClosed(false);
        }
        window.setTitle(&NSString::from_str(EDITOR_TITLE));
        window.setCollectionBehavior(NSWindowCollectionBehavior::MoveToActiveSpace);
        window.center();

        let app_view = AppView::new(
            self.mtm,
            AppOptions {
                title: String::from(EDITOR_TITLE),
                size: (
                    i32::from(EDITOR_DEFAULT_WIDTH),
                    i32::from(EDITOR_DEFAULT_HEIGHT),
                ),
                ..AppOptions::default()
            },
        );
        app_view.load(Root::of::<slacker_ui::App>().into());
        window.setContentView(Some(&app_view.view()));

        *self.live.borrow_mut() = Some(LiveEditor { window, app_view });
    }

    fn open(&self) {
        self.ensure_window();
        let borrow = self.live.borrow();
        let Some(live) = borrow.as_ref() else {
            return;
        };
        if live.window.isMiniaturized() {
            live.window.deminiaturize(None);
        }
        // `NSApplication::activate()` brings an `LSUIElement` (`Accessory`) app
        // forward cleanly on macOS 14+ without the deprecated `ignoringOtherApps`.
        NSApplication::sharedApplication(self.mtm).activate();
        live.window.makeKeyAndOrderFront(None);
        live.window.orderFrontRegardless();
    }
}

impl Drop for EditorWindow {
    fn drop(&mut self) {
        if let Some(live) = self.live.borrow_mut().take() {
            live.window.orderOut(None);
            live.app_view.stop();
        }
    }
}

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

#[cfg(test)]
mod tests {
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;

    #[test]
    fn root_renders_title_and_status() {
        let mut app = Headless::start(EngineConfig::new(Root::of::<slacker_ui::App>()))
            .expect("headless NSH engine should start");
        app.first_render().expect("initial render should complete");
        let texts = app.screen().texts();
        assert!(
            texts.contains(&"Slacker"),
            "expected heading 'Slacker' in rendered texts: {texts:?}"
        );
        assert!(
            texts.iter().any(|line| line.contains("⌃⌥G")),
            "expected hotkey hint in rendered texts: {texts:?}"
        );
    }
}
