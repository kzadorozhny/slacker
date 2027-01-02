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
    cell::{Cell, RefCell},
    collections::HashMap,
    ptr::NonNull,
    rc::{Rc, Weak},
    sync::atomic::{AtomicU64, Ordering},
};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use nsh_platform_macos::{
    AppOptions, AppView, Appearance, Root,
    objc2::{
        AnyThread as _, MainThreadMarker, MainThreadOnly, define_class, msg_send,
        rc::Retained,
        runtime::{AnyObject, NSObjectProtocol, ProtocolObject},
    },
    objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua,
        NSAppearanceNameDarkAqua, NSApplication, NSBackingStoreType, NSColor, NSEvent, NSEventMask,
        NSEventPhase, NSEventType, NSPanel, NSPopUpMenuWindowLevel, NSResponder, NSScreen, NSView,
        NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
    },
    objc2_foundation::{
        NSActivityOptions, NSObject, NSPoint, NSProcessInfo, NSRect, NSSize, NSString,
        NSUserDefaults,
    },
};
use objc2_application_services::{AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{CFAttributedString, CFRange, CFString, CFType};
use objc2_core_graphics::CGColor;
use serde_json::{Value as JsonValue, json};
use slacker_ui::{
    FIX_PANEL_EVENT_SHOW, FIX_PANEL_EVENT_STEP_CHOICE, FIX_PANEL_EVENT_STEP_VARIANT,
    FIX_PANEL_EVENT_TRIGGER_ACTION, FIX_PANEL_POST_APPLY, FIX_PANEL_POST_COPY,
    FIX_PANEL_POST_DISMISS, FIX_PANEL_POST_IGNORE, FixPanelContent, FixPanelPayload, FixPanelView,
    MIN_PANEL_HEIGHT, PANEL_WIDTH, PanelPlacement, SuggestionContent, estimate_payload_size,
    fix_panel_capabilities,
};

use crate::{ax::copy_param, prefs::FixPanelTriggerMode};

/// Initial panel width in integer points (shared with [`AppOptions`]).
const PANEL_WIDTH_PT: i32 = 420;
/// Minimum panel height in integer points (shared with [`AppOptions`]).
const MIN_PANEL_HEIGHT_PT: i32 = 84;
/// Gap between the anchored highlighted text span (or fallback field frame) and the panel.
pub(crate) const ANCHOR_GAP: f64 = 8.0;
/// Minimum inset from screen visible frame edges.
pub(crate) const SCREEN_MARGIN: f64 = 8.0;
/// macOS virtual key code for Escape (`kVK_Escape`).
const ESCAPE_KEY_CODE: u16 = 53;
/// Trackpad/precise-scroll point delta required to advance one dictionary pill.
const PRECISE_SCROLL_THRESHOLD: f64 = 18.0;

/// Whether an `NSEventType::ScrollWheel` event carries discrete notches or precise point deltas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScrollInputKind {
    DiscreteNotch,
    PreciseTrackpad,
}

/// Lifecycle phase of a scroll gesture relevant to pill stepping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScrollPhase {
    Active,
    Began,
    Ended,
    Momentum,
}

/// Converts mouse-wheel notches and precise trackpad deltas into discrete `+/-1` pill steps.
#[derive(Debug, Default)]
pub(crate) struct ScrollWheelStepper {
    accum: Cell<f64>,
}

impl ScrollWheelStepper {
    pub(crate) fn reset(&self) {
        self.accum.set(0.0);
    }

    /// Processes a scroll event where positive `dy`/`dx` means stepping forward (next pill)
    /// and negative means stepping backward (previous pill).
    pub(crate) fn step(
        &self,
        kind: ScrollInputKind,
        dx: f64,
        dy: f64,
        phase: ScrollPhase,
    ) -> Option<i32> {
        match phase {
            ScrollPhase::Ended => {
                self.accum.set(0.0);
                return None;
            }
            ScrollPhase::Momentum => return None,
            ScrollPhase::Began => self.accum.set(0.0),
            ScrollPhase::Active => {}
        }
        let axis = if dy.abs() >= dx.abs() { dy } else { dx };
        if !axis.is_finite() || axis == 0.0 {
            return None;
        }
        match kind {
            ScrollInputKind::DiscreteNotch => {
                self.accum.set(0.0);
                Some(if axis > 0.0 { 1 } else { -1 })
            }
            ScrollInputKind::PreciseTrackpad => {
                let next = self.accum.get() + axis;
                if next >= PRECISE_SCROLL_THRESHOLD {
                    self.accum.set(
                        (next - PRECISE_SCROLL_THRESHOLD)
                            .clamp(0.0, PRECISE_SCROLL_THRESHOLD - 1.0),
                    );
                    Some(1)
                } else if next <= -PRECISE_SCROLL_THRESHOLD {
                    self.accum.set(
                        (next + PRECISE_SCROLL_THRESHOLD)
                            .clamp(-(PRECISE_SCROLL_THRESHOLD - 1.0), 0.0),
                    );
                    Some(-1)
                } else {
                    self.accum.set(next);
                    None
                }
            }
        }
    }
}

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

/// Positions a panel of `panel_size` near `anchor` (the highlighted/underlined text span rect,
/// or the enclosing edit control's visible frame when no span rect exists), preferring above
/// then below and clamping strictly inside `screen_visible` (inset by [`SCREEN_MARGIN`]).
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

    let above_y = anchor.top() + ANCHOR_GAP;
    let below_y = anchor.y - ANCHOR_GAP - height;

    let space_above = (screen_visible.top() - SCREEN_MARGIN - above_y).max(0.0);
    let space_below = (anchor.y - ANCHOR_GAP - min_y).max(0.0);

    let (preferred_y, placement) = if above_y <= max_y {
        (above_y, Placement::Above)
    } else if below_y >= min_y || space_below > space_above {
        (below_y, Placement::Below)
    } else {
        (above_y, Placement::Above)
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

/// Converts an `AppKit` screen-space pointer location to panel-local coordinates.
pub(crate) const fn screen_to_panel_local(frame: Rect, screen_x: f64, screen_y: f64) -> (f64, f64) {
    (screen_x - frame.x, screen_y - frame.y)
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

/// Detected Light/Dark appearance applied to the fix panel `NSPanel` only.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditorAppearance {
    /// Target editor appearance could not be determined; follow macOS system appearance (`nil`).
    #[default]
    System,
    /// Match a light editor surface (`NSAppearanceNameAqua`).
    Light,
    /// Match a dark editor surface (`NSAppearanceNameDarkAqua`).
    Dark,
}

impl EditorAppearance {
    pub(crate) const fn to_nsh_appearance(self) -> Appearance {
        match self {
            Self::System => Appearance::System,
            Self::Light => Appearance::Light,
            Self::Dark => Appearance::Dark,
        }
    }

    pub(crate) fn ns_appearance_override(self) -> Option<Retained<NSAppearance>> {
        let name = match self {
            Self::System => return None,
            // SAFETY: `NSAppearanceNameAqua` is an immutable AppKit constant.
            Self::Light => unsafe { NSAppearanceNameAqua },
            // SAFETY: `NSAppearanceNameDarkAqua` is an immutable AppKit constant.
            Self::Dark => unsafe { NSAppearanceNameDarkAqua },
        };
        NSAppearance::appearanceNamed(name)
    }
}

/// Linearized sRGB color sample used for Light/Dark luminance classification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RgbaColor {
    pub(crate) r: f64,
    pub(crate) g: f64,
    pub(crate) b: f64,
    pub(crate) a: f64,
}

