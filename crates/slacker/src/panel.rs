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
use nsh_base::{button, theme};
use nsh_core::{
    LiveRegion,
    access::Capabilities,
    prelude::{
        AccessibilityRole, Accessible, ComponentBuilder, FontWeight, IntoElement, Length,
        ParentElement, Styled, component, host_post, on_host_event, px, scroll, signal, text, view,
        when,
    },
};
use nsh_platform_macos::{
    AppOptions, AppView, Root,
    objc2::{
        MainThreadMarker, MainThreadOnly, define_class, msg_send,
        rc::Retained,
        runtime::{AnyObject, NSObjectProtocol},
    },
    objc2_app_kit::{
        NSBackingStoreType, NSColor, NSEvent, NSEventMask, NSEventType, NSPanel, NSPasteboard,
        NSPasteboardTypeString, NSPopUpMenuWindowLevel, NSResponder, NSScreen, NSWindow,
        NSWindowCollectionBehavior, NSWindowStyleMask,
    },
    objc2_foundation::{NSObject, NSPoint, NSRect, NSSize, NSString},
};
use serde_json::{Value as JsonValue, json};

/// Initial panel width in integer points (shared with [`AppOptions`]).
const PANEL_WIDTH_PT: i32 = 420;
/// Minimum panel height in integer points (shared with [`AppOptions`]).
const MIN_PANEL_HEIGHT_PT: i32 = 156;
/// Default panel width in `AppKit` points.
pub(crate) const PANEL_WIDTH: f64 = 420.0;
/// Minimum panel height in `AppKit` points.
pub(crate) const MIN_PANEL_HEIGHT: f64 = 156.0;
/// Maximum panel height in `AppKit` points.
pub(crate) const MAX_PANEL_HEIGHT: f64 = 320.0;
/// Gap between the anchored text field frame and the panel.
pub(crate) const ANCHOR_GAP: f64 = 8.0;
/// Minimum inset from screen visible frame edges.
pub(crate) const SCREEN_MARGIN: f64 = 8.0;
/// macOS virtual key code for Escape (`kVK_Escape`).
const ESCAPE_KEY_CODE: u16 = 53;

/// Host-to-NSH event updating the displayed fallback/review payload.
const EVENT_SHOW: &str = "fix_panel.show";
/// NSH-to-host post fired when the user presses Copy.
const POST_COPY: &str = "fix_panel.copy";
/// NSH-to-host post fired when the user presses Dismiss.
const POST_DISMISS: &str = "fix_panel.dismiss";

/// Estimated characters per wrapped line inside the suggested-text body.
const APPROX_CHARS_PER_LINE: usize = 54;
/// Vertical chrome (header, message, footer, padding, gaps) excluding body text.
const BASE_CHROME_HEIGHT: f64 = 112.0;
/// Vertical padding added when a secondary detail line is present.
const DETAIL_EXTRA_HEIGHT: f64 = 20.0;
/// Estimated line height of the body text in points.
const BODY_LINE_HEIGHT: f64 = 19.0;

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

/// Why a check result was routed to the floating fix panel instead of written in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FallbackReason {
    /// A rich-draft edit overlapped a mention node.
    RichDraftMentionGuard,
    /// A rich-draft edit overlapped an embedded object (`U+FFFC`).
    RichDraftEmbeddedObject,
    /// A rich-draft edit was blocked by structural formatting guards.
    RichDraftStructureGuard,
    /// AX text-marker walking or focus verification failed during a rich-draft edit.
    RichDraftMarkerOrFocusFailed,
    /// The LLM rewrite exceeded the 30% word-level edit distance guardrail.
    LargeRewrite { distance_percent: Option<u8> },
    /// The draft changed while the check was in flight.
    StaleText,
}

