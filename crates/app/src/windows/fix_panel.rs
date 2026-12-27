//! Non-activating floating fix panel piloting NSH [`AppView`] inside an `NSPanel`.
//!
//! Used for all fallback and review cases per ADR 0004 and ADR 0006:
//! - rich-draft edits blocked by mention, `U+FFFC`, or structural guards
//! - rich-draft AX text-marker or focus failures
//! - `large_rewrite` (>30% word-level edit distance)
//! - stale text that changed while the check was in flight
//!
//! The panel never becomes key or main, floats above full-screen spaces on all
//! displays, copies only when the user clicks Copy, and closes on outside click
//! or Escape without stealing focus or selection from the target app.

use std::{
    cell::RefCell,
    collections::HashMap,
    ptr::NonNull,
    rc::{Rc, Weak},
    sync::atomic::{AtomicU64, Ordering},
};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use nsh_platform_macos::{
    AppOptions, AppView, Root,
    objc2::{
        MainThreadMarker, MainThreadOnly, define_class, msg_send,
        rc::Retained,
        runtime::{AnyObject, NSObjectProtocol},
    },
    objc2_app_kit::{
        NSBackingStoreType, NSColor, NSEvent, NSEventMask, NSEventType, NSPanel,
        NSPopUpMenuWindowLevel, NSResponder, NSScreen, NSWindow, NSWindowCollectionBehavior,
        NSWindowStyleMask,
    },
    objc2_foundation::{NSObject, NSPoint, NSRect, NSSize},
};
use serde_json::Value as JsonValue;
use slacker_ui::{
    FIX_PANEL_EVENT_SHOW, FIX_PANEL_POST_APPLY, FIX_PANEL_POST_COPY, FIX_PANEL_POST_DISMISS,
    FixPanelContent, FixPanelPayload, FixPanelView, MIN_PANEL_HEIGHT, PANEL_WIDTH,
    SuggestionContent, estimate_payload_height, fix_panel_capabilities,
};

/// Initial panel width in integer points (shared with [`AppOptions`]).
const PANEL_WIDTH_PT: i32 = 420;
/// Minimum panel height in integer points (shared with [`AppOptions`]).
const MIN_PANEL_HEIGHT_PT: i32 = 188;
/// Gap between the anchored text field frame and the panel.
pub(crate) const ANCHOR_GAP: f64 = 8.0;
/// Minimum inset from screen visible frame edges.
pub(crate) const SCREEN_MARGIN: f64 = 8.0;
/// macOS virtual key code for Escape (`kVK_Escape`).
const ESCAPE_KEY_CODE: u16 = 53;

static NEXT_PANEL_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// Main-thread registry mapping panel IDs to live panels so `Send + Sync`
    /// `HostChannel` handlers can hop back to AppKit without `unsafe impl Send`.
    static PANEL_REGISTRY: RefCell<HashMap<u64, Weak<PanelState>>> = RefCell::new(HashMap::new());
}

/// Screen-space rectangle in `AppKit` coordinates (origin bottom-left, `y` up).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rect {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

impl Rect {
    pub(crate) const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub(crate) const fn right(self) -> f64 {
        self.x + self.width
    }

    pub(crate) const fn top(self) -> f64 {
        self.y + self.height
    }

    pub(crate) const fn center(self) -> (f64, f64) {
        (self.x + self.width * 0.5, self.y + self.height * 0.5)
    }

    pub(crate) const fn contains(self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.right() && y >= self.y && y <= self.top()
    }

    pub(crate) fn intersection_area(self, other: Self) -> f64 {
        let left = self.x.max(other.x);
        let right = self.right().min(other.right());
        let bottom = self.y.max(other.y);
        let top = self.top().min(other.top());
        let width = (right - left).max(0.0);
        let height = (top - bottom).max(0.0);
        width * height
    }

    const fn from_ns_rect(rect: NSRect) -> Self {
        Self {
            x: rect.origin.x,
            y: rect.origin.y,
            width: rect.size.width,
            height: rect.size.height,
        }
    }

    const fn to_ns_rect(self) -> NSRect {
        NSRect::new(
            NSPoint::new(self.x, self.y),
            NSSize::new(self.width, self.height),
        )
    }
}

/// Vertical placement chosen relative to the anchored field frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placement {
    Below,
    Above,
}