impl RgbaColor {
    pub(crate) const fn new(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self { r, g, b, a }
    }

    /// Computes relative luminance (`0.0` black .. `1.0` white) using BT.709 weights.
    pub(crate) fn relative_luminance(self) -> f64 {
        0.2126 * srgb_channel_to_linear(self.r)
            + 0.7152 * srgb_channel_to_linear(self.g)
            + 0.0722 * srgb_channel_to_linear(self.b)
    }
}

fn srgb_channel_to_linear(value: f64) -> f64 {
    let clamped = value.clamp(0.0, 1.0);
    if clamped <= 0.040_45 {
        clamped / 12.92
    } else {
        ((clamped + 0.055) / 1.055).powf(2.4)
    }
}

/// Infers editor appearance from sampled AX background/foreground colors.
///
/// Background luminance takes priority; when absent or translucent, unambiguous
/// foreground text luminance is inverted (light text implies a dark editor).
pub(crate) fn appearance_from_colors(
    background: Option<RgbaColor>,
    foreground: Option<RgbaColor>,
) -> EditorAppearance {
    // Thresholds are in BT.709 linear sRGB luminance where perceptual mid-gray
    // (#808080) is ~0.214, dark surfaces sit <= 0.12, and light surfaces sit >= 0.45.
    if let Some(bg) = background.filter(|c| c.a >= 0.5) {
        let lum = bg.relative_luminance();
        if lum >= 0.45 {
            return EditorAppearance::Light;
        }
        if lum <= 0.12 {
            return EditorAppearance::Dark;
        }
    }
    if let Some(fg) = foreground.filter(|c| c.a >= 0.5) {
        let lum = fg.relative_luminance();
        if lum >= 0.50 {
            return EditorAppearance::Dark;
        }
        if lum <= 0.12 {
            return EditorAppearance::Light;
        }
    }
    EditorAppearance::System
}

/// Infers editor appearance from public per-app `NSUserDefaults` keys.
pub(crate) fn appearance_from_defaults(
    requires_aqua: Option<bool>,
    interface_style: Option<&str>,
) -> EditorAppearance {
    if requires_aqua == Some(true) {
        return EditorAppearance::Light;
    }
    match interface_style.map(str::trim) {
        Some(style) if style.eq_ignore_ascii_case("dark") => EditorAppearance::Dark,
        Some(style)
            if style.eq_ignore_ascii_case("light") || style.eq_ignore_ascii_case("aqua") =>
        {
            EditorAppearance::Light
        }
        _ => EditorAppearance::System,
    }
}

/// Resolves the active editor's appearance, preferring sampled AX colors over
/// per-app defaults and falling back to [`EditorAppearance::System`].
pub(crate) fn resolve_editor_appearance(
    background: Option<RgbaColor>,
    foreground: Option<RgbaColor>,
    requires_aqua: Option<bool>,
    interface_style: Option<&str>,
) -> EditorAppearance {
    let from_colors = appearance_from_colors(background, foreground);
    if from_colors != EditorAppearance::System {
        return from_colors;
    }
    appearance_from_defaults(requires_aqua, interface_style)
}

/// Detects the active text editor's Light/Dark appearance using public AX and
/// per-app `NSUserDefaults` signals only (no private APIs or Screen Recording).
pub(crate) fn detect_editor_appearance(
    field: Option<&AXUIElement>,
    bundle_id: Option<&str>,
    probe_utf16_offset: usize,
) -> EditorAppearance {
    let (bg, fg) = field
        .and_then(|el| sample_ax_text_colors(el, probe_utf16_offset))
        .unwrap_or((None, None));
    let (requires_aqua, interface_style) = bundle_id
        .and_then(read_bundle_appearance_defaults)
        .unwrap_or((None, None));
    resolve_editor_appearance(bg, fg, requires_aqua, interface_style.as_deref())
}

fn sample_ax_text_colors(
    element: &AXUIElement,
    probe_utf16_offset: usize,
) -> Option<(Option<RgbaColor>, Option<RgbaColor>)> {
    sample_ax_text_colors_at(element, probe_utf16_offset).or_else(|| {
        if probe_utf16_offset == 0 {
            None
        } else {
            sample_ax_text_colors_at(element, 0)
        }
    })
}

fn sample_ax_text_colors_at(
    element: &AXUIElement,
    utf16_offset: usize,
) -> Option<(Option<RgbaColor>, Option<RgbaColor>)> {
    let location = isize::try_from(utf16_offset).ok()?;
    let mut range = CFRange {
        location,
        length: 1,
    };
    // SAFETY: `range` is a live `CFRange` matching `AXValueType::CFRange`.
    let ax_range = unsafe { AXValue::new(AXValueType::CFRange, NonNull::from(&mut range).cast()) }?;
    let attr_str = copy_param(element, "AXAttributedStringForRange", &ax_range)
        .ok()?
        .downcast::<CFAttributedString>()
        .ok()?;
    if attr_str.length() <= 0 {
        return None;
    }
    let bg_key = CFString::from_str("AXBackgroundColor");
    let fg_key = CFString::from_str("AXForegroundColor");
    // SAFETY: `index` `0` is strictly `< attr_str.length()`, and `null_mut()` omits `effectiveRange`.
    let bg = unsafe { attr_str.attribute(0, Some(&bg_key), std::ptr::null_mut()) }
        .and_then(|v| rgba_from_cf_type(&v));
    // SAFETY: `index` `0` is strictly `< attr_str.length()`, and `null_mut()` omits `effectiveRange`.
    let fg = unsafe { attr_str.attribute(0, Some(&fg_key), std::ptr::null_mut()) }
        .and_then(|v| rgba_from_cf_type(&v));
    (bg.is_some() || fg.is_some()).then_some((bg, fg))
}

fn rgba_from_cf_type(value: &CFType) -> Option<RgbaColor> {
    let color = value.downcast_ref::<CGColor>()?;
    let count = CGColor::number_of_components(Some(color));
    let ptr = CGColor::components(Some(color));
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `CGColor::components` returns an array of `count` valid `CGFloat`s
    // borrowed from `color` for its lifetime.
    let components = unsafe { std::slice::from_raw_parts(ptr, count) };
    let alpha = CGColor::alpha(Some(color));
    match components {
        [gray, _] => Some(RgbaColor::new(*gray, *gray, *gray, alpha)),
        [r, g, b, _] => Some(RgbaColor::new(*r, *g, *b, alpha)),
        _ => None,
    }
}

