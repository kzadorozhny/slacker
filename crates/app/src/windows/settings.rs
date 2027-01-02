//! Single-instance macOS Settings window shell hosting a Rust-only NSH [`AppView`].
//!
//! Decoupled from persistence, Accessibility, and backend modules so feature
//! panes for `General`, `Model / Backend`, and `Apps & Permissions` remain pure
//! views in `slacker_ui` (per ADR 0004).

use std::{
    cell::RefCell,
    collections::HashMap,
    fmt,
    rc::{Rc, Weak},
    sync::atomic::{AtomicU64, Ordering},
};

use dispatch2::DispatchQueue;
use nsh_platform_macos::{
    AppOptions, AppView, Root,
    objc2::{
        DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
        runtime::ProtocolObject,
    },
    objc2_app_kit::{
        NSBackingStoreType, NSWindow, NSWindowCollectionBehavior, NSWindowDelegate,
        NSWindowStyleMask,
    },
    objc2_foundation::{
        NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
    },
};
use slacker_ui::{
    AiBackendChoice, SETTINGS_DEFAULT_HEIGHT, SETTINGS_DEFAULT_WIDTH,
    SETTINGS_EVENT_SELECT_SECTION, SETTINGS_EVENT_SYNC_STATE, SETTINGS_MIN_HEIGHT,
    SETTINGS_MIN_WIDTH, SETTINGS_POST_ADD_EXCLUDED_HOST, SETTINGS_POST_CHECK_UPDATES,
    SETTINGS_POST_OPEN_ACCESSIBILITY_SETTINGS, SETTINGS_POST_OPEN_APPLE_INTELLIGENCE_SETTINGS,
    SETTINGS_POST_OPEN_LOGIN_ITEMS, SETTINGS_POST_RECHECK_CLAUDE,
    SETTINGS_POST_REMOVE_EXCLUDED_HOST, SETTINGS_POST_RESET_ACCESSIBILITY,
    SETTINGS_POST_SECTION_CHANGED, SETTINGS_POST_SET_AI_BACKEND, SETTINGS_POST_SET_APP_ENABLED,
    SETTINGS_POST_SET_AUTO_UPDATES, SETTINGS_POST_SET_LAUNCH_AT_LOGIN,
    SETTINGS_POST_SET_TRIGGER_MODE, SettingsSection, SettingsSyncState, SettingsView,
    TriggerModeChoice, settings_capabilities,
};

/// Window title shown in the macOS title bar.
const WINDOW_TITLE: &str = "Slacker Settings";
/// `NSWindow` autosave name for persisting window frame across launches.
const FRAME_AUTOSAVE_NAME: &str = "SlackerSettingsWindow";

static NEXT_WINDOW_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// Main-thread registry mapping window IDs to live Settings states so
    /// `Send + Sync` `HostChannel` handlers hop back to AppKit without `unsafe impl Send`.
    static SETTINGS_REGISTRY: RefCell<HashMap<u64, Weak<SettingsState>>> =
        RefCell::new(HashMap::new());
}

/// Builds the NSH [`Root`] for [`SettingsView`] with least-privilege host capabilities.
fn settings_root() -> Root {
    Root::of::<SettingsView>().capabilities(settings_capabilities())
}

/// Callback invoked on the main thread when the user selects a section in the UI.
type SectionChangeCallback = Rc<dyn Fn(SettingsSection)>;

/// Callback fired when the user toggles or removes an app opt-in entry.
type AppToggleCallback = Rc<dyn Fn(String, bool)>;
/// Callback fired when the user adds or removes an excluded website hostname.
type HostCallback = Rc<dyn Fn(String)>;

