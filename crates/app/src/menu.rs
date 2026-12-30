//! macOS menu bar status item, opt-in menu, and Accessibility trust refresh.

use std::{cell::RefCell, collections::BTreeSet, fmt, rc::Rc};

use objc2::{
    DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSControlStateValue, NSControlStateValueOff,
    NSControlStateValueOn, NSEventModifierFlags, NSImage, NSMenu, NSMenuDelegate, NSMenuItem,
    NSStatusBar, NSStatusItem, NSVariableStatusItemLength, NSWorkspace,
};
use objc2_application_services::AXIsProcessTrusted;
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};

use slacker_ui::{
    AppInfo, AppMenuEntry, AppRunning, DEFAULT_ICON, MenuSnapshot, SnapshotInput, TrustStatus,
    build_snapshot, effective_state_with_highlights,
};
pub(crate) use slacker_ui::{AppState, HighlightsAvailability};

use crate::pasteboard::{FlashStyle, StatusIconFlash};
use crate::prefs::{AppEnabled, AppPrefs};
use crate::system;

/// Callback invoked when the user toggles an application's opt-in state.
pub(crate) type ToggleCallback = Rc<dyn Fn(&str, AppEnabled)>;

/// Callback invoked when Accessibility trust changes on menu open or refresh.
pub(crate) type TrustChangeCallback = Rc<dyn Fn(TrustStatus)>;

/// Callback invoked when the user chooses `Open Editor` from the menu.
pub(crate) type OpenEditorCallback = Rc<dyn Fn()>;

/// Callback invoked when the user chooses `Settings…` from the menu.
pub(crate) type SettingsCallback = Rc<dyn Fn()>;

/// Callback invoked when the user clicks `"Accessibility permission needed"`.
pub(crate) type OpenAccessibilitySettingsCallback = Rc<dyn Fn()>;

/// Optional callbacks invoked when the user interacts with the menu.
#[derive(Default)]
#[expect(
    clippy::struct_field_names,
    reason = "callback hook fields intentionally use the on_* naming convention"
)]
pub(crate) struct MenuHooks {
    pub(crate) on_toggle: Option<ToggleCallback>,
    pub(crate) on_trust_change: Option<TrustChangeCallback>,
    pub(crate) on_open_editor: Option<OpenEditorCallback>,
    pub(crate) on_open_settings: Option<SettingsCallback>,
    pub(crate) on_open_accessibility_settings: Option<OpenAccessibilitySettingsCallback>,
}

impl fmt::Debug for MenuHooks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuHooks")
            .field("has_on_toggle", &self.on_toggle.is_some())
            .field("has_on_trust_change", &self.on_trust_change.is_some())
            .field("has_on_open_editor", &self.on_open_editor.is_some())
            .field("has_on_open_settings", &self.on_open_settings.is_some())
            .field(
                "has_on_open_accessibility_settings",
                &self.on_open_accessibility_settings.is_some(),
            )
            .finish()
    }
}

/// Checks current macOS Accessibility trust without prompting.
pub(crate) fn check_accessibility_trust() -> TrustStatus {
    // SAFETY: `AXIsProcessTrusted` takes no arguments and is safe to call from any thread.
    let trusted = unsafe { AXIsProcessTrusted() };
    if trusted {
        TrustStatus::Trusted
    } else {
        TrustStatus::Untrusted
    }
}

struct MenuController {
    requested_state: AppState,
    trust: TrustStatus,
    highlights: HighlightsAvailability,
    last_failure: Option<String>,
    prefs: AppPrefs,
    hooks: MenuHooks,
}

impl fmt::Debug for MenuController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuController")
            .field("requested_state", &self.requested_state)
            .field("trust", &self.trust)
            .field("highlights", &self.highlights)
            .field("last_failure", &self.last_failure)
            .field("prefs", &self.prefs)
            .field("hooks", &self.hooks)
            .finish()
    }
}

impl MenuController {
    fn refresh_trust(&mut self) -> (TrustStatus, bool) {
        let next = check_accessibility_trust();
        let changed = next != self.trust;
        self.trust = next;
        (next, changed)
    }