fn read_bundle_appearance_defaults(bundle_id: &str) -> Option<(Option<bool>, Option<String>)> {
    let trimmed = bundle_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let suite = NSString::from_str(trimmed);
    let defaults = NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&suite))?;
    let aqua_key = NSString::from_str("NSRequiresAquaSystemAppearance");
    let style_key = NSString::from_str("AppleInterfaceStyle");
    let requires_aqua = defaults
        .objectForKey(&aqua_key)
        .map(|_| defaults.boolForKey(&aqua_key));
    let interface_style = defaults.stringForKey(&style_key).map(|s| s.to_string());
    Some((requires_aqua, interface_style))
}

/// Pure transition returned by [`FixPanelTriggerState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TriggerAction {
    None,
    /// Open or switch the suggestion popup for `(field_id, span_index)`.
    ShowSuggestion {
        field_id: u64,
        span_index: usize,
        /// `true` when triggered by right-click in `RightClick` mode so the host
        /// consumes the event without moving the editor caret.
        consume_event: bool,
    },
    /// Schedule a delayed auto-dismiss in `Hover` mode.
    ScheduleHoverDismiss,
    /// Cancel any pending delayed hover-dismiss timer.
    CancelHoverDismiss,
    /// Close the panel immediately.
    Dismiss,
}

/// Whether the pointer is currently inside or outside a tracked region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PointerPresence {
    Outside,
    Inside,
}

/// Reason a fix panel closed cleanly without auto-dismissing on pointer exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DismissCause {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "routed via FixPanel::on_dismiss")
    )]
    OutsideClick,
    Escape,
    CloseButton,
    Apply,
    Copy,
    Ignore,
}

/// Action dispatched from host keyboard navigation into [`FixPanelView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelKeyAction {
    Apply,
    Ignore,
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "mirrors fix_panel.trigger_action dismiss wire action"
        )
    )]
    Dismiss,
}

