//! macOS menu bar status item, opt-in menu, and Accessibility trust refresh.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fmt,
    rc::Rc,
};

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
use objc2_foundation::{NSBundle, NSObject, NSObjectProtocol, NSString};

use crate::pasteboard::{FlashStyle, StatusIconFlash};
use crate::prefs::{AppEnabled, AppPrefs};

/// High-level status shown as the first item in Slacker's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppState {
    Ready,
    AccessibilityNeeded,
    ClaudeNotConfigured,
    Preparing,
    HotkeyUnavailable,
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "unused menu state kept for future status transitions"
        )
    )]
    Waiting,
}

impl AppState {
    /// Human-readable menu label for this state.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::AccessibilityNeeded => "Accessibility permission needed",
            Self::ClaudeNotConfigured => "Claude not configured",
            Self::Preparing => "Preparing",
            Self::HotkeyUnavailable => "Hotkey unavailable",
            Self::Waiting => "Waiting",
        }
    }
}

/// Result of checking whether this process holds Accessibility permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrustStatus {
    Trusted,
    Untrusted,
}

/// Whether an app shown in the Apps submenu is currently running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppRunning {
    Running,
    NotRunning,
}

/// Minimal identity information for an application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AppInfo {
    pub(crate) bundle_id: String,
    pub(crate) name: String,
}

/// One row in the Apps submenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AppMenuEntry {
    pub(crate) bundle_id: String,
    pub(crate) title: String,
    pub(crate) enabled: AppEnabled,
    pub(crate) running: AppRunning,
}

/// Frontmost-app toggle item shown above the Apps submenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FrontmostToggle {
    pub(crate) bundle_id: String,
    pub(crate) title: String,
    pub(crate) enabled: AppEnabled,
}

/// Pure representation of the menu contents at the moment it opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MenuSnapshot {
    pub(crate) state_line: String,
    pub(crate) last_failure_line: Option<String>,
    pub(crate) frontmost_toggle: Option<FrontmostToggle>,
    pub(crate) apps: Vec<AppMenuEntry>,
}

/// Inputs used to build a [`MenuSnapshot`].
#[derive(Debug)]
struct SnapshotInput<'a> {
    requested_state: AppState,
    trust: TrustStatus,
    last_failure: Option<&'a str>,
    frontmost: Option<&'a AppInfo>,
    running_apps: &'a [AppInfo],
    enabled_ids: &'a BTreeSet<String>,
    own_bundle_id: Option<&'a str>,
}

/// Callback invoked when the user toggles an application's opt-in state.
pub(crate) type ToggleCallback = Rc<dyn Fn(&str, AppEnabled)>;

/// Callback invoked when Accessibility trust changes on menu open or refresh.
pub(crate) type TrustChangeCallback = Rc<dyn Fn(TrustStatus)>;

/// Callback invoked when the user chooses `Open Editor` from the menu.
pub(crate) type OpenEditorCallback = Rc<dyn Fn()>;

/// Callback invoked when the user chooses `Settings…` from the menu.
pub(crate) type SettingsCallback = Rc<dyn Fn()>;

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
}

impl fmt::Debug for MenuHooks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuHooks")
            .field("has_on_toggle", &self.on_toggle.is_some())
            .field("has_on_trust_change", &self.on_trust_change.is_some())
            .field("has_on_open_editor", &self.on_open_editor.is_some())
            .field("has_on_open_settings", &self.on_open_settings.is_some())
            .finish()
    }
}

/// Computes the displayed state after applying current Accessibility trust.
pub(crate) const fn effective_state(requested: AppState, trust: TrustStatus) -> AppState {
    match (requested, trust) {
        (_, TrustStatus::Untrusted) => AppState::AccessibilityNeeded,
        (AppState::AccessibilityNeeded, TrustStatus::Trusted) => AppState::Ready,
        (state, TrustStatus::Trusted) => state,
    }
}

/// Formats a decoupled last-failure label (e.g. from `FixError::label()` / `ClaudeError::label()`).
pub(crate) fn format_last_failure(last_failure: Option<&str>) -> Option<String> {
    let trimmed = last_failure?.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(format!("Last failure: {trimmed}"))
    }
}