/// Host callbacks invoked on the main thread for Settings pane actions and refreshes.
#[derive(Default)]
#[expect(
    clippy::struct_field_names,
    reason = "callback hook fields intentionally use the on_* naming convention"
)]
pub(crate) struct SettingsHooks {
    pub(crate) on_refresh: Option<Rc<dyn Fn()>>,
    pub(crate) on_set_launch_at_login: Option<Rc<dyn Fn(bool)>>,
    pub(crate) on_open_login_items: Option<Rc<dyn Fn()>>,
    pub(crate) on_set_trigger_mode: Option<Rc<dyn Fn(TriggerModeChoice)>>,
    pub(crate) on_set_auto_updates: Option<Rc<dyn Fn(bool)>>,
    pub(crate) on_check_updates: Option<Rc<dyn Fn()>>,
    pub(crate) on_set_ai_backend: Option<Rc<dyn Fn(AiBackendChoice)>>,
    pub(crate) on_open_apple_intelligence_settings: Option<Rc<dyn Fn()>>,
    pub(crate) on_recheck_claude: Option<Rc<dyn Fn()>>,
    pub(crate) on_set_app_enabled: Option<AppToggleCallback>,
    pub(crate) on_add_excluded_host: Option<HostCallback>,
    pub(crate) on_remove_excluded_host: Option<HostCallback>,
    pub(crate) on_open_accessibility_settings: Option<Rc<dyn Fn()>>,
    pub(crate) on_reset_accessibility: Option<Rc<dyn Fn()>>,
}

impl fmt::Debug for SettingsHooks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SettingsHooks")
            .field("has_on_refresh", &self.on_refresh.is_some())
            .field(
                "has_on_set_launch_at_login",
                &self.on_set_launch_at_login.is_some(),
            )
            .field(
                "has_on_open_login_items",
                &self.on_open_login_items.is_some(),
            )
            .field(
                "has_on_set_trigger_mode",
                &self.on_set_trigger_mode.is_some(),
            )
            .field(
                "has_on_set_auto_updates",
                &self.on_set_auto_updates.is_some(),
            )
            .field("has_on_check_updates", &self.on_check_updates.is_some())
            .field("has_on_set_ai_backend", &self.on_set_ai_backend.is_some())
            .field(
                "has_on_open_apple_intelligence_settings",
                &self.on_open_apple_intelligence_settings.is_some(),
            )
            .field("has_on_recheck_claude", &self.on_recheck_claude.is_some())
            .field("has_on_set_app_enabled", &self.on_set_app_enabled.is_some())
            .field(
                "has_on_add_excluded_host",
                &self.on_add_excluded_host.is_some(),
            )
            .field(
                "has_on_remove_excluded_host",
                &self.on_remove_excluded_host.is_some(),
            )
            .field(
                "has_on_open_accessibility_settings",
                &self.on_open_accessibility_settings.is_some(),
            )
            .field(
                "has_on_reset_accessibility",
                &self.on_reset_accessibility.is_some(),
            )
            .finish()
    }
}

struct DelegateIvars {
    window_id: u64,
}

define_class!(
    // SAFETY:
    // - `NSObject` has no subclassing requirements.
    // - `SettingsWindowDelegate` does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateIvars]
    #[name = "SlackerSettingsWindowDelegate"]
    struct SettingsWindowDelegate;

    unsafe impl NSObjectProtocol for SettingsWindowDelegate {}

    unsafe impl NSWindowDelegate for SettingsWindowDelegate {
        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, _notification: &NSNotification) {
            let id = self.ivars().window_id;
            with_settings_state(id, SettingsState::trigger_refresh);
        }
    }
);

impl SettingsWindowDelegate {
    fn new(mtm: MainThreadMarker, window_id: u64) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(DelegateIvars { window_id });
        // SAFETY: `NSObject::init` is valid to call on a freshly allocated subclass instance.
        unsafe { msg_send![super(this), init] }
    }
}

struct LiveWindow {
    window: Retained<NSWindow>,
    // Retained alongside `window` because `NSWindow.delegate` is weak/assign.
    _delegate: Retained<SettingsWindowDelegate>,
    app_view: Rc<AppView>,
}