/// Picks the target screen visible frame for `anchor` across all connected displays.
pub(crate) fn select_screen_frame(anchor: Rect, screens: &[Rect]) -> Option<Rect> {
    let (cx, cy) = anchor.center();
    if let Some(containing) = screens
        .iter()
        .copied()
        .find(|screen| screen.contains(cx, cy))
    {
        return Some(containing);
    }
    screens
        .iter()
        .copied()
        .map(|screen| (screen, anchor.intersection_area(screen)))
        .filter(|(_, area)| *area > 0.0)
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(screen, _)| screen)
        .or_else(|| screens.first().copied())
}

/// Positions a panel of `panel_size` near `anchor`, preferring below then above,
/// and clamping strictly inside `screen_visible` (inset by [`SCREEN_MARGIN`]).
pub(crate) fn position_panel(
    anchor: Rect,
    panel_size: (f64, f64),
    screen_visible: Rect,
) -> (Rect, Placement) {
    let width = panel_size.0.max(0.0);
    let height = panel_size.1.max(0.0);

    let min_x = screen_visible.x + SCREEN_MARGIN;
    let max_x = screen_visible.right() - SCREEN_MARGIN - width;
    let x = clamp_axis(anchor.x, min_x, max_x, screen_visible.x);

    let min_y = screen_visible.y + SCREEN_MARGIN;
    let max_y = screen_visible.top() - SCREEN_MARGIN - height;

    let below_y = anchor.y - ANCHOR_GAP - height;
    let above_y = anchor.top() + ANCHOR_GAP;

    let space_below = (anchor.y - ANCHOR_GAP - min_y).max(0.0);
    let space_above = (screen_visible.top() - SCREEN_MARGIN - above_y).max(0.0);

    let (preferred_y, placement) = if below_y >= min_y {
        (below_y, Placement::Below)
    } else if above_y <= max_y || space_above > space_below {
        (above_y, Placement::Above)
    } else {
        (below_y, Placement::Below)
    };

    let y = clamp_axis(preferred_y, min_y, max_y, screen_visible.y);
    (Rect::new(x, y, width, height), placement)
}

fn clamp_axis(value: f64, min: f64, max: f64, fallback_origin: f64) -> f64 {
    if min <= max {
        value.clamp(min, max)
    } else {
        fallback_origin
    }
}

/// Returns `true` when `key_code` is the macOS virtual key code for Escape.
pub(crate) const fn is_escape_key(key_code: u16) -> bool {
    key_code == ESCAPE_KEY_CODE
}

/// Returns `true` if screen point `(x, y)` falls inside `rect` (edges inclusive).
pub(crate) const fn is_point_inside(rect: Rect, x: f64, y: f64) -> bool {
    rect.contains(x, y)
}

/// Builds the NSH [`Root`] for [`FixPanelView`] with least-privilege host capabilities.
fn fix_panel_root() -> Root {
    Root::of::<FixPanelView>().capabilities(fix_panel_capabilities())
}

define_class!(
    /// Borderless non-activating `NSPanel` that never takes key or main status.
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SlackerFixPanel"]
    struct NonActivatingPanel;

    unsafe impl NSObjectProtocol for NonActivatingPanel {}

    impl NonActivatingPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            false
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            false
        }

        /// Preserve the frame computed by [`position_panel`] instead of letting
        /// AppKit shift the window off an anchor or across display boundaries.
        #[unsafe(method(constrainFrameRect:toScreen:))]
        fn constrain_frame_rect(&self, frame: NSRect, _screen: Option<&NSScreen>) -> NSRect {
            frame
        }
    }
);

#[derive(Default)]
struct EventMonitors {
    local: Option<Retained<AnyObject>>,
    global_click: Option<Retained<AnyObject>>,
    global_key: Option<Retained<AnyObject>>,
}

impl EventMonitors {
    fn take_all(&mut self) -> [Option<Retained<AnyObject>>; 3] {
        [
            self.local.take(),
            self.global_click.take(),
            self.global_key.take(),
        ]
    }
}

fn remove_monitors(monitors: [Option<Retained<AnyObject>>; 3]) {
    for monitor in monitors.into_iter().flatten() {
        // SAFETY: each monitor token was returned by `NSEvent::addLocalMonitor*`
        // or `NSEvent::addGlobalMonitor*` and is removed exactly once.
        unsafe {
            NSEvent::removeMonitor(&monitor);
        }
    }
}