    fn effective_state(&self) -> AppState {
        effective_state_with_highlights(self.requested_state, self.trust, self.highlights)
    }

    fn snapshot(
        &self,
        frontmost: Option<&AppInfo>,
        running: &[AppInfo],
        own: Option<&str>,
    ) -> MenuSnapshot {
        let effective = self.effective_state();
        build_snapshot(&SnapshotInput {
            requested_state: effective,
            trust: self.trust,
            last_failure: self.last_failure.as_deref(),
            frontmost,
            running_apps: running,
            enabled_ids: self.prefs.enabled_ids(),
            own_bundle_id: own,
        })
    }
}

struct DelegateIvars {
    controller: Rc<RefCell<MenuController>>,
    flash: Rc<StatusIconFlash>,
    mtm: MainThreadMarker,
}

define_class!(
    // SAFETY:
    // - `NSObject` has no subclassing requirements.
    // - `MenuDelegate` does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateIvars]
    #[name = "SlackerMenuDelegate"]
    struct MenuDelegate;

    unsafe impl NSObjectProtocol for MenuDelegate {}

    unsafe impl NSMenuDelegate for MenuDelegate {
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, menu: &NSMenu) {
            let ivars = self.ivars();
            let (trust, callback) = {
                let mut controller = ivars.controller.borrow_mut();
                let (trust, changed) = controller.refresh_trust();
                let callback = changed
                    .then(|| controller.hooks.on_trust_change.as_ref().map(Rc::clone))
                    .flatten();
                (trust, callback)
            };
            if let Some(callback) = callback {
                callback(trust);
            }
            let frontmost = frontmost_app_info();
            let running = running_app_infos();
            let own = system::current_bundle_id();
            let (effective, snapshot) = {
                let controller = ivars.controller.borrow();
                (
                    controller.effective_state(),
                    controller.snapshot(frontmost.as_ref(), &running, own.as_deref()),
                )
            };
            ivars.flash.set_default_icon(effective.icon_appearance());
            populate_menu(ivars.mtm, menu, self, effective, &snapshot);
        }
    }

    impl MenuDelegate {
        #[unsafe(method(toggleApp:))]
        fn toggle_app(&self, sender: &NSMenuItem) {
            let Some(bundle_id) = represented_bundle_id(sender) else {
                return;
            };
            let ivars = self.ivars();
            let result = {
                let mut controller = ivars.controller.borrow_mut();
                let new_state = controller.prefs.toggle(&bundle_id);
                let callback = controller.hooks.on_toggle.as_ref().map(Rc::clone);
                new_state.map(|state| (state, callback))
            };
            if let Some((new_state, Some(callback))) = result {
                callback(&bundle_id, new_state);
            }
        }

        #[unsafe(method(openEditor:))]
        fn open_editor(&self, _sender: &NSMenuItem) {
            let callback = self
                .ivars()
                .controller
                .borrow()
                .hooks
                .on_open_editor
                .as_ref()
                .map(Rc::clone);
            if let Some(callback) = callback {
                callback();
            }
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: &NSMenuItem) {
            let callback = self
                .ivars()
                .controller
                .borrow()
                .hooks
                .on_open_settings
                .as_ref()
                .map(Rc::clone);
            if let Some(callback) = callback {
                callback();
            }
        }

        #[unsafe(method(openAccessibilitySettings:))]
        fn open_accessibility_settings(&self, _sender: &NSMenuItem) {
            let callback = self
                .ivars()
                .controller
                .borrow()
                .hooks
                .on_open_accessibility_settings
                .as_ref()
                .map(Rc::clone);
            if let Some(callback) = callback {
                callback();
            }
        }

        #[unsafe(method(quitApp:))]
        fn quit_app(&self, _sender: &NSMenuItem) {
            NSApplication::sharedApplication(self.ivars().mtm).terminate(None);
        }
    }
);