struct SettingsState {
    id: u64,
    mtm: MainThreadMarker,
    live: RefCell<Option<LiveWindow>>,
    selected_section: RefCell<SettingsSection>,
    latest_state: RefCell<Option<SettingsSyncState>>,
    on_section_change: RefCell<Option<SectionChangeCallback>>,
    hooks: RefCell<SettingsHooks>,
}

impl SettingsState {
    fn ensure_window(&self) {
        if self.live.borrow().is_some() {
            return;
        }
        let window = create_settings_window(self.mtm);
        let delegate = SettingsWindowDelegate::new(self.mtm, self.id);
        let proto: &ProtocolObject<dyn NSWindowDelegate> = ProtocolObject::from_ref(&*delegate);
        window.setDelegate(Some(proto));

        let app_view = AppView::new(
            self.mtm,
            AppOptions {
                title: String::from(WINDOW_TITLE),
                size: (
                    i32::from(SETTINGS_DEFAULT_WIDTH),
                    i32::from(SETTINGS_DEFAULT_HEIGHT),
                ),
                ..AppOptions::default()
            },
        );
        self.register_handlers(&app_view);

        let initial_section = *self.selected_section.borrow();
        if initial_section != SettingsSection::default() {
            // Best effort: the engine channel only rejects after shutdown or a full queue.
            let _ = app_view
                .host()
                .send(SETTINGS_EVENT_SELECT_SECTION, initial_section.to_json());
        }
        if let Some(snapshot) = self.latest_state.borrow().as_ref() {
            let _ = app_view
                .host()
                .send(SETTINGS_EVENT_SYNC_STATE, snapshot.to_json());
        }
        app_view.load(settings_root().into());
        window.setContentView(Some(&app_view.view()));

        *self.live.borrow_mut() = Some(LiveWindow {
            window,
            _delegate: delegate,
            app_view,
        });
    }

    fn register_handlers(&self, app_view: &AppView) {
        self.register_general_handlers(app_view);
        self.register_model_backend_handlers(app_view);
        self.register_apps_permissions_handlers(app_view);
    }

    fn register_apps_permissions_handlers(&self, app_view: &AppView) {
        self.on_post(app_view, SETTINGS_POST_SET_APP_ENABLED, |state, data| {
            if let (Some(bundle_id), Some(enabled)) = (
                data.get("bundleId").and_then(serde_json::Value::as_str),
                data.get("enabled").and_then(serde_json::Value::as_bool),
            ) && let Some(cb) = state
                .hooks
                .borrow()
                .on_set_app_enabled
                .as_ref()
                .map(Rc::clone)
            {
                cb(bundle_id.to_owned(), enabled);
            }
        });
        self.on_post(app_view, SETTINGS_POST_ADD_EXCLUDED_HOST, |state, data| {
            if let Some(host) = data.get("host").and_then(serde_json::Value::as_str)
                && let Some(cb) = state
                    .hooks
                    .borrow()
                    .on_add_excluded_host
                    .as_ref()
                    .map(Rc::clone)
            {
                cb(host.to_owned());
            }
        });
        self.on_post(
            app_view,
            SETTINGS_POST_REMOVE_EXCLUDED_HOST,
            |state, data| {
                if let Some(host) = data.get("host").and_then(serde_json::Value::as_str)
                    && let Some(cb) = state
                        .hooks
                        .borrow()
                        .on_remove_excluded_host
                        .as_ref()
                        .map(Rc::clone)
                {
                    cb(host.to_owned());
                }
            },
        );
        self.on_post(
            app_view,
            SETTINGS_POST_OPEN_ACCESSIBILITY_SETTINGS,
            |state, _| {
                if let Some(cb) = state
                    .hooks
                    .borrow()
                    .on_open_accessibility_settings
                    .as_ref()
                    .map(Rc::clone)
                {
                    cb();
                }
            },
        );
        self.on_post(app_view, SETTINGS_POST_RESET_ACCESSIBILITY, |state, _| {
            if let Some(cb) = state
                .hooks
                .borrow()
                .on_reset_accessibility
                .as_ref()
                .map(Rc::clone)
            {
                cb();
            }
        });
    }

