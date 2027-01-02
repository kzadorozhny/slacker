//! macOS menu bar status item, flat opt-in menu, AX-only browser-host exclusion,
//! and live Accessibility / AI backend status refresh.

use std::{cell::RefCell, collections::BTreeSet, fmt, rc::Rc};

use objc2::{
    DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSApplication, NSControlStateValue, NSControlStateValueOff, NSControlStateValueOn,
    NSEventModifierFlags, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_application_services::AXIsProcessTrusted;
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};

use slacker_ui::{
    ActiveBrowserPage, AppInfo, BrowserHostRow, MenuSnapshot, NO_ACTIVE_APP_LABEL,
    STATUS_ITEM_RESTING_TOOLTIP, SettingsSection, SnapshotInput, StateLineAction, TrustStatus,
    build_snapshot, effective_state_with_highlights,
};
pub(crate) use slacker_ui::{AppState, HighlightsAvailability};

use crate::apple;
use crate::ax::{self, RunningApp};
use crate::backend::BackendKind;
use crate::claude::SettingsStore;
use crate::pasteboard::{FlashStyle, StatusIconFlash};
use crate::prefs::{AppEnabled, AppPrefs};
use crate::status_icon;
use crate::system;

/// Callback invoked when the user toggles an application or browser-host opt-in state.
pub(crate) type ToggleCallback = Rc<dyn Fn(&str, AppEnabled)>;

/// Callback invoked when Accessibility trust changes on menu open or refresh.
pub(crate) type TrustChangeCallback = Rc<dyn Fn(TrustStatus)>;

/// Callback invoked when the user chooses `Settings…` from the menu.
pub(crate) type SettingsCallback = Rc<dyn Fn()>;

/// Callback invoked when a menu item opens Settings directly to a specific pane.
pub(crate) type SettingsSectionCallback = Rc<dyn Fn(SettingsSection)>;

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
    pub(crate) on_toggle_host: Option<ToggleCallback>,
    pub(crate) on_trust_change: Option<TrustChangeCallback>,
    pub(crate) on_open_settings: Option<SettingsCallback>,
    pub(crate) on_open_settings_section: Option<SettingsSectionCallback>,
    pub(crate) on_open_accessibility_settings: Option<OpenAccessibilitySettingsCallback>,
}