impl PanelKeyAction {
    pub(crate) const fn tag(self) -> &'static str {
        match self {
            Self::Apply => "apply",
            Self::Ignore => "ignore",
            Self::Dismiss => "dismiss",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelVisibility {
    Closed,
    FallbackOpen,
    SuggestionOpen { field_id: u64, span_index: usize },
    HotkeyOpen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoverDismissTimer {
    Idle,
    Pending,
}

/// Pure state machine governing `Hover` and `RightClick` trigger/dismissal modes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FixPanelTriggerState {
    mode: FixPanelTriggerMode,
    visibility: PanelVisibility,
    pointer_on_highlight: PointerPresence,
    pointer_on_panel: PointerPresence,
    hover_dismiss_timer: HoverDismissTimer,
}

impl Default for FixPanelTriggerState {
    fn default() -> Self {
        Self::new(FixPanelTriggerMode::default())
    }
}

impl FixPanelTriggerState {
    pub(crate) const fn new(mode: FixPanelTriggerMode) -> Self {
        Self {
            mode,
            visibility: PanelVisibility::Closed,
            pointer_on_highlight: PointerPresence::Outside,
            pointer_on_panel: PointerPresence::Outside,
            hover_dismiss_timer: HoverDismissTimer::Idle,
        }
    }

    pub(crate) const fn mode(&self) -> FixPanelTriggerMode {
        self.mode
    }

    pub(crate) fn set_mode(&mut self, next: FixPanelTriggerMode) -> TriggerAction {
        if self.mode == next {
            return TriggerAction::None;
        }
        self.mode = next;
        if next == FixPanelTriggerMode::RightClick
            && self.hover_dismiss_timer == HoverDismissTimer::Pending
        {
            self.hover_dismiss_timer = HoverDismissTimer::Idle;
            return TriggerAction::CancelHoverDismiss;
        }
        TriggerAction::None
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by unit tests"))]
    pub(crate) const fn is_open(&self) -> bool {
        !matches!(self.visibility, PanelVisibility::Closed)
    }

    /// Records that a non-underline fallback/review panel was shown (stays open on pointer exit).
    pub(crate) fn on_show_fallback(&mut self) -> TriggerAction {
        self.visibility = PanelVisibility::FallbackOpen;
        if self.hover_dismiss_timer == HoverDismissTimer::Pending {
            self.hover_dismiss_timer = HoverDismissTimer::Idle;
            TriggerAction::CancelHoverDismiss
        } else {
            TriggerAction::None
        }
    }

    /// Records that the panel was opened by the global hotkey (stays open on pointer exit
    /// and ignores hover transitions until explicitly dismissed).
    pub(crate) fn on_show_hotkey(&mut self) -> TriggerAction {
        self.visibility = PanelVisibility::HotkeyOpen;
        if self.hover_dismiss_timer == HoverDismissTimer::Pending {
            self.hover_dismiss_timer = HoverDismissTimer::Idle;
            TriggerAction::CancelHoverDismiss
        } else {
            TriggerAction::None
        }
    }

    /// Handles pointer hover changes on active-editor underline highlights.
    pub(crate) fn on_hover_highlight(&mut self, span: Option<(u64, usize)>) -> TriggerAction {
        self.pointer_on_highlight = if span.is_some() {
            PointerPresence::Inside
        } else {
            PointerPresence::Outside
        };
        if self.mode != FixPanelTriggerMode::Hover || self.visibility == PanelVisibility::HotkeyOpen
        {
            return TriggerAction::None;
        }
        if let Some((field_id, span_index)) = span {
            let was_same = self.visibility
                == PanelVisibility::SuggestionOpen {
                    field_id,
                    span_index,
                };
            self.hover_dismiss_timer = HoverDismissTimer::Idle;
            self.visibility = PanelVisibility::SuggestionOpen {
                field_id,
                span_index,
            };
            if was_same {
                TriggerAction::CancelHoverDismiss
            } else {
                TriggerAction::ShowSuggestion {
                    field_id,
                    span_index,
                    consume_event: false,
                }
            }
        } else {
            self.maybe_schedule_hover_dismiss()
        }
    }

    /// Handles a left click on an underline highlight.
    pub(crate) fn on_left_click_highlight(&mut self, span: (u64, usize)) -> TriggerAction {
        if self.mode != FixPanelTriggerMode::Hover || self.visibility == PanelVisibility::HotkeyOpen
        {
            return TriggerAction::None;
        }
        self.pointer_on_highlight = PointerPresence::Inside;
        self.hover_dismiss_timer = HoverDismissTimer::Idle;
        self.visibility = PanelVisibility::SuggestionOpen {
            field_id: span.0,
            span_index: span.1,
        };
        TriggerAction::ShowSuggestion {
            field_id: span.0,
            span_index: span.1,
            consume_event: false,
        }
    }

    /// Handles a right click on an underline highlight.
    pub(crate) fn on_right_click_highlight(&mut self, span: (u64, usize)) -> TriggerAction {
        if self.mode != FixPanelTriggerMode::RightClick {
            return TriggerAction::None;
        }
        self.hover_dismiss_timer = HoverDismissTimer::Idle;
        self.visibility = PanelVisibility::SuggestionOpen {
            field_id: span.0,
            span_index: span.1,
        };
        TriggerAction::ShowSuggestion {
            field_id: span.0,
            span_index: span.1,
            consume_event: true,
        }
    }

    /// Handles the pointer entering or leaving the fix panel frame.
    pub(crate) fn on_pointer_in_panel(&mut self, presence: PointerPresence) -> TriggerAction {
        if self.pointer_on_panel == presence {
            return TriggerAction::None;
        }
        self.pointer_on_panel = presence;
        if self.mode != FixPanelTriggerMode::Hover {
            return TriggerAction::None;
        }
        match presence {
            PointerPresence::Inside => {
                if self.hover_dismiss_timer == HoverDismissTimer::Pending {
                    self.hover_dismiss_timer = HoverDismissTimer::Idle;
                    TriggerAction::CancelHoverDismiss
                } else {
                    TriggerAction::None
                }
            }
            PointerPresence::Outside => self.maybe_schedule_hover_dismiss(),
        }
    }

    /// Fires when the hover-dismiss grace timer elapses.
    pub(crate) fn on_hover_dismiss_timeout(&mut self) -> TriggerAction {
        let should_dismiss = self.mode == FixPanelTriggerMode::Hover
            && matches!(self.visibility, PanelVisibility::SuggestionOpen { .. })
            && self.hover_dismiss_timer == HoverDismissTimer::Pending
            && self.pointer_on_highlight == PointerPresence::Outside
            && self.pointer_on_panel == PointerPresence::Outside;
        if should_dismiss {
            self.reset_closed();
            TriggerAction::Dismiss
        } else {
            self.hover_dismiss_timer = HoverDismissTimer::Idle;
            TriggerAction::None
        }
    }

    /// Handles any explicit dismissal cause (outside click, Escape, `[×]`, apply, copy, ignore).
    pub(crate) fn on_dismiss(&mut self, _cause: DismissCause) -> TriggerAction {
        if matches!(self.visibility, PanelVisibility::Closed) {
            self.hover_dismiss_timer = HoverDismissTimer::Idle;
            TriggerAction::None
        } else {
            self.reset_closed();
            TriggerAction::Dismiss
        }
    }

    fn maybe_schedule_hover_dismiss(&mut self) -> TriggerAction {
        let should_schedule = matches!(self.visibility, PanelVisibility::SuggestionOpen { .. })
            && self.pointer_on_highlight == PointerPresence::Outside
            && self.pointer_on_panel == PointerPresence::Outside;
        if should_schedule {
            self.hover_dismiss_timer = HoverDismissTimer::Pending;
            TriggerAction::ScheduleHoverDismiss
        } else {
            TriggerAction::None
        }
    }

    fn reset_closed(&mut self) {
        self.visibility = PanelVisibility::Closed;
        self.pointer_on_panel = PointerPresence::Outside;
        self.hover_dismiss_timer = HoverDismissTimer::Idle;
    }
}

/// Extracts the active suggestion from any non-fallback [`FixPanelPayload`].
pub(crate) fn extract_active_suggestion(
    payload: Option<&FixPanelPayload>,
) -> Option<SuggestionContent> {
    match payload? {
        FixPanelPayload::Suggestion(current) => Some(current.clone()),
        FixPanelPayload::DictionaryChoices(dict) => Some(dict.primary_suggestion()),
        FixPanelPayload::SuggestionVariants(group) => {
            group.variant_at(group.clamped_initial_index()).cloned()
        }
        FixPanelPayload::Loading(_) | FixPanelPayload::Fallback(_) => None,
    }
}

#[derive(Default)]
struct EventMonitors {
    local: Option<Retained<AnyObject>>,
    global_click: Option<Retained<AnyObject>>,
    global_key: Option<Retained<AnyObject>>,
    global_move: Option<Retained<AnyObject>>,
}

impl EventMonitors {
    fn take_all(&mut self) -> [Option<Retained<AnyObject>>; 4] {
        [
            self.local.take(),
            self.global_click.take(),
            self.global_key.take(),
            self.global_move.take(),
        ]
    }
}

fn remove_monitors(monitors: [Option<Retained<AnyObject>>; 4]) {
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
type PanelHoverCallback = Rc<dyn Fn(PointerPresence)>;

struct PanelState {
    mtm: MainThreadMarker,
    panel: Retained<NonActivatingPanel>,
    app_view: Rc<AppView>,
    monitors: RefCell<EventMonitors>,
    activity: RefCell<Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>>,
    payload: RefCell<Option<FixPanelPayload>>,
    target: RefCell<Option<PopupTarget>>,
    appearance: Cell<EditorAppearance>,
    pointer_inside: Cell<bool>,
    scroll_stepper: ScrollWheelStepper,
    on_apply: RefCell<Option<ApplyCallback>>,
    on_copy: RefCell<Option<CopyCallback>>,
    on_dismiss: RefCell<Vec<DismissCallback>>,
    on_ignore: RefCell<Option<ApplyCallback>>,
    on_panel_hover: RefCell<Option<PanelHoverCallback>>,
}

impl PanelState {
    fn begin_interactive_activity(&self) {
        if self.activity.borrow().is_some() {
            return;
        }
        let options = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep
            | NSActivityOptions::LatencyCritical;
        let reason = NSString::from_str("Slacker fix panel interaction");
        let token = NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &reason);
        *self.activity.borrow_mut() = Some(token);
    }

    fn end_interactive_activity(&self) {
        if let Some(token) = self.activity.borrow_mut().take() {
            // SAFETY: `token` was returned by `beginActivityWithOptions_reason` on the
            // shared `NSProcessInfo` instance and is ended exactly once.
            unsafe {
                NSProcessInfo::processInfo().endActivity(&token);
            }
        }
    }

    fn hide(&self) {
        let monitors = self.monitors.borrow_mut().take_all();
        remove_monitors(monitors);
        self.end_interactive_activity();
        *self.target.borrow_mut() = None;
        self.scroll_stepper.reset();
        if self.pointer_inside.replace(false)
            && let Some(cb) = self.on_panel_hover.borrow().clone()
        {
            cb(PointerPresence::Outside);
        }
        self.panel.orderOut(None);
    }

    fn is_point_in_panel(&self, x: f64, y: f64) -> bool {
        is_point_inside(Rect::from_ns_rect(self.panel.frame()), x, y)
    }

    fn update_pointer_hover(&self) {
        let loc = NSEvent::mouseLocation();
        let inside = self.is_point_in_panel(loc.x, loc.y);
        if self.pointer_inside.replace(inside) != inside
            && let Some(cb) = self.on_panel_hover.borrow().clone()
        {
            let presence = if inside {
                PointerPresence::Inside
            } else {
                PointerPresence::Outside
            };
            cb(presence);
        }
    }

    /// Returns the embedded `NshView` subview inside `AppView::view()`'s plain `NSView` container.
    fn nsh_root_view(&self) -> Option<Retained<NSView>> {
        self.app_view.view().subviews().firstObject()
    }

    /// Forwards global `MouseMoved` / `MouseExited` events into `AppView`'s `NshView`
    /// subview while Slacker is inactive so hover feedback bypasses `WindowServer`'s
    /// inactive-app `NSTrackingArea` coalescing and throttling.
    fn handle_global_mouse_moved(&self, event: &NSEvent) {
        let was_inside = self.pointer_inside.get();
        self.update_pointer_hover();
        let is_inside = self.pointer_inside.get();
        if !self.panel.isVisible() || NSApplication::sharedApplication(self.mtm).isActive() {
            return;
        }
        let Some(target_view) = self.nsh_root_view() else {
            return;
        };
        let frame = Rect::from_ns_rect(self.panel.frame());
        let loc = NSEvent::mouseLocation();
        let (lx, ly) = screen_to_panel_local(frame, loc.x, loc.y);
        let local = NSPoint::new(lx, ly);
        if is_inside {
            let panel_event =
                NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                    NSEventType::MouseMoved,
                    local,
                    event.modifierFlags(),
                    event.timestamp(),
                    self.panel.windowNumber(),
                    None,
                    0,
                    0,
                    0.0,
                );
            if let Some(panel_event) = panel_event {
                target_view.mouseMoved(&panel_event);
            }
        } else if was_inside {
            // SAFETY: `userData` is null and all other arguments are valid AppKit event fields.
            let exit_event = unsafe {
                NSEvent::enterExitEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_trackingNumber_userData(
                    NSEventType::MouseExited,
                    local,
                    event.modifierFlags(),
                    event.timestamp(),
                    self.panel.windowNumber(),
                    None,
                    0,
                    0,
                    std::ptr::null_mut(),
                )
            };
            if let Some(exit_event) = exit_event {
                target_view.mouseExited(&exit_event);
            }
        }
    }

    fn handle_apply(&self, payload_suggestion: Option<SuggestionContent>) {
        let suggestion = payload_suggestion
            .or_else(|| extract_active_suggestion(self.payload.borrow().as_ref()));
        self.hide();
        if let (Some(suggestion), Some(cb)) = (suggestion, self.on_apply.borrow().clone()) {
            cb(&suggestion);
        }
    }

    fn handle_ignore(&self, payload_suggestion: Option<SuggestionContent>) {
        let suggestion = payload_suggestion
            .or_else(|| extract_active_suggestion(self.payload.borrow().as_ref()));
        self.hide();
        if let (Some(suggestion), Some(cb)) = (suggestion, self.on_ignore.borrow().clone()) {
            cb(&suggestion);
        }
    }

    fn handle_copy(&self, text_override: Option<String>) {
        let text = text_override.or_else(|| match self.payload.borrow().as_ref() {
            Some(FixPanelPayload::Fallback(c)) => Some(c.suggested_text.clone()),
            Some(FixPanelPayload::Suggestion(s)) => Some(s.replacement.clone()),
            Some(FixPanelPayload::DictionaryChoices(d)) => Some(d.primary_suggestion().replacement),
            Some(FixPanelPayload::SuggestionVariants(g)) => g
                .variant_at(g.clamped_initial_index())
                .map(|s| s.replacement.clone()),
            Some(FixPanelPayload::Loading(_)) | None => None,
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

    /// Closes the panel without recording a soft-ignore signal.
    fn handle_dismiss(&self) {
        self.hide();
        let callbacks = self.on_dismiss.borrow().clone();
        for cb in callbacks {
            cb();
        }
    }

    /// Forwards scroll-wheel events over the visible panel in dictionary quick-pick mode
    /// into [`FIX_PANEL_EVENT_STEP_CHOICE`], returning `true` when the event was consumed.
    fn handle_scroll_wheel(&self, event: &NSEvent) -> bool {
        if !self.panel.isVisible() {
            return false;
        }
        let is_dictionary = self
            .payload
            .borrow()
            .as_ref()
            .is_some_and(FixPanelPayload::is_dictionary_choices);
        if !is_dictionary {
            return false;
        }
        let loc = NSEvent::mouseLocation();
        if !self.is_point_in_panel(loc.x, loc.y) {
            return false;
        }
        let raw_phase = event.phase();
        let phase = if raw_phase.intersects(NSEventPhase::Ended | NSEventPhase::Cancelled) {
            ScrollPhase::Ended
        } else if !event.momentumPhase().is_empty() {
            ScrollPhase::Momentum
        } else if raw_phase.contains(NSEventPhase::Began) {
            ScrollPhase::Began
        } else {
            ScrollPhase::Active
        };
        let kind = if event.hasPreciseScrollingDeltas() {
            ScrollInputKind::PreciseTrackpad
        } else {
            ScrollInputKind::DiscreteNotch
        };
        // AppKit's `scrollingDeltaY` is negative when scrolling down (next pill).
        let step = self.scroll_stepper.step(
            kind,
            -event.scrollingDeltaX(),
            -event.scrollingDeltaY(),
            phase,
        );
        if let Some(delta) = step {
            let _ = self
                .app_view
                .host()
                .send(FIX_PANEL_EVENT_STEP_CHOICE, json!({ "delta": delta }));
        }
        true
    }

    fn install_monitors(self: &Rc<Self>) {
        if self.monitors.borrow().local.is_some() {
            return;
        }

        let click_mask =
            NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
        let local_mask =
            click_mask | NSEventMask::KeyDown | NSEventMask::MouseMoved | NSEventMask::ScrollWheel;

        let weak_local = Rc::downgrade(self);
        let local_block = RcBlock::new(move |event_ptr: NonNull<NSEvent>| -> *mut NSEvent {
            // SAFETY: AppKit passes a valid `NSEvent` pointer for the duration of the callback.
            let event = unsafe { event_ptr.as_ref() };
            if let Some(state) = weak_local.upgrade() {
                match event.r#type() {
                    NSEventType::KeyDown if is_escape_key(event.keyCode()) => {
                        state.handle_dismiss();
                        return std::ptr::null_mut();
                    }
                    NSEventType::MouseMoved => {
                        state.update_pointer_hover();
                    }
                    NSEventType::ScrollWheel => {
                        if state.handle_scroll_wheel(event) {
                            return std::ptr::null_mut();
                        }
                    }
                    NSEventType::KeyDown => {}
                    _ => {
                        let loc = NSEvent::mouseLocation();
                        if !state.is_point_in_panel(loc.x, loc.y) {
                            state.handle_dismiss();
                        }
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

        let weak_move = Rc::downgrade(self);
        let move_block = RcBlock::new(move |event_ptr: NonNull<NSEvent>| {
            // SAFETY: AppKit passes a valid `NSEvent` pointer for the duration of the callback.
            let event = unsafe { event_ptr.as_ref() };
            if let Some(state) = weak_move.upgrade() {
                state.handle_global_mouse_moved(event);
            }
        });
        let global_move = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
            NSEventMask::MouseMoved,
            &move_block,
        );

        let mut monitors = self.monitors.borrow_mut();
        monitors.local = local;
        monitors.global_click = global_click;
        monitors.global_key = global_key;
        monitors.global_move = global_move;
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
    pub(crate) appearance: EditorAppearance,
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
        channel.handle(FIX_PANEL_POST_IGNORE, move |call| {
            let suggestion = SuggestionContent::from_json(call.data());
            DispatchQueue::main().exec_async(move || {
                with_panel_state(id, |state| state.handle_ignore(suggestion));
            });
        });

        app_view.load(fix_panel_root().into());
        panel.setContentView(Some(&app_view.view()));

        let state = Rc::new(PanelState {
            mtm,
            panel,
            app_view,
            monitors: RefCell::new(EventMonitors::default()),
            activity: RefCell::new(None),
            payload: RefCell::new(None),
            target: RefCell::new(None),
            appearance: Cell::new(EditorAppearance::System),
            pointer_inside: Cell::new(false),
            scroll_stepper: ScrollWheelStepper::default(),
            on_apply: RefCell::new(None),
            on_copy: RefCell::new(None),
            on_dismiss: RefCell::new(Vec::new()),
            on_ignore: RefCell::new(None),
            on_panel_hover: RefCell::new(None),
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

    /// Registers a callback run on the main thread after Dismiss, outside click, Escape,
    /// or target text/focus change hides the panel. Never records a soft-ignore signal.
    pub(crate) fn on_dismiss(&self, callback: impl Fn() + 'static) {
        self.state.on_dismiss.borrow_mut().push(Rc::new(callback));
    }

    /// Sets an optional callback run on the main thread after Ignore (`fix_panel.ignore`)
    /// hides the panel so the caller can hide the underline and record soft-ignore backoff.
    pub(crate) fn on_ignore(&self, callback: impl Fn(&SuggestionContent) + 'static) {
        *self.state.on_ignore.borrow_mut() = Some(Rc::new(callback));
    }

    /// Sets an optional callback invoked when the pointer enters or leaves the visible panel.
    pub(crate) fn on_panel_hover(&self, callback: impl Fn(PointerPresence) + 'static) {
        *self.state.on_panel_hover.borrow_mut() = Some(Rc::new(callback));
    }

    /// Applies an active-editor Light/Dark appearance override to this panel `NSPanel` only.
    ///
    /// Other Slacker windows and `NSApplication` remain on macOS system appearance.
    /// Passing [`EditorAppearance::System`] clears the override (`setAppearance(None)`).
    pub(crate) fn set_editor_appearance(&self, appearance: EditorAppearance) {
        self.state.appearance.set(appearance);
        let ns_override = appearance.ns_appearance_override();
        self.state.panel.setAppearance(ns_override.as_deref());
        self.state
            .app_view
            .set_appearance(appearance.to_nsh_appearance());
    }

    /// Shows or updates the floating panel in fallback mode anchored near `anchor`.
    ///
    /// Does not activate Slacker or steal key status from the target app.
    pub(crate) fn show(&self, anchor: Rect, content: FixPanelContent) {
        self.show_payload_inner(
            anchor,
            FixPanelPayload::Fallback(content),
            None,
            EditorAppearance::System,
        );
    }

    /// Shows or updates the floating panel in fallback mode using `appearance` on this panel only.
    pub(crate) fn show_with_appearance(
        &self,
        anchor: Rect,
        content: FixPanelContent,
        appearance: EditorAppearance,
    ) {
        self.show_payload_inner(anchor, FixPanelPayload::Fallback(content), None, appearance);
    }

    /// Shows or updates the floating panel in per-issue suggestion mode anchored near `anchor`.
    #[expect(dead_code, reason = "kept for non-target-bound suggestion callers")]
    pub(crate) fn show_suggestion(&self, anchor: Rect, suggestion: SuggestionContent) {
        self.show_payload_inner(
            anchor,
            FixPanelPayload::Suggestion(suggestion),
            None,
            EditorAppearance::System,
        );
    }

    /// Shows a target-bound suggestion, dictionary quick-pick, or AI rewrite payload using
    /// `appearance` on this panel only.
    pub(crate) fn show_payload_for_target(
        &self,
        anchor: Rect,
        payload: FixPanelPayload,
        target: PopupTarget,
        appearance: EditorAppearance,
    ) {
        self.show_payload_inner(anchor, payload, Some(target), appearance);
    }

    /// Shows or updates the floating panel with either a suggestion card or fallback payload.
    #[expect(dead_code, reason = "kept for generic payload callers")]
    pub(crate) fn show_payload(&self, anchor: Rect, payload: FixPanelPayload) {
        self.show_payload_inner(anchor, payload, None, EditorAppearance::System);
    }

    fn show_payload_inner(
        &self,
        anchor: Rect,
        payload: FixPanelPayload,
        target: Option<PopupTarget>,
        appearance: EditorAppearance,
    ) {
        self.set_editor_appearance(appearance);
        let (width, height) = estimate_payload_size(&payload);
        let screens = self.screen_visible_frames();
        let screen = select_screen_frame(anchor, &screens)
            .unwrap_or_else(|| Rect::new(0.0, 0.0, 1440.0, 900.0));
        let (frame, placement) = position_panel(anchor, (width, height), screen);
        let ui_placement = match placement {
            Placement::Below => PanelPlacement::Below,
            Placement::Above => PanelPlacement::Above,
        };

        let json = payload.to_json_with_placement(ui_placement);
        *self.state.payload.borrow_mut() = Some(payload);
        *self.state.target.borrow_mut() = target;
        self.state.scroll_stepper.reset();
        self.state.begin_interactive_activity();
        // Best effort: the engine channel only rejects after shutdown or >256 queued events.
        let _ = self.state.app_view.host().send(FIX_PANEL_EVENT_SHOW, json);

        self.state.panel.setFrame_display(frame.to_ns_rect(), true);
        self.state.panel.orderFrontRegardless();
        self.state.install_monitors();
        self.state.update_pointer_hover();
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

    /// Steps the active dictionary choice or rewrite variant from keyboard navigation.
    pub(crate) fn step_variant(&self, delta: i32) {
        let _ = self
            .state
            .app_view
            .host()
            .send(FIX_PANEL_EVENT_STEP_VARIANT, json!({ "delta": delta }));
    }

    /// Dispatches an apply/copy, ignore, or dismiss action from keyboard navigation.
    pub(crate) fn trigger_action(&self, action: PanelKeyAction) {
        let _ = self.state.app_view.host().send(
            FIX_PANEL_EVENT_TRIGGER_ACTION,
            json!({ "action": action.tag() }),
        );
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
            appearance: self.state.appearance.get(),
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
        ANCHOR_GAP, DismissCause, EditorAppearance, FixPanelTriggerState, PANEL_WIDTH, Placement,
        PointerPresence, PopupTarget, Rect, RgbaColor, SCREEN_MARGIN, ScrollInputKind, ScrollPhase,
        ScrollWheelStepper, TriggerAction, appearance_from_colors, appearance_from_defaults,
        copy_with_feedback, extract_active_suggestion, is_escape_key, is_point_inside,
        position_panel, resolve_editor_appearance, select_screen_frame,
        should_dismiss_for_target_change,
    };
    use crate::prefs::FixPanelTriggerMode;
    use nsh_platform_macos::Appearance;
    use slacker_ui::{
        DictionaryChoicesContent, FallbackReason, FixPanelContent, FixPanelPayload,
        SuggestionBadge, SuggestionContent, SuggestionVariantsContent,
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
    fn places_above_anchor_when_room_available() {
        let anchor = Rect::new(300.0, 500.0, 400.0, 60.0);
        let (frame, placement) = position_panel(anchor, (PANEL_WIDTH, 180.0), PRIMARY);

        assert_eq!(placement, Placement::Above, "expected panel above anchor");
        assert!(
            (frame.x - 300.0).abs() < f64::EPSILON,
            "expected left edge aligned with anchor"
        );
        assert!(
            (frame.y - (anchor.top() + ANCHOR_GAP)).abs() < f64::EPSILON,
            "expected panel bottom separated by ANCHOR_GAP above anchor top"
        );
    }

    #[test]
    fn flips_below_anchor_when_near_top_edge() {
        let anchor = Rect::new(300.0, 780.0, 400.0, 48.0);
        let (frame, placement) = position_panel(anchor, (PANEL_WIDTH, 180.0), PRIMARY);

        assert_eq!(placement, Placement::Below, "expected panel below anchor");
        assert!(
            (frame.top() - (anchor.y - ANCHOR_GAP)).abs() < f64::EPSILON,
            "expected panel top separated by ANCHOR_GAP below anchor bottom"
        );
    }

    #[test]
    fn stays_above_anchor_when_near_bottom_edge() {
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

    #[test]
    fn resolves_active_editor_appearance_and_falls_back_to_system() {
        let white = RgbaColor::new(1.0, 1.0, 1.0, 1.0);
        let dark_bg = RgbaColor::new(0.11, 0.11, 0.12, 1.0);
        let light_text = RgbaColor::new(0.95, 0.95, 0.97, 1.0);
        let dark_text = RgbaColor::new(0.08, 0.08, 0.09, 1.0);
        let mid_gray = RgbaColor::new(0.5, 0.5, 0.5, 1.0);
        let translucent = RgbaColor::new(0.0, 0.0, 0.0, 0.2);

        // Background color takes priority over foreground and defaults.
        assert_eq!(
            appearance_from_colors(Some(white), None),
            EditorAppearance::Light
        );
        assert_eq!(
            appearance_from_colors(Some(dark_bg), Some(dark_text)),
            EditorAppearance::Dark
        );
        // Translucent background falls through to foreground luminance inversion.
        assert_eq!(
            appearance_from_colors(Some(translucent), Some(light_text)),
            EditorAppearance::Dark
        );
        assert_eq!(
            appearance_from_colors(None, Some(dark_text)),
            EditorAppearance::Light
        );
        // Ambiguous colors return System so defaults or macOS system theme take over.
        assert_eq!(
            appearance_from_colors(Some(mid_gray), Some(mid_gray)),
            EditorAppearance::System
        );

        assert_eq!(
            appearance_from_defaults(Some(true), Some("Dark")),
            EditorAppearance::Light,
            "NSRequiresAquaSystemAppearance forces Light"
        );
        assert_eq!(
            appearance_from_defaults(Some(false), Some("Dark")),
            EditorAppearance::Dark
        );
        assert_eq!(
            appearance_from_defaults(None, Some("aqua")),
            EditorAppearance::Light
        );
        assert_eq!(
            appearance_from_defaults(None, None),
            EditorAppearance::System
        );

        // Colors override defaults; unknown falls back to System (`nil` override).
        assert_eq!(
            resolve_editor_appearance(Some(dark_bg), None, Some(true), Some("Light")),
            EditorAppearance::Dark
        );
        assert_eq!(
            resolve_editor_appearance(None, None, None, Some("Dark")),
            EditorAppearance::Dark
        );
        assert_eq!(
            resolve_editor_appearance(None, None, None, None),
            EditorAppearance::System
        );
        assert_eq!(
            EditorAppearance::System.to_nsh_appearance(),
            Appearance::System
        );
        assert_eq!(
            EditorAppearance::Light.to_nsh_appearance(),
            Appearance::Light
        );
        assert_eq!(EditorAppearance::Dark.to_nsh_appearance(), Appearance::Dark);
        assert!(
            EditorAppearance::System.ns_appearance_override().is_none(),
            "System fallback must clear NSAppearance override (nil)"
        );
    }

    #[test]
    fn trigger_state_hover_mode_dismisses_only_after_exiting_highlight_and_panel() {
        let mut state = FixPanelTriggerState::new(FixPanelTriggerMode::Hover);
        assert!(!state.is_open());

        assert_eq!(
            state.on_hover_highlight(Some((1, 0))),
            TriggerAction::ShowSuggestion {
                field_id: 1,
                span_index: 0,
                consume_event: false,
            }
        );
        assert!(state.is_open());

        // Right-click does nothing in Hover mode.
        assert_eq!(state.on_right_click_highlight((1, 0)), TriggerAction::None);

        // Leaving highlight while not on panel schedules hover dismiss.
        assert_eq!(
            state.on_hover_highlight(None),
            TriggerAction::ScheduleHoverDismiss
        );

        // Moving onto the panel cancels pending hover dismiss and keeps panel open.
        assert_eq!(
            state.on_pointer_in_panel(PointerPresence::Inside),
            TriggerAction::CancelHoverDismiss
        );
        assert_eq!(state.on_hover_dismiss_timeout(), TriggerAction::None);
        assert!(state.is_open());

        // Leaving the panel while off highlight schedules dismiss; timeout closes it.
        assert_eq!(
            state.on_pointer_in_panel(PointerPresence::Outside),
            TriggerAction::ScheduleHoverDismiss
        );
        assert_eq!(state.on_hover_dismiss_timeout(), TriggerAction::Dismiss);
        assert!(!state.is_open());

        // Fallback panel stays open on pointer exit even in Hover mode.
        assert_eq!(state.on_show_fallback(), TriggerAction::None);
        assert_eq!(state.on_hover_highlight(None), TriggerAction::None);
        assert_eq!(
            state.on_pointer_in_panel(PointerPresence::Outside),
            TriggerAction::None
        );
        assert!(state.is_open());
        assert_eq!(state.on_dismiss(DismissCause::Copy), TriggerAction::Dismiss);
        assert!(!state.is_open());
    }

    #[test]
    fn trigger_state_right_click_mode_stays_open_on_pointer_exit_and_dismisses_explicitly() {
        let mut state = FixPanelTriggerState::new(FixPanelTriggerMode::RightClick);

        // Hover and left click do not open the popup in RightClick mode.
        assert_eq!(state.on_hover_highlight(Some((2, 1))), TriggerAction::None);
        assert_eq!(state.on_left_click_highlight((2, 1)), TriggerAction::None);
        assert!(!state.is_open());

        // Right click opens the popup and signals event consumption (caret does not move).
        assert_eq!(
            state.on_right_click_highlight((2, 1)),
            TriggerAction::ShowSuggestion {
                field_id: 2,
                span_index: 1,
                consume_event: true,
            }
        );
        assert!(state.is_open());

        // Pointer exit never dismisses in RightClick mode.
        assert_eq!(state.on_hover_highlight(None), TriggerAction::None);
        assert_eq!(
            state.on_pointer_in_panel(PointerPresence::Inside),
            TriggerAction::None
        );
        assert_eq!(
            state.on_pointer_in_panel(PointerPresence::Outside),
            TriggerAction::None
        );
        assert_eq!(state.on_hover_dismiss_timeout(), TriggerAction::None);
        assert!(state.is_open());

        // Explicit dismissal actions close cleanly.
        for cause in [
            DismissCause::OutsideClick,
            DismissCause::Escape,
            DismissCause::CloseButton,
            DismissCause::Apply,
            DismissCause::Copy,
            DismissCause::Ignore,
        ] {
            let _ = state.on_right_click_highlight((2, 1));
            assert_eq!(state.on_dismiss(cause), TriggerAction::Dismiss);
            assert!(!state.is_open());
        }
    }

    #[test]
    fn extracts_active_suggestion_across_all_payload_modes() {
        let base = SuggestionContent {
            paragraph_index: 0,
            span_index: 2,
            start_utf16: 4,
            end_utf16: 7,
            original: String::from("teh"),
            replacement: String::from("the"),
            explanation: SuggestionContent::default_explanation("teh", "the"),
            detail: None,
        };
        let second = SuggestionContent {
            replacement: String::from("ten"),
            ..base.clone()
        };

        assert_eq!(
            extract_active_suggestion(Some(&FixPanelPayload::Suggestion(base.clone()))),
            Some(base.clone())
        );

        let dict = DictionaryChoicesContent {
            paragraph_index: 0,
            span_index: 2,
            start_utf16: 4,
            end_utf16: 7,
            original: String::from("teh"),
            choices: vec![String::from("the"), String::from("ten")],
            explanation: DictionaryChoicesContent::default_explanation("teh"),
            detail: None,
        };
        assert_eq!(
            extract_active_suggestion(Some(&FixPanelPayload::DictionaryChoices(dict.clone()))),
            Some(dict.primary_suggestion())
        );

        let variants = SuggestionVariantsContent {
            badge: SuggestionBadge::AiRewrite,
            initial_index: 1,
            variants: vec![base, second.clone()],
        };
        assert_eq!(
            extract_active_suggestion(Some(&FixPanelPayload::SuggestionVariants(variants))),
            Some(second)
        );

        assert_eq!(
            extract_active_suggestion(Some(&FixPanelPayload::Fallback(FixPanelContent {
                reason: FallbackReason::StaleText,
                suggested_text: String::from("the"),
                detail: None,
            }))),
            None
        );
    }

    #[test]
    fn scroll_wheel_stepper_handles_notches_trackpad_threshold_and_momentum() {
        use ScrollInputKind::{DiscreteNotch, PreciseTrackpad};
        use ScrollPhase::{Active, Began, Ended, Momentum};

        let stepper = ScrollWheelStepper::default();

        // Discrete mouse wheel notches step immediately (one notch = one step).
        assert_eq!(stepper.step(DiscreteNotch, 0.0, 1.0, Active), Some(1));
        assert_eq!(stepper.step(DiscreteNotch, 0.0, -1.0, Active), Some(-1));
        assert_eq!(stepper.step(DiscreteNotch, 0.0, 0.0, Active), None);
        assert_eq!(stepper.step(DiscreteNotch, 0.0, f64::NAN, Active), None);

        // Precise trackpad deltas accumulate across small events until threshold.
        assert_eq!(stepper.step(PreciseTrackpad, 0.0, 8.0, Began), None);
        assert_eq!(stepper.step(PreciseTrackpad, 0.0, 8.0, Active), None);
        assert_eq!(stepper.step(PreciseTrackpad, 0.0, 4.0, Active), Some(1));

        // Momentum phase is ignored so inertia does not overshoot pills.
        assert_eq!(stepper.step(PreciseTrackpad, 0.0, 30.0, Momentum), None);

        // Gesture end clears accumulated remainder.
        assert_eq!(stepper.step(PreciseTrackpad, 0.0, 12.0, Active), None);
        assert_eq!(stepper.step(PreciseTrackpad, 0.0, 0.0, Ended), None);
        assert_eq!(stepper.step(PreciseTrackpad, 0.0, 10.0, Active), None);

        // Horizontal scroll works when dominant.
        assert_eq!(stepper.step(PreciseTrackpad, -20.0, 0.0, Began), Some(-1));
    }

    #[test]
    fn trigger_state_hotkey_mode_stays_open_and_ignores_hover() {
        let mut state = FixPanelTriggerState::new(FixPanelTriggerMode::Hover);
        assert_eq!(state.on_show_hotkey(), TriggerAction::None);
        assert!(state.is_open());

        assert_eq!(state.on_hover_highlight(Some((1, 0))), TriggerAction::None);
        assert_eq!(state.on_hover_highlight(None), TriggerAction::None);
        assert_eq!(state.on_left_click_highlight((1, 0)), TriggerAction::None);
        assert_eq!(
            state.on_pointer_in_panel(PointerPresence::Outside),
            TriggerAction::None
        );
        assert_eq!(state.on_hover_dismiss_timeout(), TriggerAction::None);
        assert!(state.is_open());

        assert_eq!(
            state.on_dismiss(DismissCause::Escape),
            TriggerAction::Dismiss
        );
        assert!(!state.is_open());
    }

    #[test]
    fn panel_key_action_tags_match_wire_protocol() {
        assert_eq!(super::PanelKeyAction::Apply.tag(), "apply");
        assert_eq!(super::PanelKeyAction::Ignore.tag(), "ignore");
        assert_eq!(super::PanelKeyAction::Dismiss.tag(), "dismiss");
    }

    #[test]
    fn screen_to_panel_local_translates_origin() {
        let frame = Rect::new(220.0, 410.0, 320.0, 120.0);
        assert_eq!(
            super::screen_to_panel_local(frame, 220.0, 410.0),
            (0.0, 0.0)
        );
        assert_eq!(
            super::screen_to_panel_local(frame, 250.5, 445.25),
            (30.5, 35.25)
        );
        assert_eq!(
            super::screen_to_panel_local(frame, 210.0, 400.0),
            (-10.0, -10.0)
        );
    }
}