    fn register_general_handlers(&self, app_view: &AppView) {
        self.on_post(app_view, SETTINGS_POST_SECTION_CHANGED, |state, data| {
            if let Some(section) = SettingsSection::from_json(data) {
                state.handle_section_change(section);
            }
        });
        self.on_post(
            app_view,
            SETTINGS_POST_SET_LAUNCH_AT_LOGIN,
            |state, data| {
                if let Some(enabled) = data.get("enabled").and_then(serde_json::Value::as_bool)
                    && let Some(cb) = state
                        .hooks
                        .borrow()
                        .on_set_launch_at_login
                        .as_ref()
                        .map(Rc::clone)
                {
                    cb(enabled);
                }
            },
        );
        self.on_post(app_view, SETTINGS_POST_OPEN_LOGIN_ITEMS, |state, _| {
            if let Some(cb) = state
                .hooks
                .borrow()
                .on_open_login_items
                .as_ref()
                .map(Rc::clone)
            {
                cb();
            }
        });
        self.on_post(app_view, SETTINGS_POST_SET_TRIGGER_MODE, |state, data| {
            if let Some(mode) = data
                .get("mode")
                .and_then(serde_json::Value::as_str)
                .and_then(TriggerModeChoice::from_id)
                && let Some(cb) = state
                    .hooks
                    .borrow()
                    .on_set_trigger_mode
                    .as_ref()
                    .map(Rc::clone)
            {
                cb(mode);
            }
        });
        self.on_post(app_view, SETTINGS_POST_SET_AUTO_UPDATES, |state, data| {
            if let Some(enabled) = data.get("enabled").and_then(serde_json::Value::as_bool)
                && let Some(cb) = state
                    .hooks
                    .borrow()
                    .on_set_auto_updates
                    .as_ref()
                    .map(Rc::clone)
            {
                cb(enabled);
            }
        });
        self.on_post(app_view, SETTINGS_POST_CHECK_UPDATES, |state, _| {
            if let Some(cb) = state
                .hooks
                .borrow()
                .on_check_updates
                .as_ref()
                .map(Rc::clone)
            {
                cb();
            }
        });
    }

    fn on_post(
        &self,
        app_view: &AppView,
        event: &'static str,
        handler: fn(&SettingsState, &serde_json::Value),
    ) {
        let id = self.id;
        app_view.host().handle(event, move |call| {
            let data = call.data().clone();
            DispatchQueue::main().exec_async(move || {
                with_settings_state(id, |state| handler(state, &data));
            });
        });
    }

    fn register_model_backend_handlers(&self, app_view: &AppView) {
        let id = self.id;
        app_view
            .host()
            .handle(SETTINGS_POST_SET_AI_BACKEND, move |call| {
                if let Some(choice) = AiBackendChoice::from_json(call.data()) {
                    DispatchQueue::main().exec_async(move || {
                        with_settings_state(id, |state| state.handle_set_ai_backend(choice));
                    });
                }
            });

        let id = self.id;
        app_view
            .host()
            .handle(SETTINGS_POST_OPEN_APPLE_INTELLIGENCE_SETTINGS, move |_| {
                DispatchQueue::main().exec_async(move || {
                    with_settings_state(id, SettingsState::handle_open_apple_intelligence_settings);
                });
            });

        let id = self.id;
        app_view
            .host()
            .handle(SETTINGS_POST_RECHECK_CLAUDE, move |_| {
                DispatchQueue::main().exec_async(move || {
                    with_settings_state(id, SettingsState::handle_recheck_claude);
                });
            });
    }

