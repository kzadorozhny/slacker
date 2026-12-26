//! Single-instance macOS Settings window shell hosting a Rust-only NSH [`AppView`].
//!
//! Decoupled from persistence, Accessibility, and backend modules so feature
//! panes for `General`, `Model / Backend`, and `Apps & Permissions` can plug
//! into [`section_pane`] independently (per ADR 0004).

use std::{
    cell::RefCell,
    collections::HashMap,
    fmt,
    rc::{Rc, Weak},
    sync::atomic::{AtomicU64, Ordering},
};

use dispatch2::DispatchQueue;
use nsh_base::{tab, tabs, theme};
use nsh_core::{
    access::Capabilities,
    element::Signal,
    geometry::Axis,
    prelude::{
        AccessibilityRole, Accessible, ComponentBuilder, FontWeight, IntoElement, Length,
        ParentElement, Styled, component, host_post, on_host_event, px, scroll, signal, text, view,
        when,
    },
};
use nsh_platform_macos::{
    AppOptions, AppView, Root,
    objc2::{MainThreadMarker, MainThreadOnly as _, rc::Retained},
    objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
    },
    objc2_foundation::{NSPoint, NSRect, NSSize, NSString},
};
use serde_json::{Value as JsonValue, json};

/// Initial Settings window width in integer points (shared with [`AppOptions`]).
const WINDOW_WIDTH_PT: i16 = 680;
/// Initial Settings window height in integer points (shared with [`AppOptions`]).
const WINDOW_HEIGHT_PT: i16 = 460;
/// Minimum content width in `AppKit` points.
const MIN_WINDOW_WIDTH: f64 = 560.0;
/// Minimum content height in `AppKit` points.
const MIN_WINDOW_HEIGHT: f64 = 380.0;
/// Fixed navigation sidebar width in points.
const SIDEBAR_WIDTH: f32 = 200.0;
/// Window title shown in the macOS title bar.
const WINDOW_TITLE: &str = "Slacker Settings";
/// `NSWindow` autosave name for persisting window frame across launches.
const FRAME_AUTOSAVE_NAME: &str = "SlackerSettingsWindow";

/// Host-to-NSH event instructing the shell to switch the active section.
const EVENT_SELECT_SECTION: &str = "settings.select_section";
/// NSH-to-host post emitted when the user selects a section in the sidebar.
const POST_SECTION_CHANGED: &str = "settings.section_changed";

static NEXT_WINDOW_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// Main-thread registry mapping window IDs to live Settings states so
    /// `Send + Sync` `HostChannel` handlers hop back to AppKit without `unsafe impl Send`.
    static SETTINGS_REGISTRY: RefCell<HashMap<u64, Weak<SettingsState>>> =
        RefCell::new(HashMap::new());
}

/// Top-level navigation sections in the Settings window shell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) enum SettingsSection {
    /// Shortcut, launch behavior, and general app preferences.
    #[default]
    General,
    /// Active LLM backend selection and provider configuration.
    ModelBackend,
    /// Per-app opt-in list and macOS Accessibility permission status.
    AppsAndPermissions,
}

impl SettingsSection {
    /// All Settings sections in sidebar display order.
    pub(crate) const ALL: [Self; 3] = [Self::General, Self::ModelBackend, Self::AppsAndPermissions];