/// Target editor context bound to a visible suggestion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PopupTarget {
    pub(crate) field_id: u64,
    pub(crate) checked_text: String,
}

/// Returns `true` when a popup bound to `bound` must dismiss because focus moved
/// to another field or app, or because the target field's text changed.
pub(crate) fn should_dismiss_for_target_change(
    bound: Option<&PopupTarget>,
    live_field_id: Option<u64>,
    live_text: Option<&str>,
) -> bool {
    let Some(bound) = bound else {
        return false;
    };
    live_field_id != Some(bound.field_id) || live_text != Some(bound.checked_text.as_str())
}

type ApplyCallback = Rc<dyn Fn(&SuggestionContent)>;
type CopyCallback = Rc<dyn Fn(&str)>;
type DismissCallback = Rc<dyn Fn()>;

struct PanelState {
    panel: Retained<NonActivatingPanel>,
    app_view: Rc<AppView>,
    monitors: RefCell<EventMonitors>,
    payload: RefCell<Option<FixPanelPayload>>,
    target: RefCell<Option<PopupTarget>>,
    on_apply: RefCell<Option<ApplyCallback>>,
    on_copy: RefCell<Option<CopyCallback>>,
    on_dismiss: RefCell<Option<DismissCallback>>,
}

impl PanelState {
    fn hide(&self) {
        let monitors = self.monitors.borrow_mut().take_all();
        remove_monitors(monitors);
        *self.target.borrow_mut() = None;
        self.panel.orderOut(None);
    }

    fn is_point_in_panel(&self, x: f64, y: f64) -> bool {
        is_point_inside(Rect::from_ns_rect(self.panel.frame()), x, y)
    }

    fn handle_apply(&self, payload_suggestion: Option<SuggestionContent>) {
        let suggestion = payload_suggestion.or_else(|| match self.payload.borrow().as_ref() {
            Some(FixPanelPayload::Suggestion(current)) => Some(current.clone()),
            _ => None,
        });
        self.hide();
        if let (Some(suggestion), Some(cb)) = (suggestion, self.on_apply.borrow().clone()) {
            cb(&suggestion);
        }
    }

    fn handle_copy(&self, text_override: Option<String>) {
        let text = text_override.or_else(|| match self.payload.borrow().as_ref() {
            Some(FixPanelPayload::Fallback(c)) => Some(c.suggested_text.clone()),
            Some(FixPanelPayload::Suggestion(s)) => Some(s.replacement.clone()),
            None => None,
        });
        let Some(text) = text else {
            self.hide();
            return;
        };
        let cb = self.on_copy.borrow().clone();
        // Keep the panel open so the user can retry if the pasteboard write failed.
        let _copied = copy_with_feedback(&text, crate::pasteboard::copy_text, || {
            self.hide();
            if let Some(cb) = cb {
                cb(&text);
            }
        });
    }

    fn handle_dismiss(&self) {
        self.hide();
        let cb = self.on_dismiss.borrow().clone();
        if let Some(cb) = cb {
            cb();
        }
    }

    fn install_monitors(self: &Rc<Self>) {
        if self.monitors.borrow().local.is_some() {
            return;
        }

        let click_mask =
            NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
        let local_mask = click_mask | NSEventMask::KeyDown;

        let weak_local = Rc::downgrade(self);
        let local_block = RcBlock::new(move |event_ptr: NonNull<NSEvent>| -> *mut NSEvent {
            // SAFETY: AppKit passes a valid `NSEvent` pointer for the duration of the callback.
            let event = unsafe { event_ptr.as_ref() };
            if let Some(state) = weak_local.upgrade() {
                if event.r#type() == NSEventType::KeyDown && is_escape_key(event.keyCode()) {
                    state.handle_dismiss();
                    return std::ptr::null_mut();
                }
                if event.r#type() != NSEventType::KeyDown {
                    let loc = NSEvent::mouseLocation();
                    if !state.is_point_in_panel(loc.x, loc.y) {
                        state.handle_dismiss();
                    }
                }
            }
            event_ptr.as_ptr()
        });
        // SAFETY: `local_block` returns either `event_ptr` unchanged or null when consuming Escape.
        let local = unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(local_mask, &local_block)
        };

        let weak_click = Rc::downgrade(self);
        let click_block = RcBlock::new(move |_event_ptr: NonNull<NSEvent>| {
            if let Some(state) = weak_click.upgrade() {
                let loc = NSEvent::mouseLocation();
                if !state.is_point_in_panel(loc.x, loc.y) {
                    state.handle_dismiss();
                }
            }
        });
        let global_click =
            NSEvent::addGlobalMonitorForEventsMatchingMask_handler(click_mask, &click_block);

        let weak_key = Rc::downgrade(self);
        let key_block = RcBlock::new(move |event_ptr: NonNull<NSEvent>| {
            // SAFETY: AppKit passes a valid `NSEvent` pointer for the duration of the callback.
            let event = unsafe { event_ptr.as_ref() };
            if is_escape_key(event.keyCode())
                && let Some(state) = weak_key.upgrade()
            {
                state.handle_dismiss();
            }
        });
        let global_key = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
            NSEventMask::KeyDown,
            &key_block,
        );

        let mut monitors = self.monitors.borrow_mut();
        monitors.local = local;
        monitors.global_click = global_click;
        monitors.global_key = global_key;
    }
}