    fn focus_window(&self) {
        let borrow = self.live.borrow();
        let Some(live) = borrow.as_ref() else {
            return;
        };
        if live.window.isMiniaturized() {
            live.window.deminiaturize(None);
        }
        super::activate_app_for_window(self.mtm, &live.window);
        // Re-assert activation after `NSMenu` tracking teardown finishes on the
        // current run-loop turn if synchronous activation was ignored.
        let id = self.id;
        DispatchQueue::main().exec_async(move || {
            with_settings_state(id, SettingsState::refocus_if_not_key);
        });
    }

    fn refocus_if_not_key(&self) {
        let borrow = self.live.borrow();
        let Some(live) = borrow.as_ref() else {
            return;
        };
        if live.window.isVisible() && !live.window.isKeyWindow() {
            super::activate_app_for_window(self.mtm, &live.window);
        }
    }

    fn trigger_refresh(&self) {
        let cb = self.hooks.borrow().on_refresh.as_ref().map(Rc::clone);
        if let Some(cb) = cb {
            cb();
        }
    }

    fn handle_section_change(&self, section: SettingsSection) {
        *self.selected_section.borrow_mut() = section;
        let callback = self.on_section_change.borrow().as_ref().map(Rc::clone);
        if let Some(callback) = callback {
            callback(section);
        }
    }

    fn handle_set_ai_backend(&self, choice: AiBackendChoice) {
        let cb = self
            .hooks
            .borrow()
            .on_set_ai_backend
            .as_ref()
            .map(Rc::clone);
        if let Some(cb) = cb {
            cb(choice);
        }
    }

    fn handle_open_apple_intelligence_settings(&self) {
        let cb = self
            .hooks
            .borrow()
            .on_open_apple_intelligence_settings
            .as_ref()
            .map(Rc::clone);
        if let Some(cb) = cb {
            cb();
        }
    }

    fn handle_recheck_claude(&self) {
        let cb = self
            .hooks
            .borrow()
            .on_recheck_claude
            .as_ref()
            .map(Rc::clone);
        if let Some(cb) = cb {
            cb();
        }
    }
}

/// Single-instance macOS Settings window controller hosting [`SettingsView`].
///
/// Lazily constructs its `NSWindow` and NSH [`AppView`] on first open and
/// reuses that instance across close/reopen cycles.
pub(crate) struct SettingsWindow {
    state: Rc<SettingsState>,
}

impl fmt::Debug for SettingsWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SettingsWindow")
            .field("id", &self.state.id)
            .field("initialized", &self.state.live.borrow().is_some())
            .field("selected_section", &*self.state.selected_section.borrow())
            .field("hooks", &*self.state.hooks.borrow())
            .finish_non_exhaustive()
    }
}

impl SettingsWindow {
    /// Creates a lazy single-instance Settings window controller on the main thread.
    pub(crate) fn new(mtm: MainThreadMarker) -> Self {
        let id = NEXT_WINDOW_ID.fetch_add(1, Ordering::Relaxed);
        let state = Rc::new(SettingsState {
            id,
            mtm,
            live: RefCell::new(None),
            selected_section: RefCell::new(SettingsSection::default()),
            latest_state: RefCell::new(None),
            on_section_change: RefCell::new(None),
            hooks: RefCell::new(SettingsHooks::default()),
        });
        SETTINGS_REGISTRY.with_borrow_mut(|registry| {
            registry.insert(id, Rc::downgrade(&state));
        });
        Self { state }
    }

    /// Registers host action callbacks for Settings panes and live refreshes.
    pub(crate) fn set_hooks(&self, hooks: SettingsHooks) {
        *self.state.hooks.borrow_mut() = hooks;
    }

    /// Pushes the latest [`SettingsSyncState`] snapshot to the NSH view (and caches
    /// it for lazy window creation).
    pub(crate) fn sync_state(&self, snapshot: &SettingsSyncState) {
        *self.state.latest_state.borrow_mut() = Some(snapshot.clone());
        if let Some(live) = self.state.live.borrow().as_ref() {
            // Best effort: the engine channel only rejects after shutdown or a full queue.
            let _ = live
                .app_view
                .host()
                .send(SETTINGS_EVENT_SYNC_STATE, snapshot.to_json());
        }
    }