impl MenuDelegate {
    fn new(
        mtm: MainThreadMarker,
        controller: Rc<RefCell<MenuController>>,
        flash: Rc<StatusIconFlash>,
    ) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(DelegateIvars {
            controller,
            flash,
            mtm,
        });
        // SAFETY: `NSObject::init` is valid to call on a freshly allocated subclass instance.
        unsafe { objc2::msg_send![super(this), init] }
    }
}

/// Owns Slacker's menu bar status item, its `NSMenu`, and its delegate.
pub(crate) struct StatusMenu {
    // Declared before `status_item` so any active flash cancels before removal.
    flash: Rc<StatusIconFlash>,
    status_item: Retained<NSStatusItem>,
    menu: Retained<NSMenu>,
    delegate: Retained<MenuDelegate>,
    controller: Rc<RefCell<MenuController>>,
    mtm: MainThreadMarker,
}

impl fmt::Debug for StatusMenu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StatusMenu")
            .field("controller", &self.controller.borrow())
            .finish_non_exhaustive()
    }
}

impl Drop for StatusMenu {
    fn drop(&mut self) {
        self.flash.reset();
        self.menu.setDelegate(None);
        self.menu.removeAllItems();
        NSStatusBar::systemStatusBar().removeStatusItem(&self.status_item);
    }
}

impl StatusMenu {
    /// Installs the menu bar status item and attaches its dynamically rebuilt menu.
    pub(crate) fn new(mtm: MainThreadMarker, prefs: AppPrefs, hooks: MenuHooks) -> Self {
        let trust = check_accessibility_trust();
        let controller = Rc::new(RefCell::new(MenuController {
            requested_state: AppState::Ready,
            trust,
            highlights: HighlightsAvailability::Available,
            last_failure: None,
            prefs,
            hooks,
        }));
        let status_item =
            NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        configure_status_button(mtm, &status_item);
        let flash = Rc::new(StatusIconFlash::new(mtm, status_item.clone()));
        let delegate = MenuDelegate::new(mtm, Rc::clone(&controller), Rc::clone(&flash));

        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        let delegate_proto: &ProtocolObject<dyn NSMenuDelegate> =
            ProtocolObject::from_ref(&*delegate);
        menu.setDelegate(Some(delegate_proto));
        status_item.setMenu(Some(&menu));

        let this = Self {
            flash,
            status_item,
            menu,
            delegate,
            controller,
            mtm,
        };
        this.rebuild_now();
        this
    }

    /// Sets the requested high-level state shown on the menu's first line.
    pub(crate) fn set_state(&self, state: AppState) {
        let effective = {
            let mut controller = self.controller.borrow_mut();
            controller.requested_state = state;
            controller.effective_state()
        };
        self.flash.set_default_icon(effective.icon_appearance());
        self.rebuild_now();
    }

    /// Updates whether the focused opted-in prose field exposes character screen bounds.
    pub(crate) fn set_highlights_availability(&self, availability: HighlightsAvailability) {
        let effective = {
            let mut controller = self.controller.borrow_mut();
            if controller.highlights == availability {
                return;
            }
            controller.highlights = availability;
            controller.effective_state()
        };
        self.flash.set_default_icon(effective.icon_appearance());
        self.rebuild_now();
    }