    /// Stable identifier used in host-channel payloads and automation.
    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::ModelBackend => "model-backend",
            Self::AppsAndPermissions => "apps-permissions",
        }
    }

    /// Human-readable title displayed in the sidebar and section header.
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::ModelBackend => "Model / Backend",
            Self::AppsAndPermissions => "Apps & Permissions",
        }
    }

    /// Concise summary line shown beneath the section heading.
    pub(crate) const fn summary(self) -> &'static str {
        match self {
            Self::General => "Shortcuts, launch behavior, and check preferences.",
            Self::ModelBackend => "Choose the model backend used for grammar and typo checks.",
            Self::AppsAndPermissions => {
                "Manage opted-in applications and macOS Accessibility access."
            }
        }
    }

    /// Placeholder card heading until this section's feature pane is plugged in.
    const fn placeholder_heading(self) -> &'static str {
        match self {
            Self::General => "General preferences plug in here",
            Self::ModelBackend => "Model backend settings plug in here",
            Self::AppsAndPermissions => "Apps and permissions controls plug in here",
        }
    }

    /// Placeholder card description until this section's feature pane is plugged in.
    const fn placeholder_body(self) -> &'static str {
        match self {
            Self::General => {
                "Global hotkey, launch-at-login, and feedback cues stay decoupled from the window shell."
            }
            Self::ModelBackend => {
                "Switch between Claude Code Gateway and Apple Intelligence and review provider readiness."
            }
            Self::AppsAndPermissions => {
                "Review per-app opt-in toggles and macOS Accessibility permission state."
            }
        }
    }

    /// Parses a section from its stable [`Self::id`].
    pub(crate) fn from_id(id: &str) -> Option<Self> {
        match id {
            "general" => Some(Self::General),
            "model-backend" => Some(Self::ModelBackend),
            "apps-permissions" => Some(Self::AppsAndPermissions),
            _ => None,
        }
    }

    /// Encodes the section into a JSON payload for the NSH host channel.
    pub(crate) fn to_json(self) -> JsonValue {
        json!({ "section": self.id() })
    }

    /// Decodes a section from a JSON payload received over the NSH host channel.
    pub(crate) fn from_json(value: &JsonValue) -> Option<Self> {
        value
            .get("section")
            .and_then(JsonValue::as_str)
            .and_then(Self::from_id)
    }
}

/// Builds the NSH [`Root`] for [`SettingsView`] with least-privilege host capabilities.
fn settings_root() -> Root {
    let grants = json!({ "host": [POST_SECTION_CHANGED] });
    let caps = Capabilities::from_json(&grants)
        .expect("static settings host capability grant JSON must be valid");
    Root::of::<SettingsView>().capabilities(caps)
}

/// Rust-only NSH root component for the Settings window shell.
///
/// Renders a vertical sidebar navigation (`Tablist` / `Tab`) paired with a
/// scrollable content pane (`TabPanel`) whose body switches cleanly between
/// [`SettingsSection`] entries.
#[component]
pub(crate) fn SettingsView() -> impl IntoElement {
    let selected = signal(SettingsSection::default());

    on_host_event(EVENT_SELECT_SECTION, move |payload| {
        if let Some(section) = SettingsSection::from_json(payload) {
            selected.set(section);
        }
    });

    let on_select = move |section: SettingsSection| {
        if selected.get_untracked() != section {
            selected.set(section);
            host_post(POST_SECTION_CHANGED, section.to_json());
        }
    };

    view()
        .flex_1()
        .w_full()
        .h_full()
        .flex_row()
        .bg(move || theme().background)
        .overflow_hidden()
        .child(sidebar(selected, on_select))
        .child(content_pane(selected))
}

fn sidebar(
    selected: Signal<SettingsSection>,
    on_select: impl Fn(SettingsSection) + Copy + 'static,
) -> impl IntoElement {
    let mut tab_list = tabs()
        .orientation(Axis::Vertical)
        .accessibility_label("Settings sections")
        .flex_col()
        .gap(px(4.0));
    for section in SettingsSection::ALL {
        tab_list = tab_list.child(sidebar_tab(section, selected, on_select));
    }

    view()
        .w(px(SIDEBAR_WIDTH))
        .flex_shrink_0()
        .h_full()
        .bg(move || theme().sidebar)
        .border_r_1()
        .border_r_color(move || theme().sidebar_border)
        .p(px(12.0))
        .gap(px(16.0))
        .child(
            view()
                .px(px(10.0))
                .pt(px(6.0))
                .gap(px(2.0))
                .child(
                    text("Slacker")
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().sidebar_foreground),
                )
                .child(
                    text("Settings")
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(tab_list)
}

fn sidebar_tab(
    section: SettingsSection,
    selected: Signal<SettingsSection>,
    on_select: impl Fn(SettingsSection) + 'static,
) -> impl IntoElement {
    tab()
        .selected(move || selected.get() == section)
        .accessibility_label(section.title())
        .accessibility_description(section.summary())
        .on_press(move || on_select(section))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(move || Length::from(theme().radius))
        .bg(move || {
            if selected.get() == section {
                theme().sidebar_accent
            } else {
                theme().sidebar
            }
        })
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            view()
                .w(px(3.0))
                .h(px(14.0))
                .rounded(px(2.0))
                .bg(move || theme().sidebar_primary)
                .opacity(move || {
                    if selected.get() == section {
                        1.0_f32
                    } else {
                        0.0_f32
                    }
                }),
        )
        .child(
            text(section.title())
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if selected.get() == section {
                        theme().sidebar_accent_foreground
                    } else {
                        theme().sidebar_foreground
                    }
                }),
        )
}