    /// Opens the Settings window (creating it on first call), triggers a live refresh,
    /// activates Slacker, and brings the window to front with key focus.
    pub(crate) fn open(&self) {
        self.state.ensure_window();
        self.state.trigger_refresh();
        self.state.focus_window();
    }

    /// Opens and focuses the Settings window with `section` selected.
    pub(crate) fn show_section(&self, section: SettingsSection) {
        *self.state.selected_section.borrow_mut() = section;
        let was_initialized = self.state.live.borrow().is_some();
        self.state.ensure_window();
        if was_initialized && let Some(live) = self.state.live.borrow().as_ref() {
            // Best effort: the engine channel only rejects after shutdown or a full queue.
            let _ = live
                .app_view
                .host()
                .send(SETTINGS_EVENT_SELECT_SECTION, section.to_json());
        }
        self.state.trigger_refresh();
        self.state.focus_window();
    }

    /// Hides the Settings window without destroying the single-instance engine.
    #[expect(dead_code, reason = "kept for Settings window lifecycle callers")]
    pub(crate) fn close(&self) {
        if let Some(live) = self.state.live.borrow().as_ref() {
            live.window.orderOut(None);
        }
    }

    /// Returns whether the Settings window has been created and is currently visible.
    pub(crate) fn is_open(&self) -> bool {
        self.state
            .live
            .borrow()
            .as_ref()
            .is_some_and(|live| live.window.isVisible())
    }

    /// Returns the currently selected Settings section.
    #[expect(dead_code, reason = "kept for Settings window lifecycle callers")]
    pub(crate) fn current_section(&self) -> SettingsSection {
        *self.state.selected_section.borrow()
    }

    /// Registers a callback fired on the main thread when the user changes sections.
    #[expect(dead_code, reason = "kept for Settings window lifecycle callers")]
    pub(crate) fn on_section_change(&self, callback: impl Fn(SettingsSection) + 'static) {
        *self.state.on_section_change.borrow_mut() = Some(Rc::new(callback));
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        SETTINGS_REGISTRY.with_borrow_mut(|registry| {
            registry.remove(&self.state.id);
        });
        if let Some(live) = self.state.live.borrow_mut().take() {
            live.window.setDelegate(None);
            live.window.orderOut(None);
            live.app_view.stop();
        }
    }
}

fn create_settings_window(mtm: MainThreadMarker) -> Retained<NSWindow> {
    let rect = NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(
            f64::from(SETTINGS_DEFAULT_WIDTH),
            f64::from(SETTINGS_DEFAULT_HEIGHT),
        ),
    );
    let style =
        NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable;
    // SAFETY: `mtm` proves execution on the AppKit main thread, the style mask
    // and backing store are valid constants, and `defer: false` initializes the
    // window immediately for the lifetime of `LiveWindow`.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect,
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: `SettingsWindow` retains `window` for its entire lifetime and reuses it
    // across close/reopen cycles rather than allowing AppKit to release it on close.
    unsafe {
        window.setReleasedWhenClosed(false);
    }
    window.setTitle(&NSString::from_str(WINDOW_TITLE));
    window.setContentMinSize(NSSize::new(
        f64::from(SETTINGS_MIN_WIDTH),
        f64::from(SETTINGS_MIN_HEIGHT),
    ));
    window.setCollectionBehavior(NSWindowCollectionBehavior::MoveToActiveSpace);

    let autosave_name = NSString::from_str(FRAME_AUTOSAVE_NAME);
    if !window.setFrameUsingName(&autosave_name) {
        window.center();
    }
    let _registered = window.setFrameAutosaveName(&autosave_name);
    window
}

fn with_settings_state(id: u64, f: impl FnOnce(&SettingsState)) {
    let weak = SETTINGS_REGISTRY.with_borrow(|registry| registry.get(&id).cloned());
    if let Some(state) = weak.and_then(|w| w.upgrade()) {
        f(&state);
    }
}