/// Builds the frontmost-app toggle entry, excluding Slacker itself and blank IDs.
pub(crate) fn build_frontmost_toggle(
    frontmost: Option<&AppInfo>,
    enabled_ids: &BTreeSet<String>,
    own_bundle_id: Option<&str>,
) -> Option<FrontmostToggle> {
    let app = frontmost?;
    let bundle_id = app.bundle_id.trim();
    if bundle_id.is_empty() || own_bundle_id.is_some_and(|own| own.trim() == bundle_id) {
        return None;
    }
    let name = app.name.trim();
    let display_name = if name.is_empty() { bundle_id } else { name };
    let enabled = if enabled_ids.contains(bundle_id) {
        AppEnabled::Enabled
    } else {
        AppEnabled::Disabled
    };
    Some(FrontmostToggle {
        bundle_id: bundle_id.to_owned(),
        title: format!("Enable for {display_name}"),
        enabled,
    })
}

/// Builds the Apps submenu entries: running apps first, then enabled non-running apps.
pub(crate) fn build_app_menu_entries(
    running_apps: &[AppInfo],
    enabled_ids: &BTreeSet<String>,
    own_bundle_id: Option<&str>,
) -> Vec<AppMenuEntry> {
    let own = own_bundle_id.map(str::trim).filter(|id| !id.is_empty());

    let mut running_by_id: BTreeMap<&str, &str> = BTreeMap::new();
    for app in running_apps {
        let bundle_id = app.bundle_id.trim();
        if bundle_id.is_empty() || own == Some(bundle_id) {
            continue;
        }
        let name = app.name.trim();
        let display_name = if name.is_empty() { bundle_id } else { name };
        running_by_id
            .entry(bundle_id)
            .and_modify(|existing| {
                if *existing == bundle_id && display_name != bundle_id {
                    *existing = display_name;
                }
            })
            .or_insert(display_name);
    }

    let mut running_entries: Vec<AppMenuEntry> = running_by_id
        .iter()
        .map(|(&bundle_id, &title)| AppMenuEntry {
            bundle_id: bundle_id.to_owned(),
            title: title.to_owned(),
            enabled: if enabled_ids.contains(bundle_id) {
                AppEnabled::Enabled
            } else {
                AppEnabled::Disabled
            },
            running: AppRunning::Running,
        })
        .collect();
    running_entries.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.bundle_id.cmp(&b.bundle_id))
    });

    let mut offline_entries: Vec<AppMenuEntry> = enabled_ids
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty() && own != Some(*id) && !running_by_id.contains_key(id))
        .map(|bundle_id| AppMenuEntry {
            bundle_id: bundle_id.to_owned(),
            title: bundle_id.to_owned(),
            enabled: AppEnabled::Enabled,
            running: AppRunning::NotRunning,
        })
        .collect();
    offline_entries.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.bundle_id.cmp(&b.bundle_id))
    });

    running_entries.extend(offline_entries);
    running_entries
}

fn build_snapshot(input: &SnapshotInput<'_>) -> MenuSnapshot {
    let state = effective_state(input.requested_state, input.trust);
    MenuSnapshot {
        state_line: state.label().to_owned(),
        last_failure_line: format_last_failure(input.last_failure),
        frontmost_toggle: build_frontmost_toggle(
            input.frontmost,
            input.enabled_ids,
            input.own_bundle_id,
        ),
        apps: build_app_menu_entries(input.running_apps, input.enabled_ids, input.own_bundle_id),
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
    last_failure: Option<String>,
    prefs: AppPrefs,
    hooks: MenuHooks,
}

impl fmt::Debug for MenuController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuController")
            .field("requested_state", &self.requested_state)
            .field("trust", &self.trust)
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

    fn snapshot(
        &self,
        frontmost: Option<&AppInfo>,
        running: &[AppInfo],
        own: Option<&str>,
    ) -> MenuSnapshot {
        build_snapshot(&SnapshotInput {
            requested_state: self.requested_state,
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
            let own = own_bundle_id();
            let snapshot = ivars.controller.borrow().snapshot(
                frontmost.as_ref(),
                &running,
                own.as_deref(),
            );
            populate_menu(ivars.mtm, menu, self, &snapshot);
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

        #[unsafe(method(quitApp:))]
        fn quit_app(&self, _sender: &NSMenuItem) {
            NSApplication::sharedApplication(self.ivars().mtm).terminate(None);
        }
    }
);

impl MenuDelegate {
    fn new(mtm: MainThreadMarker, controller: Rc<RefCell<MenuController>>) -> Retained<Self> {
        let this = mtm
            .alloc::<Self>()
            .set_ivars(DelegateIvars { controller, mtm });
        // SAFETY: `NSObject::init` is valid to call on a freshly allocated subclass instance.
        unsafe { objc2::msg_send![super(this), init] }
    }
}

/// Owns Slacker's menu bar status item, its `NSMenu`, and its delegate.
pub(crate) struct StatusMenu {
    // Declared before `status_item` so any active flash cancels before removal.
    flash: StatusIconFlash,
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
            last_failure: None,
            prefs,
            hooks,
        }));
        let delegate = MenuDelegate::new(mtm, Rc::clone(&controller));

        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        let delegate_proto: &ProtocolObject<dyn NSMenuDelegate> =
            ProtocolObject::from_ref(&*delegate);
        menu.setDelegate(Some(delegate_proto));

        let status_item =
            NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        configure_status_button(mtm, &status_item);
        status_item.setMenu(Some(&menu));
        let flash = StatusIconFlash::new(mtm, status_item.clone());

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
        self.controller.borrow_mut().requested_state = state;
        self.rebuild_now();
    }

    /// Returns the effective state after accounting for Accessibility trust.
    #[expect(
        dead_code,
        reason = "kept for menu state inspection and future callers"
    )]
    pub(crate) fn state(&self) -> AppState {
        let controller = self.controller.borrow();
        effective_state(controller.requested_state, controller.trust)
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
        let own = own_bundle_id();
        let snapshot =
            self.controller
                .borrow()
                .snapshot(frontmost.as_ref(), &running, own.as_deref());
        populate_menu(self.mtm, &self.menu, &self.delegate, &snapshot);
    }
}