/// Live `AppKit` window properties reported for Tier 3 smoke verification (`slacker-b87`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FixPanelWindowInfo {
    pub(crate) window_id: isize,
    pub(crate) level: isize,
    pub(crate) expected_level: isize,
    pub(crate) visible: bool,
    pub(crate) can_become_key: bool,
    pub(crate) can_become_main: bool,
    pub(crate) frame: Rect,
}

/// Slacker-owned non-activating floating fix panel hosting [`FixPanelView`].
pub(crate) struct FixPanel {
    id: u64,
    mtm: MainThreadMarker,
    state: Rc<PanelState>,
}

impl FixPanel {
    /// Creates a hidden non-activating floating panel backed by NSH [`AppView`].
    pub(crate) fn new(mtm: MainThreadMarker) -> Self {
        let initial_rect = Rect::new(0.0, 0.0, PANEL_WIDTH, MIN_PANEL_HEIGHT).to_ns_rect();
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        // SAFETY: `mtm` proves execution on the AppKit main thread, the style mask
        // and backing store are valid constants, and `defer: false` initializes the
        // panel immediately via `NSWindow`'s designated initializer.
        let panel: Retained<NonActivatingPanel> = unsafe {
            msg_send![
                NonActivatingPanel::alloc(mtm),
                initWithContentRect: initial_rect,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        // SAFETY: `FixPanel` owns `panel` via `Retained` and calls `orderOut` rather than closing it.
        unsafe {
            panel.setReleasedWhenClosed(false);
        }
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        panel.setHidesOnDeactivate(false);
        panel.setFloatingPanel(true);
        // Set level after `setFloatingPanel(true)` because AppKit resets it to `NSFloatingWindowLevel` (3).
        panel.setLevel(NSPopUpMenuWindowLevel);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        panel.setAcceptsMouseMovedEvents(true);

        let app_view = AppView::new(
            mtm,
            AppOptions {
                title: String::from("Slacker Fix"),
                size: (PANEL_WIDTH_PT, MIN_PANEL_HEIGHT_PT),
                transparent: true,
                ..AppOptions::default()
            },
        );
        let id = NEXT_PANEL_ID.fetch_add(1, Ordering::Relaxed);
        let channel = app_view.host();
        channel.handle(FIX_PANEL_POST_APPLY, move |call| {
            let suggestion = SuggestionContent::from_json(call.data());
            DispatchQueue::main().exec_async(move || {
                with_panel_state(id, |state| state.handle_apply(suggestion));
            });
        });
        channel.handle(FIX_PANEL_POST_COPY, move |call| {
            let text_override = call
                .data()
                .get("text")
                .and_then(JsonValue::as_str)
                .map(ToOwned::to_owned);
            DispatchQueue::main().exec_async(move || {
                with_panel_state(id, |state| state.handle_copy(text_override));
            });
        });
        channel.handle(FIX_PANEL_POST_DISMISS, move |_call| {
            DispatchQueue::main().exec_async(move || {
                with_panel_state(id, PanelState::handle_dismiss);
            });
        });

        app_view.load(fix_panel_root().into());
        panel.setContentView(Some(&app_view.view()));

        let state = Rc::new(PanelState {
            panel,
            app_view,
            monitors: RefCell::new(EventMonitors::default()),
            payload: RefCell::new(None),
            target: RefCell::new(None),
            on_apply: RefCell::new(None),
            on_copy: RefCell::new(None),
            on_dismiss: RefCell::new(None),
        });
        PANEL_REGISTRY.with_borrow_mut(|registry| {
            registry.insert(id, Rc::downgrade(&state));
        });

        Self { id, mtm, state }
    }

    /// Sets an optional callback run on the main thread after Apply hides the panel.
    pub(crate) fn on_apply(&self, callback: impl Fn(&SuggestionContent) + 'static) {
        *self.state.on_apply.borrow_mut() = Some(Rc::new(callback));
    }

    /// Sets an optional callback run on the main thread after Copy copies text and hides the panel.
    pub(crate) fn on_copy(&self, callback: impl Fn(&str) + 'static) {
        *self.state.on_copy.borrow_mut() = Some(Rc::new(callback));
    }

    /// Sets an optional callback run on the main thread after Dismiss, outside click, Escape,
    /// or target text/focus change hides the panel.
    pub(crate) fn on_dismiss(&self, callback: impl Fn() + 'static) {
        *self.state.on_dismiss.borrow_mut() = Some(Rc::new(callback));
    }

    /// Shows or updates the floating panel in fallback mode anchored near `anchor`.
    ///
    /// Does not activate Slacker or steal key status from the target app.
    pub(crate) fn show(&self, anchor: Rect, content: FixPanelContent) {
        self.show_payload_inner(anchor, FixPanelPayload::Fallback(content), None);
    }

    /// Shows or updates the floating panel in per-issue suggestion mode anchored near `anchor`.
    #[expect(dead_code, reason = "kept for non-target-bound suggestion callers")]
    pub(crate) fn show_suggestion(&self, anchor: Rect, suggestion: SuggestionContent) {
        self.show_payload_inner(anchor, FixPanelPayload::Suggestion(suggestion), None);
    }

    /// Shows a per-issue suggestion card bound to `target` so subsequent text or focus
    /// changes dismiss the popup automatically.
    pub(crate) fn show_suggestion_for_target(
        &self,
        anchor: Rect,
        suggestion: SuggestionContent,
        target: PopupTarget,
    ) {
        self.show_payload_inner(
            anchor,
            FixPanelPayload::Suggestion(suggestion),
            Some(target),
        );
    }

    /// Shows or updates the floating panel with either a suggestion card or fallback payload.
    #[expect(dead_code, reason = "kept for generic payload callers")]
    pub(crate) fn show_payload(&self, anchor: Rect, payload: FixPanelPayload) {
        self.show_payload_inner(anchor, payload, None);
    }

    fn show_payload_inner(
        &self,
        anchor: Rect,
        payload: FixPanelPayload,
        target: Option<PopupTarget>,
    ) {
        let height = estimate_payload_height(&payload);
        let screens = self.screen_visible_frames();
        let screen = select_screen_frame(anchor, &screens)
            .unwrap_or_else(|| Rect::new(0.0, 0.0, 1440.0, 900.0));
        let (frame, _placement) = position_panel(anchor, (PANEL_WIDTH, height), screen);

        let json = payload.to_json();
        *self.state.payload.borrow_mut() = Some(payload);
        *self.state.target.borrow_mut() = target;
        // Best effort: the engine channel only rejects after shutdown or >256 queued events.
        let _ = self.state.app_view.host().send(FIX_PANEL_EVENT_SHOW, json);

        self.state.panel.setFrame_display(frame.to_ns_rect(), true);
        self.state.panel.orderFrontRegardless();
        self.state.install_monitors();
    }

    /// Dismisses a target-bound popup immediately if the target field's text changed.
    pub(crate) fn on_target_text_changed(&self, field_id: u64, live_text: &str) {
        if !self.is_visible() {
            return;
        }
        let should_dismiss = should_dismiss_for_target_change(
            self.state.target.borrow().as_ref(),
            Some(field_id),
            Some(live_text),
        );
        if should_dismiss {
            self.state.handle_dismiss();
        }
    }

    /// Dismisses a target-bound popup immediately when focus moves away or clears.
    pub(crate) fn on_target_focus_changed(&self, live_field_id: Option<u64>) {
        if !self.is_visible() {
            return;
        }
        let should_dismiss = self
            .state
            .target
            .borrow()
            .as_ref()
            .is_some_and(|bound| Some(bound.field_id) != live_field_id);
        if should_dismiss {
            self.state.handle_dismiss();
        }
    }

    /// Hides the panel and removes its event monitors.
    pub(crate) fn hide(&self) {
        self.state.hide();
    }

    /// Returns whether the panel is currently ordered on screen.
    pub(crate) fn is_visible(&self) -> bool {
        self.state.panel.isVisible()
    }

    /// Snapshots live `AppKit` window properties for Tier 3 smoke verification.
    pub(crate) fn window_info(&self) -> FixPanelWindowInfo {
        let panel = &self.state.panel;
        FixPanelWindowInfo {
            window_id: panel.windowNumber(),
            level: panel.level(),
            expected_level: NSPopUpMenuWindowLevel,
            visible: panel.isVisible(),
            can_become_key: panel.canBecomeKeyWindow(),
            can_become_main: panel.canBecomeMainWindow(),
            frame: Rect::from_ns_rect(panel.frame()),
        }
    }

    /// Returns the fallback content last passed to [`Self::show`], if active.
    #[expect(dead_code, reason = "kept for panel state inspection and tests")]
    pub(crate) fn current_content(&self) -> Option<FixPanelContent> {
        match self.state.payload.borrow().as_ref() {
            Some(FixPanelPayload::Fallback(content)) => Some(content.clone()),
            _ => None,
        }
    }

    /// Returns the active suggestion or fallback payload last shown, if any.
    #[expect(dead_code, reason = "kept for panel state inspection and tests")]
    pub(crate) fn current_payload(&self) -> Option<FixPanelPayload> {
        self.state.payload.borrow().clone()
    }

    fn screen_visible_frames(&self) -> Vec<Rect> {
        let screens = NSScreen::screens(self.mtm);
        let mut frames: Vec<Rect> = screens
            .iter()
            .map(|screen| Rect::from_ns_rect(screen.visibleFrame()))
            .collect();
        if frames.is_empty()
            && let Some(main) = NSScreen::mainScreen(self.mtm)
        {
            frames.push(Rect::from_ns_rect(main.visibleFrame()));
        }
        frames
    }
}

impl Drop for FixPanel {
    fn drop(&mut self) {
        PANEL_REGISTRY.with_borrow_mut(|registry| {
            registry.remove(&self.id);
        });
        self.state.hide();
        self.state.app_view.stop();
    }
}

fn copy_with_feedback(
    text: &str,
    copy_fn: impl FnOnce(&str) -> bool,
    on_success: impl FnOnce(),
) -> bool {
    if !copy_fn(text) {
        return false;
    }
    on_success();
    true
}

fn with_panel_state(id: u64, f: impl FnOnce(&PanelState)) {
    let weak = PANEL_REGISTRY.with_borrow(|registry| registry.get(&id).cloned());
    if let Some(state) = weak.and_then(|w| w.upgrade()) {
        f(&state);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ANCHOR_GAP, PANEL_WIDTH, Placement, PopupTarget, Rect, SCREEN_MARGIN, copy_with_feedback,
        is_escape_key, is_point_inside, position_panel, select_screen_frame,
        should_dismiss_for_target_change,
    };

    const PRIMARY: Rect = Rect::new(0.0, 0.0, 1440.0, 875.0);
    const SECONDARY: Rect = Rect::new(1440.0, 0.0, 1920.0, 1055.0);

    #[test]
    fn copy_with_feedback_runs_callback_only_on_pasteboard_success() {
        let mut called = false;
        let ok = copy_with_feedback("fixed text", |text| text == "fixed text", || called = true);
        assert!(ok, "expected copy success");
        assert!(called, "expected callback after successful copy");

        let mut failed_called = false;
        let fail = copy_with_feedback("fixed text", |_| false, || failed_called = true);
        assert!(!fail, "expected copy failure");
        assert!(
            !failed_called,
            "must not hide or flash when pasteboard write fails"
        );
    }

    #[test]
    fn places_below_anchor_when_room_available() {
        let anchor = Rect::new(300.0, 500.0, 400.0, 60.0);
        let (frame, placement) = position_panel(anchor, (PANEL_WIDTH, 180.0), PRIMARY);

        assert_eq!(placement, Placement::Below, "expected panel below anchor");
        assert!(
            (frame.x - 300.0).abs() < f64::EPSILON,
            "expected left edge aligned with anchor"
        );
        assert!(
            (frame.top() - (anchor.y - ANCHOR_GAP)).abs() < f64::EPSILON,
            "expected panel top separated by ANCHOR_GAP below anchor bottom"
        );
    }

    #[test]
    fn flips_above_anchor_when_near_bottom_edge() {
        let anchor = Rect::new(300.0, 40.0, 400.0, 48.0);
        let (frame, placement) = position_panel(anchor, (PANEL_WIDTH, 180.0), PRIMARY);

        assert_eq!(placement, Placement::Above, "expected panel above anchor");
        assert!(
            (frame.y - (anchor.top() + ANCHOR_GAP)).abs() < f64::EPSILON,
            "expected panel bottom separated by ANCHOR_GAP above anchor top"
        );
    }

    #[test]
    fn clamps_right_and_left_edges_inside_screen() {
        let right_anchor = Rect::new(1350.0, 500.0, 80.0, 40.0);
        let (right_frame, _) = position_panel(right_anchor, (PANEL_WIDTH, 180.0), PRIMARY);
        assert!(
            right_frame.right() <= PRIMARY.right() - SCREEN_MARGIN,
            "expected right edge clamped inside screen: {right_frame:?}"
        );

        let left_anchor = Rect::new(-50.0, 500.0, 80.0, 40.0);
        let (left_frame, _) = position_panel(left_anchor, (PANEL_WIDTH, 180.0), PRIMARY);
        assert!(
            left_frame.x >= PRIMARY.x + SCREEN_MARGIN,
            "expected left edge clamped inside screen: {left_frame:?}"
        );
    }

    #[test]
    fn clamps_vertically_when_screen_shorter_than_panel() {
        let tiny = Rect::new(0.0, 0.0, 300.0, 120.0);
        let anchor = Rect::new(20.0, 40.0, 100.0, 30.0);
        let (frame, _) = position_panel(anchor, (PANEL_WIDTH, 200.0), tiny);

        assert!(
            (frame.x - tiny.x).abs() < f64::EPSILON,
            "expected degenerate x pinned to screen origin: {frame:?}"
        );
        assert!(
            (frame.y - tiny.y).abs() < f64::EPSILON,
            "expected degenerate y pinned to screen origin: {frame:?}"
        );
    }

    #[test]
    fn selects_secondary_display_containing_anchor() {
        let anchor = Rect::new(1800.0, 400.0, 240.0, 40.0);
        let screen = select_screen_frame(anchor, &[PRIMARY, SECONDARY]);
        assert_eq!(screen, Some(SECONDARY), "expected secondary display");
    }

    #[test]
    fn selects_display_with_largest_intersection_when_center_offscreen() {
        let anchor = Rect::new(1380.0, 300.0, 200.0, 40.0);
        let screen = select_screen_frame(anchor, &[PRIMARY, SECONDARY]);
        assert_eq!(
            screen,
            Some(SECONDARY),
            "expected display with larger overlap"
        );
    }

    #[test]
    fn picks_escape_key_and_outside_click_bounds() {
        assert!(is_escape_key(53), "expected key code 53 to be Escape");
        assert!(!is_escape_key(36), "expected Return not to be Escape");

        let rect = Rect::new(100.0, 200.0, 420.0, 180.0);
        assert!(
            is_point_inside(rect, 100.0, 200.0),
            "expected bottom-left corner inside"
        );
        assert!(
            is_point_inside(rect, 520.0, 380.0),
            "expected top-right corner inside"
        );
        assert!(
            !is_point_inside(rect, 99.0, 250.0),
            "expected point left of panel outside"
        );
        assert!(
            !is_point_inside(rect, 250.0, 381.0),
            "expected point above panel outside"
        );
    }

    #[test]
    fn dismisses_only_when_bound_target_text_or_focus_changes() {
        let target = PopupTarget {
            field_id: 7,
            checked_text: String::from("teh cat"),
        };

        assert!(
            !should_dismiss_for_target_change(None, Some(99), Some("other")),
            "expected unbound fallback panel not to dismiss"
        );
        assert!(
            !should_dismiss_for_target_change(Some(&target), Some(7), Some("teh cat")),
            "expected unchanged target not to dismiss"
        );
        assert!(
            should_dismiss_for_target_change(Some(&target), Some(7), Some("the cat")),
            "expected text edit to dismiss suggestion popup"
        );
        assert!(
            should_dismiss_for_target_change(Some(&target), Some(8), Some("teh cat")),
            "expected focus switch to another field to dismiss suggestion popup"
        );
        assert!(
            should_dismiss_for_target_change(Some(&target), None, None),
            "expected focus loss to dismiss suggestion popup"
        );
    }
}