impl FallbackReason {
    pub(crate) const fn title(&self) -> &'static str {
        match self {
            Self::RichDraftMentionGuard => "Mention protected",
            Self::RichDraftEmbeddedObject => "Embedded item protected",
            Self::RichDraftStructureGuard => "Rich draft not edited",
            Self::RichDraftMarkerOrFocusFailed => "Could not apply in place",
            Self::LargeRewrite { .. } => "Large rewrite",
            Self::StaleText => "Draft changed",
        }
    }

    pub(crate) const fn badge(&self) -> &'static str {
        match self {
            Self::RichDraftMentionGuard
            | Self::RichDraftEmbeddedObject
            | Self::RichDraftStructureGuard
            | Self::RichDraftMarkerOrFocusFailed => "Blocked",
            Self::LargeRewrite { .. } => "Review",
            Self::StaleText => "Outdated",
        }
    }

    pub(crate) fn message(&self) -> String {
        match self {
            Self::RichDraftMentionGuard => {
                String::from("The fix touched a mention, so nothing was changed in place.")
            }
            Self::RichDraftEmbeddedObject => {
                String::from("The fix touched an inline object or emoji, so nothing was changed.")
            }
            Self::RichDraftStructureGuard => {
                String::from("Rich formatting prevented a safe in-place edit.")
            }
            Self::RichDraftMarkerOrFocusFailed => {
                String::from("Could not safely locate the text in place. Copy the fix instead.")
            }
            Self::LargeRewrite {
                distance_percent: Some(pct),
            } => format!("Rewrite changed {pct}% of the draft (over 30%). Review before copying."),
            Self::LargeRewrite {
                distance_percent: None,
            } => String::from("Rewrite changed more than 30% of the draft. Review before copying."),
            Self::StaleText => {
                String::from("The draft changed during the check, so nothing was overwritten.")
            }
        }
    }

    const fn kind_tag(&self) -> &'static str {
        match self {
            Self::RichDraftMentionGuard => "rich_draft_mention",
            Self::RichDraftEmbeddedObject => "rich_draft_embedded_object",
            Self::RichDraftStructureGuard => "rich_draft_structure",
            Self::RichDraftMarkerOrFocusFailed => "rich_draft_marker_or_focus",
            Self::LargeRewrite { .. } => "large_rewrite",
            Self::StaleText => "stale_text",
        }
    }

    fn from_json(value: &JsonValue) -> Option<Self> {
        let kind = value.get("kind")?.as_str()?;
        match kind {
            "rich_draft_mention" => Some(Self::RichDraftMentionGuard),
            "rich_draft_embedded_object" => Some(Self::RichDraftEmbeddedObject),
            "rich_draft_structure" => Some(Self::RichDraftStructureGuard),
            "rich_draft_marker_or_focus" => Some(Self::RichDraftMarkerOrFocusFailed),
            "large_rewrite" => {
                let distance_percent = value
                    .get("distance_percent")
                    .and_then(JsonValue::as_u64)
                    .and_then(|n| u8::try_from(n).ok());
                Some(Self::LargeRewrite { distance_percent })
            }
            "stale_text" => Some(Self::StaleText),
            _ => None,
        }
    }
}

/// Content rendered inside the floating fix panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FixPanelContent {
    pub(crate) reason: FallbackReason,
    pub(crate) suggested_text: String,
    pub(crate) detail: Option<String>,
}

impl Default for FixPanelContent {
    fn default() -> Self {
        Self {
            reason: FallbackReason::StaleText,
            suggested_text: String::new(),
            detail: None,
        }
    }
}

impl FixPanelContent {
    pub(crate) fn to_json(&self) -> JsonValue {
        let distance_percent = match self.reason {
            FallbackReason::LargeRewrite { distance_percent } => distance_percent,
            FallbackReason::RichDraftMentionGuard
            | FallbackReason::RichDraftEmbeddedObject
            | FallbackReason::RichDraftStructureGuard
            | FallbackReason::RichDraftMarkerOrFocusFailed
            | FallbackReason::StaleText => None,
        };
        json!({
            "kind": self.reason.kind_tag(),
            "distance_percent": distance_percent,
            "suggested_text": self.suggested_text,
            "detail": self.detail,
        })
    }

    pub(crate) fn from_json(value: &JsonValue) -> Option<Self> {
        let reason = FallbackReason::from_json(value)?;
        let suggested_text = value
            .get("suggested_text")
            .and_then(JsonValue::as_str)?
            .to_owned();
        let detail = value
            .get("detail")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        Some(Self {
            reason,
            suggested_text,
            detail,
        })
    }
}