fn content_pane(selected: Signal<SettingsSection>) -> impl IntoElement {
    view()
        .role(AccessibilityRole::TabPanel)
        .label(move || selected.get().title())
        .flex_1()
        .h_full()
        .bg(move || theme().background)
        .overflow_hidden()
        .child(
            scroll()
                .flex_1()
                .p(px(24.0))
                .child(when(
                    move || selected.get() == SettingsSection::General,
                    || section_pane(SettingsSection::General),
                ))
                .child(when(
                    move || selected.get() == SettingsSection::ModelBackend,
                    || section_pane(SettingsSection::ModelBackend),
                ))
                .child(when(
                    move || selected.get() == SettingsSection::AppsAndPermissions,
                    || section_pane(SettingsSection::AppsAndPermissions),
                )),
        )
}

/// Renders the active section header and plug-in pane body.
///
/// Future feature beads replace the placeholder card body per section without
/// modifying window management or sidebar navigation.
fn section_pane(section: SettingsSection) -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(20.0))
        .child(
            view()
                .gap(px(4.0))
                .pb(px(12.0))
                .border_b_1()
                .border_b_color(move || theme().border)
                .child(
                    text(section.title())
                        .text_size(px(20.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(section.summary())
                        .text_size(px(13.0))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(section_placeholder_card(section))
}

fn section_placeholder_card(section: SettingsSection) -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(6.0))
        .p(px(16.0))
        .rounded(px(10.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .child(
            text(section.placeholder_heading())
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().card_foreground),
        )
        .child(
            text(section.placeholder_body())
                .text_size(px(12.0))
                .text_color(move || theme().muted_foreground),
        )
}

/// Callback invoked on the main thread when the user selects a section in the UI.
type SectionChangeCallback = Rc<dyn Fn(SettingsSection)>;

struct LiveWindow {
    window: Retained<NSWindow>,
    app_view: Rc<AppView>,
}

struct SettingsState {
    id: u64,
    mtm: MainThreadMarker,
    live: RefCell<Option<LiveWindow>>,
    selected_section: RefCell<SettingsSection>,
    on_section_change: RefCell<Option<SectionChangeCallback>>,
}

impl SettingsState {
    fn ensure_window(&self) {
        if self.live.borrow().is_some() {
            return;
        }
        let window = create_settings_window(self.mtm);
        let app_view = AppView::new(
            self.mtm,
            AppOptions {
                title: String::from(WINDOW_TITLE),
                size: (i32::from(WINDOW_WIDTH_PT), i32::from(WINDOW_HEIGHT_PT)),
                ..AppOptions::default()
            },
        );
        let id = self.id;
        app_view.host().handle(POST_SECTION_CHANGED, move |call| {
            if let Some(section) = SettingsSection::from_json(call.data()) {
                DispatchQueue::main().exec_async(move || {
                    with_settings_state(id, |state| state.handle_section_change(section));
                });
            }
        });
        let initial_section = *self.selected_section.borrow();
        if initial_section != SettingsSection::default() {
            // Best effort: the engine channel only rejects after shutdown or a full queue.
            let _ = app_view
                .host()
                .send(EVENT_SELECT_SECTION, initial_section.to_json());
        }
        app_view.load(settings_root().into());
        window.setContentView(Some(&app_view.view()));

        *self.live.borrow_mut() = Some(LiveWindow { window, app_view });
    }

    fn focus_window(&self) {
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
    }

    fn handle_section_change(&self, section: SettingsSection) {
        *self.selected_section.borrow_mut() = section;
        let callback = self.on_section_change.borrow().as_ref().map(Rc::clone);
        if let Some(callback) = callback {
            callback(section);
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
            .finish()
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
            on_section_change: RefCell::new(None),
        });
        SETTINGS_REGISTRY.with_borrow_mut(|registry| {
            registry.insert(id, Rc::downgrade(&state));
        });
        Self { state }
    }

    /// Opens the Settings window (creating it on first call), activates Slacker,
    /// and brings the window to front with key focus.
    pub(crate) fn open(&self) {
        self.state.ensure_window();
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
                .send(EVENT_SELECT_SECTION, section.to_json());
        }
        self.state.focus_window();
    }

    /// Hides the Settings window without destroying the single-instance engine.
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
    pub(crate) fn current_section(&self) -> SettingsSection {
        *self.state.selected_section.borrow()
    }

    /// Registers a callback fired on the main thread when the user changes sections.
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
            live.window.orderOut(None);
            live.app_view.stop();
        }
    }
}