    /// Returns the effective state after accounting for Accessibility trust.
    #[expect(
        dead_code,
        reason = "kept for menu state inspection and future callers"
    )]
    pub(crate) fn state(&self) -> AppState {
        self.controller.borrow().effective_state()
    }

    /// Sets or clears the last-failure label (e.g. from `FixError::label()` / `ClaudeError::label()`).
    pub(crate) fn set_last_failure(&self, failure: Option<String>) {
        self.controller.borrow_mut().last_failure = failure;
        self.rebuild_now();
    }

    /// Re-checks Accessibility trust immediately and updates the menu.
    #[expect(
        dead_code,
        reason = "kept for explicit trust refresh and Settings in slacker-fgz"
    )]
    pub(crate) fn refresh_accessibility_trust(&self) -> TrustStatus {
        let (trust, callback) = {
            let mut controller = self.controller.borrow_mut();
            let (trust, changed) = controller.refresh_trust();
            let callback = changed
                .then(|| controller.hooks.on_trust_change.as_ref().map(Rc::clone))
                .flatten();
            (trust, callback)
        };
        if let Some(callback) = callback {
            callback(trust);
        }
        let effective = self.controller.borrow().effective_state();
        self.flash.set_default_icon(effective.icon_appearance());
        self.rebuild_now();
        trust
    }

    /// Returns whether `bundle_id` is currently opted in.
    pub(crate) fn is_app_enabled(&self, bundle_id: &str) -> bool {
        self.controller.borrow().prefs.is_enabled(bundle_id)
    }

    /// Returns a snapshot of all currently enabled bundle IDs.
    #[expect(dead_code, reason = "kept for Settings sync in slacker-fgz")]
    pub(crate) fn enabled_bundle_ids(&self) -> BTreeSet<String> {
        self.controller.borrow().prefs.enabled_ids().clone()
    }

    /// Temporarily flashes the menu bar status icon to confirm Copy or signal fallback.
    pub(crate) fn flash(&self, style: FlashStyle) {
        self.flash.flash(style);
    }

    fn rebuild_now(&self) {
        let frontmost = frontmost_app_info();
        let running = running_app_infos();
        let own = system::current_bundle_id();
        let (effective, snapshot) = {
            let controller = self.controller.borrow();
            (
                controller.effective_state(),
                controller.snapshot(frontmost.as_ref(), &running, own.as_deref()),
            )
        };
        populate_menu(self.mtm, &self.menu, &self.delegate, effective, &snapshot);
    }
}

fn configure_status_button(mtm: MainThreadMarker, status_item: &NSStatusItem) {
    let Some(button) = status_item.button(mtm) else {
        return;
    };
    let description = NSString::from_str(DEFAULT_ICON.accessibility_description);
    button.setToolTip(Some(&description));

    let symbol_name = NSString::from_str(DEFAULT_ICON.symbol_name);
    if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &symbol_name,
        Some(&description),
    ) {
        image.setTemplate(DEFAULT_ICON.is_template);
        button.setImage(Some(&image));
    } else {
        button.setTitle(&NSString::from_str(DEFAULT_ICON.fallback_title));
    }
}

fn populate_menu(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    delegate: &MenuDelegate,
    effective: AppState,
    snapshot: &MenuSnapshot,
) {
    menu.removeAllItems();
    menu.setAutoenablesItems(false);

    if state_item_opens_accessibility_settings(effective) {
        let state_item = make_item(
            mtm,
            &snapshot.state_line,
            Some(sel!(openAccessibilitySettings:)),
            "",
        );
        set_item_target(&state_item, delegate);
        state_item.setToolTip(Some(&NSString::from_str(
            "Open macOS Privacy & Security → Accessibility settings",
        )));
        menu.addItem(&state_item);
    } else {
        menu.addItem(&disabled_item(mtm, &snapshot.state_line));
    }
    if let Some(failure_line) = snapshot.last_failure_line.as_deref() {
        menu.addItem(&disabled_item(mtm, failure_line));
    }

    menu.addItem(&NSMenuItem::separatorItem(mtm));

    if let Some(frontmost) = snapshot.frontmost_toggle.as_ref() {
        menu.addItem(&toggle_app_item(
            mtm,
            delegate,
            &frontmost.title,
            &frontmost.bundle_id,
            frontmost.enabled,
            None,
        ));
    } else {
        menu.addItem(&disabled_item(mtm, "Enable for current app"));
    }

    let apps_item = make_item(mtm, "Apps", None, "");
    let apps_submenu = build_apps_submenu(mtm, delegate, &snapshot.apps);
    apps_item.setSubmenu(Some(&apps_submenu));
    menu.addItem(&apps_item);

    menu.addItem(&NSMenuItem::separatorItem(mtm));

    let open_editor_item = make_item(mtm, "Open Editor", Some(sel!(openEditor:)), "");
    set_item_target(&open_editor_item, delegate);
    menu.addItem(&open_editor_item);

    let settings_item = make_item(mtm, "Settings…", Some(sel!(openSettings:)), ",");
    settings_item.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
    set_item_target(&settings_item, delegate);
    menu.addItem(&settings_item);

    menu.addItem(&NSMenuItem::separatorItem(mtm));

    let quit_item = make_item(mtm, "Quit Slacker", Some(sel!(quitApp:)), "q");
    set_item_target(&quit_item, delegate);
    menu.addItem(&quit_item);
}