/// Estimates panel height in points from the suggested text and optional detail line.
pub(crate) fn estimate_panel_height(suggested_text: &str, detail: Option<&str>) -> f64 {
    let lines: usize = suggested_text
        .split('\n')
        .map(|line| {
            let chars = line.chars().count();
            chars.max(1).div_ceil(APPROX_CHARS_PER_LINE)
        })
        .sum::<usize>()
        .max(1);
    let lines_f = f64::from(u32::try_from(lines).unwrap_or(u32::MAX));
    let detail_height = if detail.is_some_and(|s| !s.is_empty()) {
        DETAIL_EXTRA_HEIGHT
    } else {
        0.0
    };
    let raw = BASE_CHROME_HEIGHT + detail_height + lines_f * BODY_LINE_HEIGHT;
    raw.clamp(MIN_PANEL_HEIGHT, MAX_PANEL_HEIGHT)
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
    let grants = json!({ "host": [POST_COPY, POST_DISMISS] });
    let caps = Capabilities::from_json(&grants)
        .expect("static fix-panel host capability grant JSON must be valid");
    Root::of::<FixPanelView>().capabilities(caps)
}

/// Rust-only NSH component rendered inside the non-activating floating fix panel.
#[component]
pub(crate) fn FixPanelView() -> impl IntoElement {
    let state = signal(FixPanelContent::default());
    let content_for_event = state;
    on_host_event(EVENT_SHOW, move |payload| {
        if let Some(next) = FixPanelContent::from_json(payload) {
            content_for_event.set(next);
        }
    });

    let copy_state = state;
    view()
        .role(AccessibilityRole::Dialog)
        .label("Slacker fix suggestion")
        .flex_1()
        .w_full()
        .h_full()
        .rounded(px(12.0))
        .border(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .p(px(14.0))
        .gap(px(10.0))
        .overflow_hidden()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(move || state.get().reason.title())
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().popover_foreground),
                )
                .child(
                    view()
                        .rounded(px(6.0))
                        .bg(move || theme().secondary)
                        .px(px(8.0))
                        .py(px(2.0))
                        .child(
                            text(move || state.get().reason.badge())
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().secondary_foreground),
                        ),
                ),
        )
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .gap(px(2.0))
                .child(
                    text(move || state.get().reason.message())
                        .text_size(px(12.0))
                        .text_color(move || theme().muted_foreground),
                )
                .child(when(
                    move || state.get().detail.is_some(),
                    move || {
                        text(move || state.get().detail.unwrap_or_default())
                            .text_size(px(11.0))
                            .text_color(move || theme().muted_foreground)
                    },
                )),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(48.0))
                .rounded(px(8.0))
                .border(px(1.0))
                .border_color(move || theme().border)
                .bg(move || theme().muted)
                .overflow_hidden()
                .child(
                    scroll().flex_1().p(px(10.0)).child(
                        text(move || state.get().suggested_text)
                            .text_size(px(13.0))
                            .text_color(move || theme().foreground),
                    ),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(
                    text("Esc to close")
                        .flex_1()
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground),
                )
                .child(panel_button(
                    "Dismiss",
                    "Dismiss",
                    "Closes the fix panel without copying",
                    "fix-panel-dismiss",
                    ButtonVariant::Secondary,
                    || host_post(POST_DISMISS, JsonValue::Null),
                ))
                .child(panel_button(
                    "Copy",
                    "Copy suggested fix",
                    "Copies the suggested text to the clipboard and closes the panel",
                    "fix-panel-copy",
                    ButtonVariant::Primary,
                    move || {
                        let suggested = copy_state.get().suggested_text;
                        host_post(POST_COPY, json!({ "text": suggested }));
                    },
                )),
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonVariant {
    Primary,
    Secondary,
}