fn create_settings_window(mtm: MainThreadMarker) -> Retained<NSWindow> {
    let rect = NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(f64::from(WINDOW_WIDTH_PT), f64::from(WINDOW_HEIGHT_PT)),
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
    window.setContentMinSize(NSSize::new(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT));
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

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    use nsh_core::{
        geometry::{Points, Size},
        platform::Os,
    };
    use nsh_engine::{EngineConfig, HostChannel};
    use nsh_testing::Headless;

    use super::{
        EVENT_SELECT_SECTION, POST_SECTION_CHANGED, SettingsSection, SettingsView,
        WINDOW_HEIGHT_PT, WINDOW_WIDTH_PT, settings_root,
    };

    fn start_headless_settings(channel: HostChannel) -> Headless {
        let mut config = EngineConfig::new(settings_root());
        config.host = channel;
        config.ui_sets = vec![nsh_base::registry()];
        let mut app = Headless::start(config).expect("headless NSH engine should start");
        let viewport = Size::new(
            Points(f32::from(WINDOW_WIDTH_PT)),
            Points(f32::from(WINDOW_HEIGHT_PT)),
        );
        app.set_viewport(viewport)
            .expect("viewport should update to Settings window size");
        app.first_render().expect("initial render should complete");
        app
    }

    #[test]
    fn section_ids_and_json_round_trip() {
        for section in SettingsSection::ALL {
            let id = section.id();
            assert_eq!(
                SettingsSection::from_id(id),
                Some(section),
                "expected id {id:?} to round-trip to {section:?}"
            );
            let encoded = section.to_json();
            assert_eq!(
                SettingsSection::from_json(&encoded),
                Some(section),
                "expected JSON payload {encoded:?} to round-trip to {section:?}"
            );
        }
        assert_eq!(
            SettingsSection::from_id("unknown"),
            None,
            "expected unknown section id to be rejected"
        );
        assert_eq!(
            SettingsSection::from_json(&serde_json::json!({ "section": "missing" })),
            None,
            "expected unknown JSON section payload to be rejected"
        );
    }

    #[test]
    fn headless_renders_shell_with_all_sections_and_default_general_pane() {
        let channel = HostChannel::new();
        let app = start_headless_settings(channel);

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
            !app.shows(SettingsSection::ModelBackend.placeholder_heading()),
            "expected Model / Backend placeholder hidden initially"
        );
        assert!(
            !app.shows(SettingsSection::AppsAndPermissions.placeholder_heading()),
            "expected Apps & Permissions placeholder hidden initially"
        );
    }

    #[test]
    fn headless_switches_sections_on_tab_press_and_posts_to_host() {
        let channel = HostChannel::new();
        let posted = Arc::new(Mutex::new(Vec::<SettingsSection>::new()));
        let posted_slot = Arc::clone(&posted);
        channel.handle(POST_SECTION_CHANGED, move |call| {
            if let Some(section) = SettingsSection::from_json(call.data()) {
                posted_slot
                    .lock()
                    .expect("posted sections lock")
                    .push(section);
            }
        });

        let mut app = start_headless_settings(channel);

        app.press("role:tab[Model / Backend]")
            .expect("Model / Backend tab should be pressable");
        app.wait_for(SettingsSection::ModelBackend.placeholder_heading())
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

    #[test]
    fn headless_switches_sections_on_host_event() {
        let channel = HostChannel::new();
        let mut app = start_headless_settings(channel);

        app.send_host_event(
            EVENT_SELECT_SECTION,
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

    #[test]
    fn headless_supports_keyboard_arrow_navigation_on_macos() {
        let mut config = EngineConfig::new(nsh_testing::windowed_root::<SettingsView>());
        config.ui_sets = vec![nsh_base::registry()];
        config.environment.os = Os::MacOs;
        config.viewport = Size::new(
            Points(f32::from(WINDOW_WIDTH_PT)),
            Points(f32::from(WINDOW_HEIGHT_PT)),
        );
        let mut app = Headless::start(config).expect("headless NSH engine should start");
        app.first_render().expect("initial render should complete");

        app.press_key("tab")
            .expect("Tab should enter the sidebar tablist");
        app.press_key("down")
            .expect("Down arrow should select Model / Backend");
        app.wait_for(SettingsSection::ModelBackend.placeholder_heading())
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
}