impl fmt::Debug for MenuHooks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuHooks")
            .field("has_on_toggle", &self.on_toggle.is_some())
            .field("has_on_toggle_host", &self.on_toggle_host.is_some())
            .field("has_on_trust_change", &self.on_trust_change.is_some())
            .field("has_on_open_settings", &self.on_open_settings.is_some())
            .field(
                "has_on_open_settings_section",
                &self.on_open_settings_section.is_some(),
            )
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
    claude_settings: Option<SettingsStore>,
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
            .field("has_claude_settings", &self.claude_settings.is_some())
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

    fn refresh_backend_state(&mut self) {
        self.prefs.reload();
        let claude_status = if self
            .claude_settings
            .as_mut()
            .is_some_and(|store| store.load().is_ok())
        {
            ClaudeConfigStatus::Configured
        } else {
            ClaudeConfigStatus::NotConfigured
        };
        self.requested_state =
            backend_requested_state(self.prefs.ai_backend(), claude_status, apple::is_available);
    }

    fn effective_state(&self) -> AppState {
        effective_state_with_highlights(self.requested_state, self.trust, self.highlights)
    }

    fn snapshot(
        &self,
        frontmost: Option<&AppInfo>,
        browser_page: Option<&ActiveBrowserPage>,
        own: Option<&str>,
    ) -> MenuSnapshot {
        build_snapshot(&SnapshotInput {
            requested_state: self.requested_state,
            trust: self.trust,
            highlights: self.highlights,
            last_failure: self.last_failure.as_deref(),
            frontmost,
            browser_page,
            enabled_ids: self.prefs.enabled_ids(),
            excluded_hosts: self.prefs.excluded_browser_hosts(),
            own_bundle_id: own,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClaudeConfigStatus {
    Configured,
    NotConfigured,
}

/// Maps the persisted 3-state AI backend choice to the menu's requested state (ADR 0016).
fn backend_requested_state(
    backend: Option<BackendKind>,
    claude_status: ClaudeConfigStatus,
    apple_available: impl FnOnce() -> bool,
) -> AppState {
    match backend {
        None => AppState::Ready,
        Some(BackendKind::Claude) => match claude_status {
            ClaudeConfigStatus::Configured => AppState::Ready,
            ClaudeConfigStatus::NotConfigured => AppState::ClaudeNotConfigured,
        },
        Some(BackendKind::AppleIntelligence) => {
            if apple_available() {
                AppState::Ready
            } else {
                AppState::AppleIntelligenceUnavailable
            }
        }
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
                controller.refresh_backend_state();
                let callback = changed
                    .then(|| controller.hooks.on_trust_change.as_ref().map(Rc::clone))
                    .flatten();
                (trust, callback)
            };
            if let Some(callback) = callback {
                callback(trust);
            }
            let own = system::current_bundle_id();
            let frontmost_running = ax::frontmost_app();
            let frontmost_info = frontmost_running.as_ref().map(app_info_from_running);
            let browser_page = {
                let controller = ivars.controller.borrow();
                read_browser_page_for_frontmost(
                    frontmost_running.as_ref(),
                    own.as_deref(),
                    &controller.prefs,
                )
            };
            let (effective, snapshot) = {
                let controller = ivars.controller.borrow();
                (
                    controller.effective_state(),
                    controller.snapshot(frontmost_info.as_ref(), browser_page.as_ref(), own.as_deref()),
                )
            };
            ivars.flash.set_default_icon(effective.icon_appearance());
            populate_menu(ivars.mtm, menu, self, &snapshot);
        }
    }

    impl MenuDelegate {
        #[unsafe(method(toggleApp:))]
        fn toggle_app(&self, sender: &NSMenuItem) {
            let Some(bundle_id) = represented_string(sender) else {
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

        #[unsafe(method(toggleHost:))]
        fn toggle_host(&self, sender: &NSMenuItem) {
            let Some(host) = represented_string(sender) else {
                return;
            };
            let ivars = self.ivars();
            let result = {
                let mut controller = ivars.controller.borrow_mut();
                let new_state = controller.prefs.toggle_host_excluded(&host);
                let callback = controller.hooks.on_toggle_host.as_ref().map(Rc::clone);
                new_state.map(|state| (state, callback))
            };
            if let Some((new_state, Some(callback))) = result {
                callback(&host, new_state);
            }
        }

        #[unsafe(method(openManageApps:))]
        fn open_manage_apps(&self, _sender: &NSMenuItem) {
            self.invoke_open_settings_section(SettingsSection::AppsAndPermissions);
        }

        #[unsafe(method(openModelBackendSettings:))]
        fn open_model_backend_settings(&self, _sender: &NSMenuItem) {
            self.invoke_open_settings_section(SettingsSection::ModelBackend);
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

    fn invoke_open_settings_section(&self, section: SettingsSection) {
        let (section_cb, fallback_cb) = {
            let controller = self.ivars().controller.borrow();
            (
                controller
                    .hooks
                    .on_open_settings_section
                    .as_ref()
                    .map(Rc::clone),
                controller.hooks.on_open_settings.as_ref().map(Rc::clone),
            )
        };
        if let Some(callback) = section_cb {
            callback(section);
        } else if let Some(callback) = fallback_cb {
            callback();
        }
    }
}

/// Owns Slacker's menu bar status item, its flat `NSMenu`, and its delegate.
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
        let claude_settings = SettingsStore::default_path().map(SettingsStore::new);
        let mut inner = MenuController {
            requested_state: AppState::Ready,
            trust,
            highlights: HighlightsAvailability::Available,
            last_failure: None,
            prefs,
            claude_settings,
            hooks,
        };
        inner.refresh_backend_state();
        let initial_icon = inner.effective_state().icon_appearance();
        let controller = Rc::new(RefCell::new(inner));
        let status_item =
            NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        configure_status_button(mtm, &status_item, initial_icon);
        let flash = Rc::new(StatusIconFlash::with_default_icon(
            mtm,
            status_item.clone(),
            initial_icon,
        ));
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

    /// Reloads preferences, refreshes Accessibility trust and AI backend state,
    /// updates the status icon, and rebuilds the menu.
    pub(crate) fn refresh_from_prefs(&self) {
        let (trust, callback, effective) = {
            let mut controller = self.controller.borrow_mut();
            let (trust, changed) = controller.refresh_trust();
            controller.refresh_backend_state();
            let callback = changed
                .then(|| controller.hooks.on_trust_change.as_ref().map(Rc::clone))
                .flatten();
            (trust, callback, controller.effective_state())
        };
        if let Some(callback) = callback {
            callback(trust);
        }
        self.flash.set_default_icon(effective.icon_appearance());
        self.rebuild_now();
    }

    /// Re-checks Accessibility trust immediately and updates the menu.
    #[expect(
        dead_code,
        reason = "kept for explicit trust refresh and Settings sync"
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

    /// Returns whether `host` is currently globally excluded across opted-in browsers.
    pub(crate) fn is_host_excluded(&self, host: &str) -> bool {
        self.controller.borrow().prefs.is_host_excluded(host)
    }

    /// Returns a snapshot of all currently enabled bundle IDs.
    #[expect(dead_code, reason = "kept for Settings sync")]
    pub(crate) fn enabled_bundle_ids(&self) -> BTreeSet<String> {
        self.controller.borrow().prefs.enabled_ids().clone()
    }

    /// Temporarily flashes the menu bar status icon to confirm explicit Copy actions.
    pub(crate) fn flash(&self, style: FlashStyle) {
        self.flash.flash(style);
    }

    fn rebuild_now(&self) {
        let own = system::current_bundle_id();
        let frontmost_running = ax::frontmost_app();
        let frontmost_info = frontmost_running.as_ref().map(app_info_from_running);
        let browser_page = {
            let controller = self.controller.borrow();
            read_browser_page_for_frontmost(
                frontmost_running.as_ref(),
                own.as_deref(),
                &controller.prefs,
            )
        };
        let snapshot = self.controller.borrow().snapshot(
            frontmost_info.as_ref(),
            browser_page.as_ref(),
            own.as_deref(),
        );
        populate_menu(self.mtm, &self.menu, &self.delegate, &snapshot);
    }
}

fn app_info_from_running(app: &RunningApp) -> AppInfo {
    let name = app
        .localized_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(&app.bundle_id);
    AppInfo {
        bundle_id: app.bundle_id.clone(),
        name: name.to_owned(),
    }
}

fn read_browser_page_for_frontmost(
    frontmost: Option<&RunningApp>,
    own_bundle_id: Option<&str>,
    prefs: &AppPrefs,
) -> Option<ActiveBrowserPage> {
    let app = frontmost?;
    let bundle_id = app.bundle_id.trim();
    if bundle_id.is_empty()
        || own_bundle_id.is_some_and(|own| own.trim() == bundle_id)
        || !prefs.is_enabled(bundle_id)
        || !ax::is_supported_browser_bundle(bundle_id)
    {
        return None;
    }
    let page = ax::read_active_browser_page(app.pid, bundle_id);
    (!matches!(page, ActiveBrowserPage::Unreadable)).then_some(page)
}

fn configure_status_button(
    mtm: MainThreadMarker,
    status_item: &NSStatusItem,
    appearance: slacker_ui::IconAppearance,
) {
    let Some(button) = status_item.button(mtm) else {
        return;
    };
    let tooltip = NSString::from_str(STATUS_ITEM_RESTING_TOOLTIP);
    button.setToolTip(Some(&tooltip));

    if let Some(image) = status_icon::status_bar_image(appearance) {
        button.setImage(Some(&image));
    } else {
        button.setTitle(&NSString::from_str(appearance.fallback_title));
    }
}

fn populate_menu(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    delegate: &MenuDelegate,
    snapshot: &MenuSnapshot,
) {
    menu.removeAllItems();
    menu.setAutoenablesItems(false);

    match snapshot.state_action {
        Some(StateLineAction::OpenAccessibilitySettings) => {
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
        }
        Some(StateLineAction::OpenModelBackendSettings) => {
            let state_item = make_item(
                mtm,
                &snapshot.state_line,
                Some(sel!(openModelBackendSettings:)),
                "",
            );
            set_item_target(&state_item, delegate);
            state_item.setToolTip(Some(&NSString::from_str(
                "Open Slacker Settings → Model / Backend",
            )));
            menu.addItem(&state_item);
        }
        None => {
            menu.addItem(&disabled_item(mtm, &snapshot.state_line));
        }
    }
    if let Some(failure_line) = snapshot.last_failure_line.as_deref() {
        menu.addItem(&disabled_item(mtm, failure_line));
    }

    menu.addItem(&NSMenuItem::separatorItem(mtm));

    let checking_header = NSMenuItem::sectionHeaderWithTitle(&NSString::from_str("Checking"), mtm);
    menu.addItem(&checking_header);

    if let Some(frontmost) = snapshot.frontmost_toggle.as_ref() {
        menu.addItem(&toggle_item(
            mtm,
            delegate,
            &frontmost.title,
            &frontmost.bundle_id,
            sel!(toggleApp:),
            frontmost.enabled,
        ));
    } else {
        menu.addItem(&disabled_item(mtm, NO_ACTIVE_APP_LABEL));
    }

    if let Some(host_row) = snapshot.browser_host.as_ref() {
        match host_row {
            BrowserHostRow::Toggle { host, enabled } => {
                menu.addItem(&toggle_item(
                    mtm,
                    delegate,
                    host,
                    host,
                    sel!(toggleHost:),
                    *enabled,
                ));
            }
            BrowserHostRow::NonHost { title } => {
                menu.addItem(&disabled_item(mtm, title));
            }
        }
    }

    let manage_apps_item = make_item(mtm, "Manage Apps…", Some(sel!(openManageApps:)), "");
    set_item_target(&manage_apps_item, delegate);
    menu.addItem(&manage_apps_item);

    menu.addItem(&NSMenuItem::separatorItem(mtm));

    let settings_item = make_item(mtm, "Settings…", Some(sel!(openSettings:)), ",");
    settings_item.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
    set_item_target(&settings_item, delegate);
    menu.addItem(&settings_item);

    menu.addItem(&NSMenuItem::separatorItem(mtm));

    let quit_item = make_item(mtm, "Quit Slacker", Some(sel!(quitApp:)), "q");
    set_item_target(&quit_item, delegate);
    menu.addItem(&quit_item);
}

fn disabled_item(mtm: MainThreadMarker, title: &str) -> Retained<NSMenuItem> {
    let item = make_item(mtm, title, None, "");
    item.setEnabled(false);
    item
}

fn toggle_item(
    mtm: MainThreadMarker,
    delegate: &MenuDelegate,
    title: &str,
    represented: &str,
    action: objc2::runtime::Sel,
    enabled: AppEnabled,
) -> Retained<NSMenuItem> {
    let item = make_item(mtm, title, Some(action), "");
    set_item_target(&item, delegate);
    item.setState(control_state(enabled));
    let represented_str = NSString::from_str(represented);
    // SAFETY: `represented_str` is a valid Objective-C object (`NSString`) retained by `NSMenuItem`.
    unsafe { item.setRepresentedObject(Some(&represented_str)) };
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

fn represented_string(item: &NSMenuItem) -> Option<String> {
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

#[cfg(test)]
mod tests {
    use super::{
        AppState, BackendKind, ClaudeConfigStatus, HighlightsAvailability, MenuController,
        MenuHooks, TrustStatus, backend_requested_state,
    };

    #[test]
    fn menu_hooks_debug_tracks_all_callbacks() {
        let empty = MenuHooks::default();
        let empty_debug = format!("{empty:?}");
        assert!(
            empty_debug.contains("has_on_toggle: false")
                && empty_debug.contains("has_on_toggle_host: false")
                && empty_debug.contains("has_on_open_settings_section: false")
                && empty_debug.contains("has_on_open_settings: false")
                && empty_debug.contains("has_on_open_accessibility_settings: false"),
            "unexpected default MenuHooks debug: {empty_debug}"
        );

        let wired = MenuHooks {
            on_toggle: Some(std::rc::Rc::new(|_, _| {})),
            on_toggle_host: Some(std::rc::Rc::new(|_, _| {})),
            on_open_settings: Some(std::rc::Rc::new(|| {})),
            on_open_settings_section: Some(std::rc::Rc::new(|_| {})),
            on_open_accessibility_settings: Some(std::rc::Rc::new(|| {})),
            ..MenuHooks::default()
        };
        let wired_debug = format!("{wired:?}");
        assert!(
            wired_debug.contains("has_on_toggle: true")
                && wired_debug.contains("has_on_toggle_host: true")
                && wired_debug.contains("has_on_open_settings: true")
                && wired_debug.contains("has_on_open_settings_section: true")
                && wired_debug.contains("has_on_open_accessibility_settings: true"),
            "unexpected wired MenuHooks debug: {wired_debug}"
        );
    }

    #[test]
    fn backend_requested_state_enforces_adr_0016() {
        assert_eq!(
            backend_requested_state(None, ClaudeConfigStatus::NotConfigured, || false),
            AppState::Ready,
            "AI None must stay local-only Ready even when providers are unavailable"
        );
        assert_eq!(
            backend_requested_state(
                Some(BackendKind::Claude),
                ClaudeConfigStatus::NotConfigured,
                || true,
            ),
            AppState::ClaudeNotConfigured
        );
        assert_eq!(
            backend_requested_state(
                Some(BackendKind::Claude),
                ClaudeConfigStatus::Configured,
                || false,
            ),
            AppState::Ready
        );
        assert_eq!(
            backend_requested_state(
                Some(BackendKind::AppleIntelligence),
                ClaudeConfigStatus::NotConfigured,
                || false,
            ),
            AppState::AppleIntelligenceUnavailable
        );
        assert_eq!(
            backend_requested_state(
                Some(BackendKind::AppleIntelligence),
                ClaudeConfigStatus::NotConfigured,
                || true,
            ),
            AppState::Ready
        );
    }

    #[test]
    fn controller_enforces_state_precedence_and_icons() {
        let suite = format!("com.slacker.tests.menu.{}", std::process::id());
        let prefs = crate::prefs::AppPrefs::for_suite(&suite)
            .expect("suite NSUserDefaults should initialize");
        let mut controller = MenuController {
            requested_state: AppState::Ready,
            trust: TrustStatus::Trusted,
            highlights: HighlightsAvailability::Unavailable,
            last_failure: None,
            prefs,
            claude_settings: None,
            hooks: MenuHooks::default(),
        };
        assert_eq!(
            controller.effective_state(),
            AppState::HighlightsUnavailable
        );
        assert_eq!(
            controller.snapshot(None, None, None).state_line,
            "Highlights unavailable"
        );
        assert_eq!(
            controller.effective_state().icon_appearance(),
            slacker_ui::HIGHLIGHTS_UNAVAILABLE_ICON
        );

        controller.requested_state = AppState::ClaudeNotConfigured;
        assert_eq!(controller.effective_state(), AppState::ClaudeNotConfigured);
        assert_eq!(
            controller.effective_state().icon_appearance(),
            slacker_ui::NEEDS_ATTENTION_ICON
        );

        controller.trust = TrustStatus::Untrusted;
        assert_eq!(controller.effective_state(), AppState::AccessibilityNeeded);
        assert_eq!(
            controller.effective_state().icon_appearance(),
            slacker_ui::NEEDS_ATTENTION_ICON
        );

        controller.trust = TrustStatus::Trusted;
        controller.requested_state = AppState::Ready;
        controller.highlights = HighlightsAvailability::Available;
        assert_eq!(controller.effective_state(), AppState::Ready);
        assert_eq!(
            controller.effective_state().icon_appearance(),
            slacker_ui::DEFAULT_ICON
        );

        let defaults = objc2_foundation::NSUserDefaults::standardUserDefaults();
        defaults.removePersistentDomainForName(&objc2_foundation::NSString::from_str(&suite));
    }
}