fn panel_button(
    title: &'static str,
    accessibility_label: &'static str,
    accessibility_hint: &'static str,
    test_id: &'static str,
    variant: ButtonVariant,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let primary = variant == ButtonVariant::Primary;
    button()
        .on_press(on_press)
        .accessibility_label(accessibility_label)
        .accessibility_hint(accessibility_hint)
        .test_id(test_id)
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(28.0))
        .px(px(14.0))
        .rounded(move || Length::from(theme().radius))
        .border(px(1.0))
        .border_color(move || {
            if primary {
                theme().primary
            } else {
                theme().border
            }
        })
        .bg(move || {
            if primary {
                theme().primary
            } else {
                theme().secondary
            }
        })
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            text(title)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if primary {
                        theme().primary_foreground
                    } else {
                        theme().secondary_foreground
                    }
                }),
        )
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

type CopyCallback = Rc<dyn Fn(&str)>;
type DismissCallback = Rc<dyn Fn()>;

struct PanelState {
    panel: Retained<NonActivatingPanel>,
    app_view: Rc<AppView>,
    monitors: RefCell<EventMonitors>,
    content: RefCell<Option<FixPanelContent>>,
    on_copy: RefCell<Option<CopyCallback>>,
    on_dismiss: RefCell<Option<DismissCallback>>,
}

impl PanelState {
    fn hide(&self) {
        let monitors = self.monitors.borrow_mut().take_all();
        remove_monitors(monitors);
        self.panel.orderOut(None);
    }

    fn is_point_in_panel(&self, x: f64, y: f64) -> bool {
        is_point_inside(Rect::from_ns_rect(self.panel.frame()), x, y)
    }