fn build_apps_submenu(
    mtm: MainThreadMarker,
    delegate: &MenuDelegate,
    entries: &[AppMenuEntry],
) -> Retained<NSMenu> {
    let submenu = NSMenu::new(mtm);
    submenu.setAutoenablesItems(false);

    if entries.is_empty() {
        submenu.addItem(&disabled_item(mtm, "No apps"));
        return submenu;
    }

    let mut saw_running = false;
    let mut added_offline_separator = false;
    for entry in entries {
        if entry.running == AppRunning::Running {
            saw_running = true;
        } else if saw_running && !added_offline_separator {
            submenu.addItem(&NSMenuItem::separatorItem(mtm));
            added_offline_separator = true;
        }

        let tooltip = match entry.running {
            AppRunning::Running => None,
            AppRunning::NotRunning => Some("Not currently running — click to disable"),
        };
        submenu.addItem(&toggle_app_item(
            mtm,
            delegate,
            &entry.title,
            &entry.bundle_id,
            entry.enabled,
            tooltip,
        ));
    }

    submenu
}

fn disabled_item(mtm: MainThreadMarker, title: &str) -> Retained<NSMenuItem> {
    let item = make_item(mtm, title, None, "");
    item.setEnabled(false);
    item
}

fn toggle_app_item(
    mtm: MainThreadMarker,
    delegate: &MenuDelegate,
    title: &str,
    bundle_id: &str,
    enabled: AppEnabled,
    tooltip: Option<&str>,
) -> Retained<NSMenuItem> {
    let item = make_item(mtm, title, Some(sel!(toggleApp:)), "");
    set_item_target(&item, delegate);
    item.setState(control_state(enabled));
    let represented = NSString::from_str(bundle_id);
    // SAFETY: `represented` is a valid Objective-C object (`NSString`) retained by `NSMenuItem`.
    unsafe { item.setRepresentedObject(Some(&represented)) };
    if let Some(tip) = tooltip {
        item.setToolTip(Some(&NSString::from_str(tip)));
    }
    item
}

fn make_item(
    mtm: MainThreadMarker,
    title: &str,
    action: Option<objc2::runtime::Sel>,
    key_equivalent: &str,
) -> Retained<NSMenuItem> {
    let ns_title = NSString::from_str(title);
    let ns_key = NSString::from_str(key_equivalent);
    // SAFETY: `NSMenuItem` is allocated on the main thread via `mtm`, strings are valid
    // `NSString` instances, and `action` is either `None` or a selector defined on `MenuDelegate`.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            mtm.alloc::<NSMenuItem>(),
            &ns_title,
            action,
            &ns_key,
        )
    }
}

fn set_item_target(item: &NSMenuItem, delegate: &MenuDelegate) {
    let target: &AnyObject = delegate;
    // SAFETY: `delegate` is kept alive by `StatusMenu` for at least as long as the menu item exists.
    unsafe { item.setTarget(Some(target)) };
}

fn represented_bundle_id(item: &NSMenuItem) -> Option<String> {
    let obj = item.representedObject()?;
    let ns_string = obj.downcast_ref::<NSString>()?;
    Some(ns_string.to_string())
}

const fn control_state(enabled: AppEnabled) -> NSControlStateValue {
    match enabled {
        AppEnabled::Enabled => NSControlStateValueOn,
        AppEnabled::Disabled => NSControlStateValueOff,
    }
}