fn configure_status_button(mtm: MainThreadMarker, status_item: &NSStatusItem) {
    let Some(button) = status_item.button(mtm) else {
        return;
    };
    let description = NSString::from_str("Slacker");
    button.setToolTip(Some(&description));

    let symbol_name = NSString::from_str("text.badge.checkmark");
    if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &symbol_name,
        Some(&description),
    ) {
        image.setTemplate(true);
        button.setImage(Some(&image));
    } else {
        button.setTitle(&NSString::from_str("S"));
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

    menu.addItem(&disabled_item(mtm, &snapshot.state_line));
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

fn own_bundle_id() -> Option<String> {
    NSBundle::mainBundle()
        .bundleIdentifier()
        .map(|id| id.to_string())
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
    use std::collections::BTreeSet;

    use super::{
        AppEnabled, AppInfo, AppMenuEntry, AppRunning, AppState, SnapshotInput, TrustStatus,
        build_app_menu_entries, build_frontmost_toggle, build_snapshot, effective_state,
        format_last_failure,
    };

    fn enabled(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    fn app(bundle_id: &str, name: &str) -> AppInfo {
        AppInfo {
            bundle_id: bundle_id.to_owned(),
            name: name.to_owned(),
        }
    }

    #[test]
    fn app_state_labels_match_design() {
        assert_eq!(AppState::Ready.label(), "Ready");
        assert_eq!(
            AppState::AccessibilityNeeded.label(),
            "Accessibility permission needed"
        );
        assert_eq!(
            AppState::ClaudeNotConfigured.label(),
            "Claude not configured"
        );
        assert_eq!(AppState::Preparing.label(), "Preparing");
        assert_eq!(AppState::HotkeyUnavailable.label(), "Hotkey unavailable");
        assert_eq!(AppState::Waiting.label(), "Waiting");
    }

    #[test]
    fn effective_state_tracks_accessibility_trust() {
        assert_eq!(
            effective_state(AppState::Ready, TrustStatus::Trusted),
            AppState::Ready
        );
        assert_eq!(
            effective_state(AppState::Ready, TrustStatus::Untrusted),
            AppState::AccessibilityNeeded
        );
        assert_eq!(
            effective_state(AppState::ClaudeNotConfigured, TrustStatus::Untrusted),
            AppState::AccessibilityNeeded
        );
        assert_eq!(
            effective_state(AppState::AccessibilityNeeded, TrustStatus::Trusted),
            AppState::Ready
        );
        assert_eq!(
            effective_state(AppState::Preparing, TrustStatus::Trusted),
            AppState::Preparing
        );
        assert_eq!(
            effective_state(AppState::HotkeyUnavailable, TrustStatus::Trusted),
            AppState::HotkeyUnavailable
        );
        assert_eq!(
            effective_state(AppState::Waiting, TrustStatus::Trusted),
            AppState::Waiting
        );
    }

    #[test]
    fn format_last_failure_trims_and_ignores_blank() {
        assert_eq!(format_last_failure(None), None);
        assert_eq!(format_last_failure(Some("")), None);
        assert_eq!(format_last_failure(Some("   ")), None);
        assert_eq!(
            format_last_failure(Some(" timed out ")),
            Some(String::from("Last failure: timed out"))
        );
    }

    #[test]
    fn frontmost_toggle_excludes_own_bundle_and_reflects_enabled_state() {
        let slack = app("com.tinyspeck.slackmacgap", "Slack");
        let self_app = app("com.example.slacker", "Slacker");
        let enabled_set = enabled(&["com.tinyspeck.slackmacgap"]);

        let toggle =
            build_frontmost_toggle(Some(&slack), &enabled_set, Some("com.example.slacker"))
                .expect("Slack should produce a frontmost toggle");
        assert_eq!(toggle.title, "Enable for Slack");
        assert_eq!(toggle.bundle_id, "com.tinyspeck.slackmacgap");
        assert_eq!(toggle.enabled, AppEnabled::Enabled);

        assert_eq!(
            build_frontmost_toggle(Some(&self_app), &enabled_set, Some("com.example.slacker")),
            None
        );
        assert_eq!(
            build_frontmost_toggle(None, &enabled_set, Some("com.example.slacker")),
            None
        );
    }

    #[test]
    fn app_menu_entries_combine_running_and_enabled_non_running_apps() {
        let running = vec![
            app("com.tinyspeck.slackmacgap", "Slack"),
            app("com.apple.Notes", "Notes"),
            app("com.example.slacker", "Slacker"),
            app("com.tinyspeck.slackmacgap", ""), // duplicate with empty name
            app("   ", "Blank"),
        ];
        let enabled_set = enabled(&[
            "com.tinyspeck.slackmacgap",
            "com.apple.mail",
            "com.example.slacker",
        ]);

        let entries = build_app_menu_entries(&running, &enabled_set, Some("com.example.slacker"));
        assert_eq!(
            entries,
            vec![
                AppMenuEntry {
                    bundle_id: String::from("com.apple.Notes"),
                    title: String::from("Notes"),
                    enabled: AppEnabled::Disabled,
                    running: AppRunning::Running,
                },
                AppMenuEntry {
                    bundle_id: String::from("com.tinyspeck.slackmacgap"),
                    title: String::from("Slack"),
                    enabled: AppEnabled::Enabled,
                    running: AppRunning::Running,
                },
                AppMenuEntry {
                    bundle_id: String::from("com.apple.mail"),
                    title: String::from("com.apple.mail"),
                    enabled: AppEnabled::Enabled,
                    running: AppRunning::NotRunning,
                },
            ]
        );
    }

    #[test]
    fn snapshot_reflects_untrusted_state_and_failure_label() {
        let running = vec![app("com.apple.TextEdit", "TextEdit")];
        let enabled_set = enabled(&["com.apple.TextEdit"]);
        let snapshot = build_snapshot(&SnapshotInput {
            requested_state: AppState::ClaudeNotConfigured,
            trust: TrustStatus::Untrusted,
            last_failure: Some("helper failed"),
            frontmost: Some(&running[0]),
            running_apps: &running,
            enabled_ids: &enabled_set,
            own_bundle_id: Some("com.example.slacker"),
        });

        assert_eq!(snapshot.state_line, "Accessibility permission needed");
        assert_eq!(
            snapshot.last_failure_line.as_deref(),
            Some("Last failure: helper failed")
        );
        assert!(snapshot.frontmost_toggle.is_some());
        assert_eq!(snapshot.apps.len(), 1);
    }

    #[test]
    fn menu_hooks_debug_tracks_editor_and_settings_callbacks() {
        let empty = super::MenuHooks::default();
        let empty_debug = format!("{empty:?}");
        assert!(
            empty_debug.contains("has_on_open_editor: false")
                && empty_debug.contains("has_on_open_settings: false"),
            "expected default MenuHooks to report no editor/settings callbacks: {empty_debug}"
        );

        let wired = super::MenuHooks {
            on_open_editor: Some(std::rc::Rc::new(|| {})),
            on_open_settings: Some(std::rc::Rc::new(|| {})),
            ..super::MenuHooks::default()
        };
        let wired_debug = format!("{wired:?}");
        assert!(
            wired_debug.contains("has_on_open_editor: true")
                && wired_debug.contains("has_on_open_settings: true"),
            "expected wired MenuHooks to report editor/settings callbacks: {wired_debug}"
        );
    }
}