    fn handle_copy(&self, text_override: Option<String>) {
        let text = text_override.or_else(|| {
            self.content
                .borrow()
                .as_ref()
                .map(|c| c.suggested_text.clone())
        });
        let Some(text) = text else {
            self.hide();
            return;
        };
        if !copy_to_clipboard(&text) {
            // Keep the panel open so the user can retry if the pasteboard write failed.
            return;
        }
        self.hide();
        let cb = self.on_copy.borrow().clone();
        if let Some(cb) = cb {
            cb(&text);
        }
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

/// Slacker-owned non-activating floating fix panel hosting [`FixPanelView`].
#[expect(dead_code, reason = "wired up in hotkey flow (slacker-y9x)")]
pub(crate) struct FixPanel {
    id: u64,
    mtm: MainThreadMarker,
    state: Rc<PanelState>,
}

#[expect(dead_code, reason = "wired up in hotkey flow (slacker-y9x)")]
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
        panel.setLevel(NSPopUpMenuWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        panel.setHidesOnDeactivate(false);
        panel.setFloatingPanel(true);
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
        channel.handle(POST_COPY, move |call| {
            let text_override = call
                .data()
                .get("text")
                .and_then(JsonValue::as_str)
                .map(ToOwned::to_owned);
            DispatchQueue::main().exec_async(move || {
                with_panel_state(id, |state| state.handle_copy(text_override));
            });
        });
        channel.handle(POST_DISMISS, move |_call| {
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
            content: RefCell::new(None),
            on_copy: RefCell::new(None),
            on_dismiss: RefCell::new(None),
        });
        PANEL_REGISTRY.with_borrow_mut(|registry| {
            registry.insert(id, Rc::downgrade(&state));
        });

        Self { id, mtm, state }
    }

    /// Sets an optional callback run on the main thread after Copy copies text and hides the panel.
    pub(crate) fn on_copy(&self, callback: impl Fn(&str) + 'static) {
        *self.state.on_copy.borrow_mut() = Some(Rc::new(callback));
    }

    /// Sets an optional callback run on the main thread after Dismiss, outside click, or Escape hides the panel.
    pub(crate) fn on_dismiss(&self, callback: impl Fn() + 'static) {
        *self.state.on_dismiss.borrow_mut() = Some(Rc::new(callback));
    }

    /// Shows or updates the floating panel anchored near `anchor` (`AppKit` screen coordinates).
    ///
    /// Does not activate Slacker or steal key status from the target app.
    pub(crate) fn show(&self, anchor: Rect, content: FixPanelContent) {
        let height = estimate_panel_height(&content.suggested_text, content.detail.as_deref());
        let screens = self.screen_visible_frames();
        let screen = select_screen_frame(anchor, &screens)
            .unwrap_or_else(|| Rect::new(0.0, 0.0, 1440.0, 900.0));
        let (frame, _placement) = position_panel(anchor, (PANEL_WIDTH, height), screen);

        let payload = content.to_json();
        *self.state.content.borrow_mut() = Some(content);
        // Best effort: the engine channel only rejects after shutdown or >256 queued events.
        let _ = self.state.app_view.host().send(EVENT_SHOW, payload);

        self.state.panel.setFrame_display(frame.to_ns_rect(), true);
        self.state.panel.orderFrontRegardless();
        self.state.install_monitors();
    }

    /// Hides the panel and removes its event monitors.
    pub(crate) fn hide(&self) {
        self.state.hide();
    }

    /// Returns whether the panel is currently ordered on screen.
    pub(crate) fn is_visible(&self) -> bool {
        self.state.panel.isVisible()
    }

    /// Returns the content last passed to [`Self::show`], if any.
    pub(crate) fn current_content(&self) -> Option<FixPanelContent> {
        self.state.content.borrow().clone()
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

fn with_panel_state(id: u64, f: impl FnOnce(&PanelState)) {
    let weak = PANEL_REGISTRY.with_borrow(|registry| registry.get(&id).cloned());
    if let Some(state) = weak.and_then(|w| w.upgrade()) {
        f(&state);
    }
}

fn copy_to_clipboard(text: &str) -> bool {
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    let ns_text = NSString::from_str(text);
    // SAFETY: `NSPasteboardTypeString` is a static immutable AppKit pasteboard type constant.
    let string_type = unsafe { NSPasteboardTypeString };
    pasteboard.setString_forType(&ns_text, string_type)
}

#[cfg(test)]
mod tests {
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::{EngineConfig, HostChannel};
    use nsh_testing::Headless;
    use std::sync::{Arc, Mutex};

    use super::{
        ANCHOR_GAP, EVENT_SHOW, FallbackReason, FixPanelContent, MAX_PANEL_HEIGHT,
        MIN_PANEL_HEIGHT, PANEL_WIDTH, POST_COPY, POST_DISMISS, Placement, Rect, SCREEN_MARGIN,
        estimate_panel_height, fix_panel_root, is_escape_key, is_point_inside, position_panel,
        select_screen_frame,
    };

    const PRIMARY: Rect = Rect::new(0.0, 0.0, 1440.0, 875.0);
    const SECONDARY: Rect = Rect::new(1440.0, 0.0, 1920.0, 1055.0);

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
    fn estimates_height_within_bounds() {
        let short = estimate_panel_height("Hello world", None);
        assert!(
            (short - MIN_PANEL_HEIGHT).abs() < f64::EPSILON,
            "expected short text clamped to MIN_PANEL_HEIGHT, got {short}"
        );

        let long_text = "word ".repeat(300);
        let long = estimate_panel_height(&long_text, Some("Guard detail"));
        assert!(
            (long - MAX_PANEL_HEIGHT).abs() < f64::EPSILON,
            "expected long text clamped to MAX_PANEL_HEIGHT, got {long}"
        );
    }

    #[test]
    fn round_trips_all_fallback_reasons_through_json() {
        let cases = [
            FixPanelContent {
                reason: FallbackReason::RichDraftMentionGuard,
                suggested_text: String::from("Hi @alice, let's ship this."),
                detail: Some(String::from("Overlaps mention node at 3..9.")),
            },
            FixPanelContent {
                reason: FallbackReason::RichDraftEmbeddedObject,
                suggested_text: String::from("Looks great!"),
                detail: None,
            },
            FixPanelContent {
                reason: FallbackReason::RichDraftStructureGuard,
                suggested_text: String::from("Formatted draft text."),
                detail: None,
            },
            FixPanelContent {
                reason: FallbackReason::RichDraftMarkerOrFocusFailed,
                suggested_text: String::from("Recovered fix text."),
                detail: None,
            },
            FixPanelContent {
                reason: FallbackReason::LargeRewrite {
                    distance_percent: Some(42),
                },
                suggested_text: String::from("A substantially rewritten message."),
                detail: None,
            },
            FixPanelContent {
                reason: FallbackReason::StaleText,
                suggested_text: String::from("Original suggested fix."),
                detail: None,
            },
        ];

        for case in cases {
            let encoded = case.to_json();
            let decoded = FixPanelContent::from_json(&encoded);
            assert_eq!(
                decoded.as_ref(),
                Some(&case),
                "expected JSON round-trip for {case:?}"
            );
        }
    }

    fn start_headless_panel(channel: HostChannel) -> Headless {
        let mut config = EngineConfig::new(fix_panel_root());
        config.host = channel;
        config.ui_sets = vec![nsh_base::registry()];
        let mut app = Headless::start(config).expect("headless NSH engine should start");
        app.set_viewport(Size::new(Points(420.0), Points(220.0)))
            .expect("viewport should update");
        app.first_render().expect("initial render should complete");
        app
    }

    #[test]
    fn headless_renders_fallback_cases_and_posts_actions() {
        let channel = HostChannel::new();
        let copied = Arc::new(Mutex::new(Vec::<String>::new()));
        let dismissed = Arc::new(Mutex::new(0usize));

        let copied_slot = Arc::clone(&copied);
        channel.handle(POST_COPY, move |call| {
            if let Some(value) = call.data().get("text").and_then(serde_json::Value::as_str) {
                copied_slot
                    .lock()
                    .expect("copied lock")
                    .push(value.to_owned());
            }
        });
        let dismissed_slot = Arc::clone(&dismissed);
        channel.handle(POST_DISMISS, move |_call| {
            *dismissed_slot.lock().expect("dismissed lock") += 1;
        });

        let payload = FixPanelContent {
            reason: FallbackReason::LargeRewrite {
                distance_percent: Some(42),
            },
            suggested_text: String::from("Fixed draft text ready to copy."),
            detail: None,
        };
        channel
            .send(EVENT_SHOW, payload.to_json())
            .expect("send initial show event");

        let mut app = start_headless_panel(channel);
        app.wait_for("Large rewrite")
            .expect("expected Large rewrite heading");
        assert!(
            app.screen().texts().iter().any(|t| t.contains("42%")),
            "expected percentage in message: {:?}",
            app.screen().texts()
        );
        assert!(
            app.shows("Fixed draft text ready to copy."),
            "expected suggested text: {:?}",
            app.screen().texts()
        );
        assert!(app.shows("Copy"), "expected Copy button");
        assert!(app.shows("Dismiss"), "expected Dismiss button");

        app.press("role:button[Copy suggested fix]")
            .expect("Copy button should be accessible by role and label");
        app.wait_until(
            "Copy post arrives on HostChannel",
            std::time::Duration::from_secs(1),
            |_| !copied.lock().expect("copied lock").is_empty(),
        )
        .expect("Copy post should arrive on HostChannel");
        assert_eq!(
            *copied.lock().expect("copied lock"),
            vec![String::from("Fixed draft text ready to copy.")],
            "expected Copy post to carry suggested text"
        );

        let mention_payload = FixPanelContent {
            reason: FallbackReason::RichDraftMentionGuard,
            suggested_text: String::from("Ping @bob tomorrow."),
            detail: Some(String::from("Mention protected at 5..9.")),
        };
        app.send_host_event(EVENT_SHOW, mention_payload.to_json())
            .expect("send mention show event");
        app.wait_for("Mention protected")
            .expect("expected updated reason heading");
        assert!(
            app.shows("Ping @bob tomorrow."),
            "expected updated suggested text"
        );
        assert!(
            app.shows("Mention protected at 5..9."),
            "expected detail line"
        );

        app.press("role:button[Dismiss]")
            .expect("Dismiss button should be accessible by role and label");
        app.wait_until(
            "Dismiss post arrives on HostChannel",
            std::time::Duration::from_secs(1),
            |_| *dismissed.lock().expect("dismissed lock") == 1,
        )
        .expect("Dismiss post should arrive on HostChannel");

        let stale_payload = FixPanelContent {
            reason: FallbackReason::StaleText,
            suggested_text: String::from("Stale draft fix."),
            detail: None,
        };
        app.send_host_event(EVENT_SHOW, stale_payload.to_json())
            .expect("send stale show event");
        app.wait_for("Draft changed")
            .expect("expected Draft changed heading");
        assert!(app.shows("Outdated"), "expected Outdated badge");
    }
}