const fn state_item_opens_accessibility_settings(state: AppState) -> bool {
    matches!(state, AppState::AccessibilityNeeded)
}

fn frontmost_app_info() -> Option<AppInfo> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let bundle_id = app.bundleIdentifier()?.to_string();
    let name = app
        .localizedName()
        .map(|n| n.to_string())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| bundle_id.clone());
    Some(AppInfo { bundle_id, name })
}

fn running_app_infos() -> Vec<AppInfo> {
    NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter(|app| {
            !app.isTerminated() && app.activationPolicy() == NSApplicationActivationPolicy::Regular
        })
        .filter_map(|app| {
            let bundle_id = app.bundleIdentifier()?.to_string();
            let name = app
                .localizedName()
                .map(|n| n.to_string())
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| bundle_id.clone());
            Some(AppInfo { bundle_id, name })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn menu_hooks_debug_tracks_editor_and_settings_callbacks() {
        let empty = super::MenuHooks::default();
        let empty_debug = format!("{empty:?}");
        assert!(
            empty_debug.contains("has_on_open_editor: false")
                && empty_debug.contains("has_on_open_settings: false")
                && empty_debug.contains("has_on_open_accessibility_settings: false"),
            "expected default MenuHooks to report no editor/settings/accessibility callbacks: {empty_debug}"
        );

        let wired = super::MenuHooks {
            on_open_editor: Some(std::rc::Rc::new(|| {})),
            on_open_settings: Some(std::rc::Rc::new(|| {})),
            on_open_accessibility_settings: Some(std::rc::Rc::new(|| {})),
            ..super::MenuHooks::default()
        };
        let wired_debug = format!("{wired:?}");
        assert!(
            wired_debug.contains("has_on_open_editor: true")
                && wired_debug.contains("has_on_open_settings: true")
                && wired_debug.contains("has_on_open_accessibility_settings: true"),
            "expected wired MenuHooks to report editor/settings/accessibility callbacks: {wired_debug}"
        );
    }

    #[test]
    fn only_accessibility_needed_state_item_is_clickable() {
        for state in super::AppState::ALL {
            assert_eq!(
                super::state_item_opens_accessibility_settings(state),
                state == super::AppState::AccessibilityNeeded,
                "unexpected clickability for {state:?}"
            );
        }
    }

    #[test]
    fn controller_reports_highlights_unavailable_and_respects_trust() {
        let suite = format!("com.slacker.tests.menu.{}", std::process::id());
        let prefs = crate::prefs::AppPrefs::for_suite(&suite)
            .expect("suite NSUserDefaults should initialize");
        let mut controller = super::MenuController {
            requested_state: super::AppState::Ready,
            trust: super::TrustStatus::Trusted,
            highlights: super::HighlightsAvailability::Unavailable,
            last_failure: None,
            prefs,
            hooks: super::MenuHooks::default(),
        };
        assert_eq!(
            controller.effective_state(),
            super::AppState::HighlightsUnavailable
        );
        assert_eq!(
            controller.snapshot(None, &[], None).state_line,
            "Highlights unavailable"
        );
        assert_eq!(
            controller.effective_state().icon_appearance(),
            slacker_ui::HIGHLIGHTS_UNAVAILABLE_ICON
        );

        controller.trust = super::TrustStatus::Untrusted;
        assert_eq!(
            controller.effective_state(),
            super::AppState::AccessibilityNeeded
        );
        assert_eq!(
            controller.effective_state().icon_appearance(),
            slacker_ui::DEFAULT_ICON
        );

        controller.trust = super::TrustStatus::Trusted;
        controller.highlights = super::HighlightsAvailability::Available;
        assert_eq!(controller.effective_state(), super::AppState::Ready);
        assert_eq!(
            controller.effective_state().icon_appearance(),
            slacker_ui::DEFAULT_ICON
        );

        let defaults = objc2_foundation::NSUserDefaults::standardUserDefaults();
        defaults.removePersistentDomainForName(&objc2_foundation::NSString::from_str(&suite));
    }
}
