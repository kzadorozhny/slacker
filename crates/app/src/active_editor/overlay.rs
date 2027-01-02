//! Transparent, click-through, non-activating underline overlay (`NSPanel`).
//!
//! Draws only issue underlines positioned below each resolved span rect inside
//! the target field's clipped visible frame (ADR 0009). Explicitly renders no
//! floating field button, badge, background card, or hit-testable chrome.

use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::c_void,
    ptr::{self, NonNull},
    rc::{Rc, Weak},
    sync::atomic::{AtomicUsize, Ordering},
};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObjectProtocol},
};
use objc2_app_kit::{
    NSBackingStoreType, NSBezierPath, NSColor, NSEvent, NSEventMask, NSPanel,
    NSPopUpMenuWindowLevel, NSResponder, NSScreen, NSView, NSWindow, NSWindowCollectionBehavior,
    NSWindowStyleMask,
};
use objc2_application_services::AXUIElement;
use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventMask, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType,
};
use objc2_foundation::{NSObject, NSPoint, NSRect, NSSize};
use slacker_ui::{
    HighlightsAvailability, OverlayRect, UNDERLINE_CORNER_RADIUS, UNDERLINE_HEIGHT,
    UnderlineCategory, UnderlineSegment, UnderlineSpanKind,
};

use crate::active_editor::engine::{DraftKind, SuggestionSnapshot, SuggestionSpan};
use crate::active_editor::hit_test::{HitTestEvent, HitTestState, UnderlineHit, hit_test_segments};
use crate::ax::{
    AppInstance, BoundsOffsetMode, BoundsStrategy, RangeSpan, Rect, ResolvedSpanBounds,
    SpanBoundsResult, SpanKind, primary_screen_height, resolve_span_bounds,
};
use crate::prefs::FixPanelTriggerMode;

/// Window level sitting just beneath popups (`NSPopUpMenuWindowLevel`) while staying
/// above normal and full-screen target windows.
const OVERLAY_WINDOW_LEVEL: isize = NSPopUpMenuWindowLevel - 1;

pub(crate) const fn to_overlay_rect(rect: Rect) -> OverlayRect {
    OverlayRect::new(rect.x, rect.y, rect.width, rect.height)
}

pub(crate) const fn from_overlay_rect(rect: OverlayRect) -> Rect {
    Rect {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
    }
}

pub(crate) const fn to_underline_span_kind(kind: SpanKind) -> UnderlineSpanKind {
    match kind {
        SpanKind::Range => UnderlineSpanKind::Range,
        SpanKind::Insertion => UnderlineSpanKind::Insertion,
    }
}

pub(crate) const fn from_underline_span_kind(kind: UnderlineSpanKind) -> SpanKind {
    match kind {
        UnderlineSpanKind::Range => SpanKind::Range,
        UnderlineSpanKind::Insertion => SpanKind::Insertion,
    }
}

/// Pure state transition emitted by [`OverlayState`] for the `AppKit` panel.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum OverlayAction {
    Show {
        frame: Rect,
        segments: Vec<UnderlineSegment>,
    },
    Hide,
    NoChange,
}

#[derive(Clone, Debug)]
struct ActiveOverlay {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "used by OverlayState::on_app_switched tests")
    )]
    app: AppInstance,
    field_id: u64,
    checked_text: String,
    visible_frame: Rect,
    suggestions: Vec<SuggestionSpan>,
    segments: Vec<UnderlineSegment>,
    overlay_frame: Option<Rect>,
}

/// Pure, testable lifecycle state machine for active-editor underlines.
#[derive(Clone, Debug, Default)]
pub(crate) struct OverlayState {
    active: Option<ActiveOverlay>,
}

/// Result of incrementally updating active overlay state after a text change.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TextChangeOutcome {
    pub(crate) action: OverlayAction,
    pub(crate) needs_reposition: bool,
}

/// Result of shifting existing suggestion spans across a single contiguous UTF-16 edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AdjustedSuggestions {
    pub(crate) suggestions: Vec<SuggestionSpan>,
    pub(crate) index_map: Vec<Option<usize>>,
    pub(crate) shifted_any: bool,
}

const fn is_high_surrogate(unit: u16) -> bool {
    matches!(unit, 0xD800..=0xDBFF)
}

const fn is_low_surrogate(unit: u16) -> bool {
    matches!(unit, 0xDC00..=0xDFFF)
}

const fn is_utf16_whitespace(unit: u16) -> bool {
    matches!(
        unit,
        0x0020 | 0x0009 | 0x000A | 0x000D | 0x00A0 | 0x2028 | 0x2029
    )
}

fn minimal_utf16_edit(old_units: &[u16], new_units: &[u16]) -> Option<(usize, usize, usize)> {
    let mut prefix = 0;
    while let (Some(&old_u), Some(&new_u)) = (old_units.get(prefix), new_units.get(prefix))
        && old_u == new_u
    {
        prefix += 1;
    }
    if prefix > 0
        && old_units
            .get(prefix - 1)
            .copied()
            .is_some_and(is_high_surrogate)
    {
        prefix -= 1;
    }
    if prefix == old_units.len() && prefix == new_units.len() {
        return None;
    }

    let max_suffix = old_units.len().min(new_units.len()).saturating_sub(prefix);
    let mut suffix = 0;
    while suffix < max_suffix {
        let old_idx = old_units.len() - 1 - suffix;
        let new_idx = new_units.len() - 1 - suffix;
        if old_units.get(old_idx) == new_units.get(new_idx) {
            suffix += 1;
        } else {
            break;
        }
    }
    if suffix > 0
        && old_units
            .get(old_units.len() - suffix)
            .copied()
            .is_some_and(is_low_surrogate)
    {
        suffix -= 1;
    }

    Some((prefix, old_units.len() - suffix, new_units.len() - suffix))
}

/// Keeps untouched suggestions before and after a single contiguous UTF-16 edit,
/// shifting trailing offsets and paragraph indices while dropping touched spans.
///
/// Returns `None` when `old_text` and `live_text` are identical in UTF-16.
pub(crate) fn adjust_suggestions_for_text_edit(
    suggestions: &[SuggestionSpan],
    old_text: &str,
    live_text: &str,
) -> Option<AdjustedSuggestions> {
    let old_units: Vec<u16> = old_text.encode_utf16().collect();
    let new_units: Vec<u16> = live_text.encode_utf16().collect();
    let (edit_start, old_edit_end, new_edit_end) = minimal_utf16_edit(&old_units, &new_units)?;

    let old_slice = old_units.get(edit_start..old_edit_end).unwrap_or_default();
    let new_slice = new_units.get(edit_start..new_edit_end).unwrap_or_default();
    let inserted_starts_ws = new_slice.first().copied().is_some_and(is_utf16_whitespace);
    let edit_ends_ws = new_slice.last().copied().is_some_and(is_utf16_whitespace)
        || (new_slice.is_empty() && old_slice.last().copied().is_some_and(is_utf16_whitespace));
    let old_newlines = old_slice.iter().filter(|&&unit| unit == 0x000A).count();
    let new_newlines = new_slice.iter().filter(|&&unit| unit == 0x000A).count();

    let mut adjusted = Vec::with_capacity(suggestions.len());
    let mut index_map = Vec::with_capacity(suggestions.len());
    let mut shifted_any = false;

    for span in suggestions {
        let strictly_before = span.end_utf16 < edit_start
            || (span.end_utf16 == edit_start && old_edit_end == edit_start && inserted_starts_ws);
        let strictly_after =
            span.start_utf16 > old_edit_end || (span.start_utf16 == old_edit_end && edit_ends_ws);

        if strictly_before {
            index_map.push(Some(adjusted.len()));
            adjusted.push(span.clone());
        } else if strictly_after {
            let shifted_start = span
                .start_utf16
                .checked_sub(old_edit_end)
                .and_then(|v| v.checked_add(new_edit_end));
            let shifted_end = span
                .end_utf16
                .checked_sub(old_edit_end)
                .and_then(|v| v.checked_add(new_edit_end));
            if let (Some(start_utf16), Some(end_utf16)) = (shifted_start, shifted_end) {
                let mut shifted = span.clone();
                shifted.start_utf16 = start_utf16;
                shifted.end_utf16 = end_utf16;
                shifted.paragraph_index = span
                    .paragraph_index
                    .saturating_sub(old_newlines)
                    .saturating_add(new_newlines);
                index_map.push(Some(adjusted.len()));
                adjusted.push(shifted);
                shifted_any = true;
            } else {
                index_map.push(None);
            }
        } else {
            index_map.push(None);
        }
    }

    Some(AdjustedSuggestions {
        suggestions: adjusted,
        index_map,
        shifted_any,
    })
}

impl OverlayState {
    pub(crate) fn new() -> Self {
        Self { active: None }
    }

    pub(crate) fn active_segments(&self) -> &[UnderlineSegment] {
        self.active
            .as_ref()
            .map_or(&[], |overlay| overlay.segments.as_slice())
    }

    pub(crate) fn active_suggestions(&self) -> &[SuggestionSpan] {
        self.active
            .as_ref()
            .map_or(&[], |overlay| overlay.suggestions.as_slice())
    }

    pub(crate) fn active_field_id(&self) -> Option<u64> {
        self.active.as_ref().map(|overlay| overlay.field_id)
    }

    pub(crate) fn active_checked_text(&self) -> Option<&str> {
        self.active
            .as_ref()
            .map(|overlay| overlay.checked_text.as_str())
    }

    pub(crate) fn active_visible_frame(&self) -> Option<Rect> {
        self.active.as_ref().map(|overlay| overlay.visible_frame)
    }

    pub(crate) fn active_suggestion_for(&self, span_index: usize) -> Option<&SuggestionSpan> {
        self.active_suggestions().get(span_index)
    }

    /// Hit-tests `AppKit` screen point `(x, y)` against currently visible underline segments.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "used by unit tests; global monitors call HitTestState directly"
        )
    )]
    pub(crate) fn hit_test(&self, x: f64, y: f64) -> Option<UnderlineHit> {
        let active = self.active.as_ref()?;
        if active.segments.is_empty() {
            return None;
        }
        hit_test_segments(
            &active.segments,
            active.visible_frame,
            active.field_id,
            x,
            y,
        )
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|overlay| !overlay.segments.is_empty())
    }

    /// Applies resolved bounds for a new [`SuggestionSnapshot`]. Hides immediately if
    /// bounds are unavailable or clipped away; keeps metadata when all spans are simply
    /// scrolled offscreen so scrolling back restores underlines without re-checking.
    pub(crate) fn apply_suggestions(
        &mut self,
        snapshot: &SuggestionSnapshot,
        bounds: &SpanBoundsResult,
    ) -> OverlayAction {
        let SpanBoundsResult::Resolved {
            visible_frame,
            spans,
            ..
        } = bounds
        else {
            return self.clear();
        };

        let segments = build_underline_segments(spans, &snapshot.suggestions, *visible_frame);
        let overlay_frame = compute_overlay_frame(*visible_frame, &segments);
        let was_visible = self.is_visible();

        self.active = Some(ActiveOverlay {
            app: snapshot.app.clone(),
            field_id: snapshot.field_id,
            checked_text: snapshot.checked_text.clone(),
            visible_frame: *visible_frame,
            suggestions: snapshot.suggestions.clone(),
            segments: segments.clone(),
            overlay_frame,
        });
        match overlay_frame {
            Some(frame) => OverlayAction::Show { frame, segments },
            None if was_visible => OverlayAction::Hide,
            None => OverlayAction::NoChange,
        }
    }

    /// Repositions active underlines after window move, scroll, or resize.
    pub(crate) fn reposition(&mut self, field_id: u64, bounds: &SpanBoundsResult) -> OverlayAction {
        let Some(current) = self.active.as_mut() else {
            return OverlayAction::NoChange;
        };
        if current.field_id != field_id {
            return OverlayAction::NoChange;
        }
        let SpanBoundsResult::Resolved {
            visible_frame,
            spans,
            ..
        } = bounds
        else {
            return self.clear();
        };

        let segments = build_underline_segments(spans, &current.suggestions, *visible_frame);
        let overlay_frame = compute_overlay_frame(*visible_frame, &segments);
        let was_visible = !current.segments.is_empty();

        if current.visible_frame == *visible_frame
            && current.overlay_frame == overlay_frame
            && current.segments == segments
        {
            return OverlayAction::NoChange;
        }

        current.visible_frame = *visible_frame;
        current.overlay_frame = overlay_frame;
        current.segments.clone_from(&segments);
        match overlay_frame {
            Some(frame) => OverlayAction::Show { frame, segments },
            None if was_visible => OverlayAction::Hide,
            None => OverlayAction::NoChange,
        }
    }

    /// Drops underlines touched by a text change while preserving untouched spans before
    /// the edit and shifting offsets for untouched spans after the edit.
    pub(crate) fn on_text_changed(&mut self, field_id: u64, live_text: &str) -> TextChangeOutcome {
        let Some(overlay) = self.active.as_mut() else {
            return TextChangeOutcome {
                action: OverlayAction::NoChange,
                needs_reposition: false,
            };
        };
        if overlay.field_id != field_id {
            return TextChangeOutcome {
                action: OverlayAction::NoChange,
                needs_reposition: false,
            };
        }
        let Some(adjusted) = adjust_suggestions_for_text_edit(
            &overlay.suggestions,
            &overlay.checked_text,
            live_text,
        ) else {
            return TextChangeOutcome {
                action: OverlayAction::NoChange,
                needs_reposition: false,
            };
        };
        if adjusted.suggestions.is_empty() {
            return TextChangeOutcome {
                action: self.clear(),
                needs_reposition: false,
            };
        }

        let was_visible = !overlay.segments.is_empty();
        let mut kept_segments = Vec::with_capacity(overlay.segments.len());
        for segment in &overlay.segments {
            if let Some(Some(new_idx)) = adjusted.index_map.get(segment.span_index).copied() {
                let mut remapped = segment.clone();
                remapped.span_index = new_idx;
                kept_segments.push(remapped);
            }
        }

        live_text.clone_into(&mut overlay.checked_text);
        overlay.suggestions = adjusted.suggestions;
        let new_frame = compute_overlay_frame(overlay.visible_frame, &kept_segments);

        if adjusted.shifted_any {
            overlay.segments = kept_segments;
            overlay.overlay_frame = new_frame;
            let action = if overlay.segments.is_empty() && was_visible {
                OverlayAction::Hide
            } else {
                OverlayAction::NoChange
            };
            return TextChangeOutcome {
                action,
                needs_reposition: true,
            };
        }

        if kept_segments.is_empty() {
            return TextChangeOutcome {
                action: self.clear(),
                needs_reposition: false,
            };
        }
        if overlay.segments == kept_segments && overlay.overlay_frame == new_frame {
            return TextChangeOutcome {
                action: OverlayAction::NoChange,
                needs_reposition: false,
            };
        }

        overlay.segments = kept_segments;
        overlay.overlay_frame = new_frame;
        let action = match new_frame {
            Some(frame) => OverlayAction::Show {
                frame,
                segments: overlay.segments.clone(),
            },
            None => OverlayAction::Hide,
        };
        TextChangeOutcome {
            action,
            needs_reposition: false,
        }
    }

    /// Clears underlines immediately if the active app changes.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "used by unit tests; coordinator clears via focus change"
        )
    )]
    pub(crate) fn on_app_switched(&mut self, app: &AppInstance) -> OverlayAction {
        let should_clear = self
            .active
            .as_ref()
            .is_some_and(|overlay| &overlay.app != app);
        if should_clear {
            self.clear()
        } else {
            OverlayAction::NoChange
        }
    }

    /// Clears active underlines immediately on focus loss, clear, or failure.
    pub(crate) fn clear(&mut self) -> OverlayAction {
        if self.active.take().is_some() {
            OverlayAction::Hide
        } else {
            OverlayAction::NoChange
        }
    }
}

/// Converts [`ResolvedSpanBounds`] into clipped underline draw segments.
pub(crate) fn build_underline_segments(
    spans: &[ResolvedSpanBounds],
    suggestions: &[SuggestionSpan],
    visible_frame: Rect,
) -> Vec<UnderlineSegment> {
    let mut segments = Vec::new();
    for span in spans {
        let category = suggestions
            .get(span.span_index)
            .map_or(UnderlineCategory::Spelling, |s| s.category);
        for &screen_rect in &span.rects {
            if let Some(draw_rect) = compute_underline_rect(screen_rect, visible_frame) {
                segments.push(UnderlineSegment {
                    span_index: span.span_index,
                    screen_rect: to_overlay_rect(screen_rect),
                    draw_rect: to_overlay_rect(draw_rect),
                    kind: to_underline_span_kind(span.kind),
                    category,
                });
            }
        }
    }
    segments
}

/// Places an underline bar along the bottom edge of `span_rect`, strictly clamped
/// inside `visible_frame` in `AppKit` bottom-left coordinates.
pub(crate) fn compute_underline_rect(span_rect: Rect, visible_frame: Rect) -> Option<Rect> {
    let max_y = visible_frame.top() - UNDERLINE_HEIGHT;
    if max_y < visible_frame.y {
        return None;
    }
    let y = span_rect.y.clamp(visible_frame.y, max_y);
    let candidate = Rect {
        x: span_rect.x,
        y,
        width: span_rect.width,
        height: UNDERLINE_HEIGHT,
    };
    candidate.intersect(visible_frame)
}

/// Computes the tightest overlay panel frame containing every underline segment,
/// clipped to `visible_frame`. Returns `None` when there are no segments to draw.
pub(crate) fn compute_overlay_frame(
    visible_frame: Rect,
    segments: &[UnderlineSegment],
) -> Option<Rect> {
    let mut iter = segments.iter();
    let first = from_overlay_rect(iter.next()?.draw_rect);
    let bounds = iter.fold(first, |acc, seg| {
        acc.union(from_overlay_rect(seg.draw_rect))
    });
    bounds.intersect(visible_frame)
}

/// Converts an `AppKit` screen-space rect into panel-local coordinates.
pub(crate) fn to_panel_local_rect(screen_rect: Rect, panel_frame: Rect) -> NSRect {
    NSRect::new(
        NSPoint::new(screen_rect.x - panel_frame.x, screen_rect.y - panel_frame.y),
        NSSize::new(screen_rect.width, screen_rect.height),
    )
}

/// Chooses the `AXBoundsForRange` offset mapping mode for a checked draft snapshot.
pub(crate) fn offset_mode_for_snapshot(
    kind: DraftKind,
    bundle_id: &str,
    checked_text: &str,
) -> BoundsOffsetMode {
    if kind == DraftKind::Plain && bundle_id == "com.tinyspeck.slackmacgap" {
        let paragraph_lengths = checked_text
            .split('\n')
            .map(|p| p.encode_utf16().count())
            .collect();
        BoundsOffsetMode::SlackEditor { paragraph_lengths }
    } else {
        BoundsOffsetMode::Utf16
    }
}

/// Converts `SuggestionSpan`s into UI-independent `ax::RangeSpan`s.
pub(crate) fn suggestion_range_spans(suggestions: &[SuggestionSpan]) -> Vec<RangeSpan> {
    suggestions
        .iter()
        .map(|span| RangeSpan {
            start_utf16: span.start_utf16,
            end_utf16: span.end_utf16,
        })
        .collect()
}

define_class!(
    /// Borderless, click-through, non-activating `NSPanel` for live underlines.
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SlackerUnderlinePanel"]
    struct UnderlinePanelWindow;

    unsafe impl NSObjectProtocol for UnderlinePanelWindow {}

    impl UnderlinePanelWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            false
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            false
        }

        /// Preserve screen-aligned underline coordinates across displays without AppKit clamping.
        #[unsafe(method(constrainFrameRect:toScreen:))]
        fn constrain_frame_rect(&self, frame: NSRect, _screen: Option<&NSScreen>) -> NSRect {
            frame
        }
    }
);

#[derive(Default)]
struct UnderlineViewIvars {
    draw_rects: RefCell<Vec<(NSRect, UnderlineCategory)>>,
}

define_class!(
    /// Transparent `NSView` that paints only underline bars (no buttons or badges).
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SlackerUnderlineView"]
    #[ivars = UnderlineViewIvars]
    struct UnderlineView;

    unsafe impl NSObjectProtocol for UnderlineView {}

    impl UnderlineView {
        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            false
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            let rects = self.ivars().draw_rects.borrow();
            if rects.is_empty() {
                return;
            }
            for &(rect, category) in rects.iter() {
                let (r, g, b, a) = category.rgba();
                let color = NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, a);
                color.setFill();
                let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                    rect,
                    UNDERLINE_CORNER_RADIUS,
                    UNDERLINE_CORNER_RADIUS,
                );
                path.fill();
            }
        }
    }
);

impl UnderlineView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(UnderlineViewIvars::default());
        // SAFETY: `NSView`'s designated initializer `initWithFrame:` is valid on the main thread.
        unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] }
    }

    fn set_draw_rects(&self, rects: Vec<(NSRect, UnderlineCategory)>) {
        *self.ivars().draw_rects.borrow_mut() = rects;
        self.setNeedsDisplay(true);
    }
}

type HoverCallback = Rc<dyn Fn(Option<UnderlineHit>)>;
type ClickCallback = Rc<dyn Fn(UnderlineHit)>;

static NEXT_TAP_ID: AtomicUsize = AtomicUsize::new(1);

thread_local! {
    /// Main-thread registry so CoreGraphics `CGEventTap` C callbacks can reach
    /// active underline hit-test state without raw pointer aliasing or `Send`.
    static TAP_REGISTRY: RefCell<HashMap<usize, Weak<RefCell<HitContextInner>>>> =
        RefCell::new(HashMap::new());
}

struct RightClickTap {
    id: usize,
    port: CFRetained<CFMachPort>,
    source: CFRetained<CFRunLoopSource>,
}

impl Drop for RightClickTap {
    fn drop(&mut self) {
        TAP_REGISTRY.with_borrow_mut(|registry| {
            registry.remove(&self.id);
        });
        if let Some(run_loop) = CFRunLoop::main() {
            // SAFETY: `kCFRunLoopCommonModes` is an immutable CoreFoundation constant.
            let mode = unsafe { kCFRunLoopCommonModes };
            run_loop.remove_source(Some(&self.source), mode);
        }
        self.port.invalidate();
    }
}

#[derive(Default)]
struct HitContextInner {
    field_id: Option<u64>,
    visible_frame: Option<Rect>,
    segments: Vec<UnderlineSegment>,
    hit_state: HitTestState,
    trigger_mode: FixPanelTriggerMode,
    primary_screen_height: Option<f64>,
    suppress_next_right_up: bool,
    on_hover: Option<HoverCallback>,
    on_click: Option<ClickCallback>,
    on_right_click: Option<ClickCallback>,
    mouse_move_monitor: Option<Retained<AnyObject>>,
    mouse_down_monitor: Option<Retained<AnyObject>>,
    right_click_fallback_monitor: Option<Retained<AnyObject>>,
    right_click_tap: Option<RightClickTap>,
}

impl HitContextInner {
    fn has_callbacks(&self) -> bool {
        self.on_hover.is_some() || self.on_click.is_some() || self.on_right_click.is_some()
    }

    fn take_monitors(&mut self) -> ([Option<Retained<AnyObject>>; 3], Option<RightClickTap>) {
        (
            [
                self.mouse_move_monitor.take(),
                self.mouse_down_monitor.take(),
                self.right_click_fallback_monitor.take(),
            ],
            self.right_click_tap.take(),
        )
    }
}

fn remove_hit_monitors(
    monitors: [Option<Retained<AnyObject>>; 3],
    right_click_tap: Option<RightClickTap>,
) {
    drop(right_click_tap);
    for monitor in monitors.into_iter().flatten() {
        // SAFETY: each monitor token was returned by `NSEvent::addGlobalMonitorForEventsMatchingMask_handler`
        // and is removed exactly once.
        unsafe {
            NSEvent::removeMonitor(&monitor);
        }
    }
}

fn dispatch_hit_event(
    event: HitTestEvent,
    on_hover: Option<HoverCallback>,
    on_click: Option<ClickCallback>,
    on_right_click: Option<ClickCallback>,
) {
    match event {
        HitTestEvent::HoverChanged(hit) => {
            if let Some(cb) = on_hover {
                cb(hit);
            }
        }
        HitTestEvent::Clicked(hit) => {
            if let Some(cb) = on_click {
                cb(hit);
            }
        }
        HitTestEvent::RightClicked(hit) => {
            if let Some(cb) = on_right_click {
                cb(hit);
            }
        }
    }
}

/// Converts a CoreGraphics top-left screen point into `AppKit` bottom-left coordinates.
const fn cg_point_to_appkit(x: f64, y: f64, primary_height: f64) -> (f64, f64) {
    (x, primary_height - y)
}

const fn event_mask_for_type(event_type: CGEventType) -> CGEventMask {
    1_u64 << event_type.0
}

unsafe extern "C-unwind" fn right_click_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    let tap_id = user_info.addr();
    let Some(ctx_rc) =
        TAP_REGISTRY.with_borrow(|registry| registry.get(&tap_id).and_then(Weak::upgrade))
    else {
        return event.as_ptr();
    };

    if event_type == CGEventType::TapDisabledByTimeout
        || event_type == CGEventType::TapDisabledByUserInput
    {
        if let Ok(ctx) = ctx_rc.try_borrow()
            && let Some(tap) = ctx.right_click_tap.as_ref()
        {
            CGEvent::tap_enable(&tap.port, true);
        }
        return event.as_ptr();
    }

    if event_type == CGEventType::RightMouseUp {
        let suppress = ctx_rc
            .try_borrow_mut()
            .is_ok_and(|mut ctx| std::mem::replace(&mut ctx.suppress_next_right_up, false));
        return if suppress {
            ptr::null_mut()
        } else {
            event.as_ptr()
        };
    }

    if event_type != CGEventType::RightMouseDown {
        return event.as_ptr();
    }

    // SAFETY: CoreGraphics passes a valid `CGEvent` pointer for the duration of the callback.
    let cg_loc = CGEvent::location(Some(unsafe { event.as_ref() }));
    let hit = {
        let Ok(mut ctx) = ctx_rc.try_borrow_mut() else {
            return event.as_ptr();
        };
        if ctx.trigger_mode != FixPanelTriggerMode::RightClick {
            return event.as_ptr();
        }
        let Some(screen_h) = ctx.primary_screen_height else {
            return event.as_ptr();
        };
        let (x, y) = cg_point_to_appkit(cg_loc.x, cg_loc.y, screen_h);
        let ctx = &mut *ctx;
        let hit_event =
            ctx.hit_state
                .on_right_mouse_down(&ctx.segments, ctx.visible_frame, ctx.field_id, x, y);
        if let Some(HitTestEvent::RightClicked(hit)) = hit_event {
            ctx.suppress_next_right_up = true;
            Some(hit)
        } else {
            None
        }
    };

    if let Some(hit) = hit {
        // Dispatch asynchronously by registry ID so the CGEventTap returns immediately
        // without re-entrancy and only `Send + 'static` values cross `exec_async`.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            DispatchQueue::main().exec_async(move || {
                let cb = TAP_REGISTRY.with_borrow(|registry| {
                    registry
                        .get(&tap_id)
                        .and_then(Weak::upgrade)
                        .and_then(|rc| rc.borrow().on_right_click.as_ref().map(Rc::clone))
                });
                if let Some(cb) = cb {
                    cb(hit);
                }
            });
        }));
        return ptr::null_mut();
    }

    event.as_ptr()
}

fn create_right_click_tap(ctx_rc: &Rc<RefCell<HitContextInner>>) -> Option<RightClickTap> {
    let id = NEXT_TAP_ID.fetch_add(1, Ordering::Relaxed);
    TAP_REGISTRY.with_borrow_mut(|registry| {
        registry.insert(id, Rc::downgrade(ctx_rc));
    });
    let mask = event_mask_for_type(CGEventType::RightMouseDown)
        | event_mask_for_type(CGEventType::RightMouseUp);
    // SAFETY: `SessionEventTap` with `DefaultTap` is a public CoreGraphics API that
    // requires Accessibility trust (already required by live active-editor integration).
    // `id` is a strict-provenance integer key looked up in `TAP_REGISTRY`, and `Drop`
    // removes it before invalidating the port.
    let port = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            mask,
            Some(right_click_tap_callback),
            ptr::without_provenance_mut(id),
        )
    };
    let Some(port) = port else {
        TAP_REGISTRY.with_borrow_mut(|registry| {
            registry.remove(&id);
        });
        return None;
    };
    let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
        port.invalidate();
        TAP_REGISTRY.with_borrow_mut(|registry| {
            registry.remove(&id);
        });
        return None;
    };
    let Some(run_loop) = CFRunLoop::main() else {
        port.invalidate();
        TAP_REGISTRY.with_borrow_mut(|registry| {
            registry.remove(&id);
        });
        return None;
    };
    // SAFETY: `kCFRunLoopCommonModes` is an immutable CoreFoundation constant.
    let mode = unsafe { kCFRunLoopCommonModes };
    run_loop.add_source(Some(&source), mode);
    CGEvent::tap_enable(&port, true);
    Some(RightClickTap { id, port, source })
}

/// Live `AppKit` window properties reported for Tier 3 smoke verification (`slacker-b87`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct OverlayWindowInfo {
    pub(crate) window_id: isize,
    pub(crate) level: isize,
    pub(crate) expected_level: isize,
    pub(crate) visible: bool,
    pub(crate) ignores_mouse_events: bool,
    pub(crate) frame: Option<Rect>,
}

/// Manages the transparent click-through underline overlay panel, its lifecycle state,
/// and optional global pointer hit-testing without requiring Input Monitoring.
pub(crate) struct UnderlineOverlay {
    mtm: MainThreadMarker,
    panel: Retained<UnderlinePanelWindow>,
    view: Retained<UnderlineView>,
    state: OverlayState,
    hit_ctx: Rc<RefCell<HitContextInner>>,
}

impl std::fmt::Debug for UnderlineOverlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnderlineOverlay")
            .field("visible", &self.state.is_visible())
            .field("segment_count", &self.state.active_segments().len())
            .finish_non_exhaustive()
    }
}

impl UnderlineOverlay {
    /// Creates a hidden, click-through, non-activating overlay panel on the main thread.
    pub(crate) fn new(mtm: MainThreadMarker) -> Self {
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        // SAFETY: `mtm` proves main-thread execution; style mask and backing store are valid constants.
        let panel: Retained<UnderlinePanelWindow> = unsafe {
            msg_send![
                UnderlinePanelWindow::alloc(mtm),
                initWithContentRect: NSRect::ZERO,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        // SAFETY: `UnderlineOverlay` owns `panel` via `Retained` and hides via `orderOut`.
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
        panel.setLevel(OVERLAY_WINDOW_LEVEL);
        panel.setIgnoresMouseEvents(true);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setAcceptsMouseMovedEvents(false);

        let view = UnderlineView::new(mtm);
        panel.setContentView(Some(&view));

        Self {
            mtm,
            panel,
            view,
            state: OverlayState::new(),
            hit_ctx: Rc::new(RefCell::new(HitContextInner::default())),
        }
    }

    /// Registers a callback invoked when the hovered underline span changes.
    ///
    /// Uses `NSEvent` global mouse monitors (`MouseMoved`), which never steal focus
    /// and do not require macOS Input Monitoring permission.
    pub(crate) fn on_hover(&self, callback: impl Fn(Option<UnderlineHit>) + 'static) {
        self.hit_ctx.borrow_mut().on_hover = Some(Rc::new(callback));
        if self.state.is_visible() {
            self.install_hit_monitors();
        }
    }

    /// Registers a callback invoked when the user clicks an active underline span.
    ///
    /// Clicks pass through unmodified to the target app so focus and selection remain untouched.
    pub(crate) fn on_click(&self, callback: impl Fn(UnderlineHit) + 'static) {
        self.hit_ctx.borrow_mut().on_click = Some(Rc::new(callback));
        if self.state.is_visible() {
            self.install_hit_monitors();
        }
    }

    /// Registers a callback invoked when the user right-clicks an active underline span.
    ///
    /// In [`FixPanelTriggerMode::RightClick`], a public CoreGraphics `SessionEventTap`
    /// intercepts and consumes right-clicks over active underlines so the target app
    /// does not move the editor caret or show its native context menu.
    pub(crate) fn on_right_click(&self, callback: impl Fn(UnderlineHit) + 'static) {
        self.hit_ctx.borrow_mut().on_right_click = Some(Rc::new(callback));
        if self.state.is_visible() {
            self.install_hit_monitors();
        }
    }

    /// Updates the active trigger mode controlling whether right-clicks over
    /// underlines are intercepted and consumed.
    pub(crate) fn set_trigger_mode(&self, mode: FixPanelTriggerMode) {
        let should_sync = {
            let mut ctx = self.hit_ctx.borrow_mut();
            if ctx.trigger_mode == mode {
                false
            } else {
                ctx.trigger_mode = mode;
                ctx.suppress_next_right_up = false;
                true
            }
        };
        if should_sync && self.state.is_visible() {
            self.install_hit_monitors();
        }
    }

    /// Resolves span bounds for `snapshot` on `field` and updates the overlay panel.
    ///
    /// Returns [`HighlightsAvailability::Unavailable`] when suggestions exist but
    /// the target field exposes no usable character screen bounds.
    pub(crate) fn apply_suggestions(
        &mut self,
        field: &AXUIElement,
        snapshot: &SuggestionSnapshot,
        strategy: BoundsStrategy,
    ) -> HighlightsAvailability {
        if snapshot.suggestions.is_empty() {
            self.clear();
            return HighlightsAvailability::Available;
        }
        let spans = suggestion_range_spans(&snapshot.suggestions);
        let offset_mode = offset_mode_for_snapshot(
            snapshot.kind,
            &snapshot.app.bundle_id,
            &snapshot.checked_text,
        );
        let bounds = resolve_span_bounds(
            field,
            &snapshot.checked_text,
            &spans,
            strategy,
            &offset_mode,
            self.mtm,
        );
        let availability = if matches!(bounds, SpanBoundsResult::Unavailable) {
            HighlightsAvailability::Unavailable
        } else {
            HighlightsAvailability::Available
        };
        let action = self.state.apply_suggestions(snapshot, &bounds);
        self.apply_action(action);
        availability
    }

    /// Repositions active underlines after a window move, scroll, or resize.
    ///
    /// Returns `Some(HighlightsAvailability)` when this overlay owns `field_id`
    /// and bounds resolution ran.
    pub(crate) fn reposition(
        &mut self,
        field_id: u64,
        field: &AXUIElement,
        kind: DraftKind,
        bundle_id: &str,
        strategy: BoundsStrategy,
    ) -> Option<HighlightsAvailability> {
        if self.state.active_field_id() != Some(field_id) {
            return None;
        }
        let checked_text = self.state.active_checked_text().map(str::to_owned)?;
        let spans = suggestion_range_spans(self.state.active_suggestions());
        let offset_mode = offset_mode_for_snapshot(kind, bundle_id, &checked_text);
        let bounds = resolve_span_bounds(
            field,
            &checked_text,
            &spans,
            strategy,
            &offset_mode,
            self.mtm,
        );
        let availability = if matches!(bounds, SpanBoundsResult::Unavailable) {
            HighlightsAvailability::Unavailable
        } else {
            HighlightsAvailability::Available
        };
        let action = self.state.reposition(field_id, &bounds);
        self.apply_action(action);
        Some(availability)
    }

    /// Updates active underlines after a text change and returns `true` when any
    /// surviving trailing spans shifted offsets and need a bounds reposition.
    pub(crate) fn on_text_changed(&mut self, field_id: u64, live_text: &str) -> bool {
        let outcome = self.state.on_text_changed(field_id, live_text);
        self.apply_action(outcome.action);
        outcome.needs_reposition
    }

    /// Clears underlines immediately on app switch.
    #[expect(dead_code, reason = "kept for direct overlay callers and future reuse")]
    pub(crate) fn on_app_switched(&mut self, app: &AppInstance) {
        let action = self.state.on_app_switched(app);
        self.apply_action(action);
    }

    /// Hides the overlay immediately and discards active underline state.
    pub(crate) fn clear(&mut self) {
        let action = self.state.clear();
        self.apply_action(action);
    }

    /// Current rendered underline segments in `AppKit` screen coordinates (for `slacker-1eo`).
    pub(crate) fn active_segments(&self) -> &[UnderlineSegment] {
        self.state.active_segments()
    }

    /// Current suggestion spans corresponding to `UnderlineSegment::span_index`.
    pub(crate) fn active_suggestions(&self) -> &[SuggestionSpan] {
        self.state.active_suggestions()
    }

    /// Returns the suggestion span matching `span_index`, if active.
    pub(crate) fn active_suggestion_for(&self, span_index: usize) -> Option<&SuggestionSpan> {
        self.state.active_suggestion_for(span_index)
    }

    /// Returns the checked draft text backing the currently active underlines.
    pub(crate) fn active_checked_text(&self) -> Option<&str> {
        self.state.active_checked_text()
    }

    /// Returns the field ID backing the currently active underlines, if any.
    pub(crate) fn active_field_id(&self) -> Option<u64> {
        self.state.active_field_id()
    }

    /// Current clipped visible frame of the underlined field in `AppKit` coordinates.
    #[expect(
        dead_code,
        reason = "kept for overlay inspection and live verification"
    )]
    pub(crate) fn active_visible_frame(&self) -> Option<Rect> {
        self.state.active_visible_frame()
    }

    /// Hit-tests `AppKit` screen point `(x, y)` against rendered underline segments.
    #[expect(
        dead_code,
        reason = "kept for overlay inspection and live verification"
    )]
    pub(crate) fn hit_test(&self, x: f64, y: f64) -> Option<UnderlineHit> {
        self.state.hit_test(x, y)
    }

    #[expect(
        dead_code,
        reason = "kept for overlay inspection and live verification"
    )]
    pub(crate) fn is_visible(&self) -> bool {
        self.state.is_visible()
    }

    /// Snapshots live `AppKit` window properties for Tier 3 smoke verification.
    pub(crate) fn window_info(&self) -> OverlayWindowInfo {
        OverlayWindowInfo {
            window_id: self.panel.windowNumber(),
            level: self.panel.level(),
            expected_level: OVERLAY_WINDOW_LEVEL,
            visible: self.panel.isVisible(),
            ignores_mouse_events: self.panel.ignoresMouseEvents(),
            frame: Rect::from_ns_rect(self.panel.frame()),
        }
    }

    /// Displays a single underline bar inside `field_rect` through the live `AppKit`
    /// overlay path for opt-in Tier 3 smoke verification (`SLACKER_APP_TEST_DIR`).
    pub(crate) fn show_smoke_test_rect(&mut self, field_rect: Rect) {
        let Some(draw_rect) = compute_underline_rect(field_rect, field_rect) else {
            return;
        };
        let segment = UnderlineSegment {
            span_index: 0,
            screen_rect: to_overlay_rect(field_rect),
            draw_rect: to_overlay_rect(draw_rect),
            kind: UnderlineSpanKind::Range,
            category: UnderlineCategory::Spelling,
        };
        self.apply_action(OverlayAction::Show {
            frame: draw_rect,
            segments: vec![segment],
        });
    }

    /// Hides the overlay panel unconditionally (used by opt-in Tier 3 smoke cleanup).
    pub(crate) fn force_hide(&mut self) {
        let _ = self.state.clear();
        self.apply_action(OverlayAction::Hide);
    }

    fn install_hit_monitors(&self) {
        let (install_mouse, install_right_click, drop_right_click) = {
            let mut ctx = self.hit_ctx.borrow_mut();
            ctx.primary_screen_height = primary_screen_height(self.mtm);
            let install_mouse = ctx.has_callbacks()
                && ctx.mouse_move_monitor.is_none()
                && ctx.mouse_down_monitor.is_none();
            let wants_right_tap =
                ctx.trigger_mode == FixPanelTriggerMode::RightClick && ctx.on_right_click.is_some();
            let has_right =
                ctx.right_click_tap.is_some() || ctx.right_click_fallback_monitor.is_some();
            let install_right = wants_right_tap && !has_right;
            let drop_right = if wants_right_tap {
                (None, None)
            } else {
                (
                    ctx.right_click_fallback_monitor.take(),
                    ctx.right_click_tap.take(),
                )
            };
            (install_mouse, install_right, drop_right)
        };
        if drop_right_click.0.is_some() || drop_right_click.1.is_some() {
            remove_hit_monitors([None, None, drop_right_click.0], drop_right_click.1);
        }

        if install_mouse {
            let weak_move = Rc::downgrade(&self.hit_ctx);
            let move_block = RcBlock::new(move |_event_ptr: NonNull<NSEvent>| {
                let Some(ctx_rc) = weak_move.upgrade() else {
                    return;
                };
                let loc = NSEvent::mouseLocation();
                let (event, on_hover) = {
                    let mut ctx = ctx_rc.borrow_mut();
                    let ctx = &mut *ctx;
                    let event = ctx.hit_state.on_mouse_moved(
                        &ctx.segments,
                        ctx.visible_frame,
                        ctx.field_id,
                        loc.x,
                        loc.y,
                    );
                    let cb = event
                        .as_ref()
                        .and_then(|_| ctx.on_hover.as_ref().map(Rc::clone));
                    (event, cb)
                };
                if let Some(event) = event {
                    dispatch_hit_event(event, on_hover, None, None);
                }
            });
            let mouse_move_monitor = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
                NSEventMask::MouseMoved,
                &move_block,
            );

            let weak_down = Rc::downgrade(&self.hit_ctx);
            let down_block = RcBlock::new(move |_event_ptr: NonNull<NSEvent>| {
                let Some(ctx_rc) = weak_down.upgrade() else {
                    return;
                };
                let loc = NSEvent::mouseLocation();
                let (event, on_click) = {
                    let mut ctx = ctx_rc.borrow_mut();
                    let ctx = &mut *ctx;
                    let event = ctx.hit_state.on_mouse_down(
                        &ctx.segments,
                        ctx.visible_frame,
                        ctx.field_id,
                        loc.x,
                        loc.y,
                    );
                    let cb = event
                        .as_ref()
                        .and_then(|_| ctx.on_click.as_ref().map(Rc::clone));
                    (event, cb)
                };
                if let Some(event) = event {
                    dispatch_hit_event(event, None, on_click, None);
                }
            });
            let mouse_down_monitor = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
                NSEventMask::LeftMouseDown,
                &down_block,
            );

            let mut ctx = self.hit_ctx.borrow_mut();
            ctx.mouse_move_monitor = mouse_move_monitor;
            ctx.mouse_down_monitor = mouse_down_monitor;
        }

        if install_right_click {
            self.install_right_click_monitor();
        }
    }

    fn install_right_click_monitor(&self) {
        if let Some(tap) = create_right_click_tap(&self.hit_ctx) {
            self.hit_ctx.borrow_mut().right_click_tap = Some(tap);
            return;
        }
        log::warn!(
            "CGEventTap unavailable for right-click trigger; falling back to passive monitor"
        );
        let weak_right = Rc::downgrade(&self.hit_ctx);
        let right_block = RcBlock::new(move |_event_ptr: NonNull<NSEvent>| {
            let Some(ctx_rc) = weak_right.upgrade() else {
                return;
            };
            let loc = NSEvent::mouseLocation();
            let (event, on_right_click) = {
                let mut ctx = ctx_rc.borrow_mut();
                let ctx = &mut *ctx;
                let event = ctx.hit_state.on_right_mouse_down(
                    &ctx.segments,
                    ctx.visible_frame,
                    ctx.field_id,
                    loc.x,
                    loc.y,
                );
                let cb = event
                    .as_ref()
                    .and_then(|_| ctx.on_right_click.as_ref().map(Rc::clone));
                (event, cb)
            };
            if let Some(event) = event {
                dispatch_hit_event(event, None, None, on_right_click);
            }
        });
        let monitor = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
            NSEventMask::RightMouseDown,
            &right_block,
        );
        self.hit_ctx.borrow_mut().right_click_fallback_monitor = monitor;
    }

    fn apply_action(&self, action: OverlayAction) {
        match action {
            OverlayAction::Show { frame, segments } => {
                let local_rects: Vec<(NSRect, UnderlineCategory)> = segments
                    .iter()
                    .map(|seg| {
                        (
                            to_panel_local_rect(from_overlay_rect(seg.draw_rect), frame),
                            seg.category,
                        )
                    })
                    .collect();
                let (stale_hover_event, on_hover) = {
                    let mut ctx = self.hit_ctx.borrow_mut();
                    let next_field_id = self.state.active_field_id();
                    ctx.field_id = next_field_id;
                    ctx.visible_frame = self.state.active_visible_frame();
                    let stale = ctx.hit_state.hovered().is_some_and(|hovered| {
                        Some(hovered.field_id) != next_field_id
                            || !segments.iter().any(|s| s.span_index == hovered.span_index)
                    });
                    ctx.segments = segments;
                    if stale {
                        let event = ctx.hit_state.clear();
                        let cb = event
                            .as_ref()
                            .and_then(|_| ctx.on_hover.as_ref().map(Rc::clone));
                        (event, cb)
                    } else {
                        (None, None)
                    }
                };
                self.view.set_draw_rects(local_rects);
                self.panel.setFrame_display(frame.to_ns_rect(), true);
                self.panel.orderFrontRegardless();
                self.install_hit_monitors();
                if let Some(event) = stale_hover_event {
                    dispatch_hit_event(event, on_hover, None, None);
                }
            }
            OverlayAction::Hide => {
                let (monitors, tap, clear_event, on_hover) = {
                    let mut ctx = self.hit_ctx.borrow_mut();
                    ctx.field_id = None;
                    ctx.visible_frame = None;
                    ctx.segments.clear();
                    ctx.suppress_next_right_up = false;
                    let event = ctx.hit_state.clear();
                    let cb = event
                        .as_ref()
                        .and_then(|_| ctx.on_hover.as_ref().map(Rc::clone));
                    let (monitors, tap) = ctx.take_monitors();
                    (monitors, tap, event, cb)
                };
                remove_hit_monitors(monitors, tap);
                self.view.set_draw_rects(Vec::new());
                self.panel.orderOut(None);
                if let Some(event) = clear_event {
                    dispatch_hit_event(event, on_hover, None, None);
                }
            }
            OverlayAction::NoChange => {}
        }
    }
}

impl Drop for UnderlineOverlay {
    fn drop(&mut self) {
        self.clear();
        let (monitors, tap) = self.hit_ctx.borrow_mut().take_monitors();
        remove_hit_monitors(monitors, tap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ax::BoundsSource;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn app(pid: i32, bundle_id: &str) -> AppInstance {
        AppInstance {
            pid,
            bundle_id: bundle_id.to_owned(),
        }
    }

    fn snapshot(field_id: u64, text: &str) -> SuggestionSnapshot {
        SuggestionSnapshot {
            app: app(42, "com.apple.Notes"),
            field_id,
            checked_text: text.to_owned(),
            kind: DraftKind::Plain,
            suggestions: vec![SuggestionSpan {
                paragraph_index: 0,
                start_utf16: 0,
                end_utf16: 3,
                original: String::from("teh"),
                replacement: String::from("the"),
                alternatives: Vec::new(),
                category: UnderlineCategory::Spelling,
                source: crate::active_editor::SuggestionSource::Harper,
            }],
            large_rewrite: None,
        }
    }

    fn resolved(visible: Rect, span_rects: Vec<Rect>) -> SpanBoundsResult {
        SpanBoundsResult::Resolved {
            visible_frame: visible,
            spans: vec![ResolvedSpanBounds {
                span_index: 0,
                rects: span_rects,
                kind: SpanKind::Range,
                source: BoundsSource::Range,
            }],
            source: BoundsSource::Range,
        }
    }

    #[test]
    fn clamps_underline_inside_visible_frame_and_computes_local_coords() {
        let visible = rect(100.0, 200.0, 300.0, 80.0);
        let span = rect(120.0, 210.0, 40.0, 16.0);
        let draw = compute_underline_rect(span, visible).expect("underline should fit");
        assert_eq!(draw, rect(120.0, 210.0, 40.0, UNDERLINE_HEIGHT));

        let segments = vec![UnderlineSegment {
            span_index: 0,
            screen_rect: to_overlay_rect(span),
            draw_rect: to_overlay_rect(draw),
            kind: UnderlineSpanKind::Range,
            category: UnderlineCategory::Spelling,
        }];
        let frame = compute_overlay_frame(visible, &segments).expect("overlay frame");
        assert_eq!(frame, draw);
        assert_eq!(
            to_panel_local_rect(draw, frame),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(40.0, UNDERLINE_HEIGHT))
        );
    }

    #[test]
    fn state_shows_repositions_and_clears_on_edit_focus_loss_and_app_switch() {
        let mut state = OverlayState::new();
        let visible = rect(100.0, 200.0, 300.0, 80.0);
        let snap = snapshot(7, "teh cat");

        // Graceful degradation when bounds are unavailable.
        assert_eq!(
            state.apply_suggestions(&snap, &SpanBoundsResult::Unavailable),
            OverlayAction::NoChange
        );
        assert!(!state.is_visible());

        // Show underlines once bounds resolve.
        let show = state.apply_suggestions(
            &snap,
            &resolved(visible, vec![rect(110.0, 220.0, 28.0, 16.0)]),
        );
        assert!(matches!(show, OverlayAction::Show { .. }));
        assert!(state.is_visible());
        assert_eq!(state.active_segments().len(), 1);

        // No-op when reposition reports identical geometry.
        assert_eq!(
            state.reposition(7, &resolved(visible, vec![rect(110.0, 220.0, 28.0, 16.0)])),
            OverlayAction::NoChange
        );

        // Reposition when window moves.
        let moved_visible = rect(140.0, 250.0, 300.0, 80.0);
        let moved = state.reposition(
            7,
            &resolved(moved_visible, vec![rect(150.0, 270.0, 28.0, 16.0)]),
        );
        assert!(matches!(moved, OverlayAction::Show { .. }));
        assert_eq!(state.active_segments()[0].screen_rect.x, 150.0);

        // Text change clears immediately.
        assert_eq!(
            state.on_text_changed(7, "teh cat"),
            TextChangeOutcome {
                action: OverlayAction::NoChange,
                needs_reposition: false,
            }
        );
        assert_eq!(
            state.on_text_changed(7, "the cat"),
            TextChangeOutcome {
                action: OverlayAction::Hide,
                needs_reposition: false,
            }
        );
        assert!(!state.is_visible());

        // App switch clears immediately.
        let _ = state.apply_suggestions(
            &snap,
            &resolved(visible, vec![rect(110.0, 220.0, 28.0, 16.0)]),
        );
        assert_eq!(
            state.on_app_switched(&app(42, "com.apple.Notes")),
            OverlayAction::NoChange
        );
        assert_eq!(
            state.on_app_switched(&app(99, "com.google.Chrome")),
            OverlayAction::Hide
        );

        // Bounds disappearing during reposition (e.g. unavailable) hides and drops state.
        let _ = state.apply_suggestions(
            &snap,
            &resolved(visible, vec![rect(110.0, 220.0, 28.0, 16.0)]),
        );
        assert_eq!(
            state.reposition(7, &SpanBoundsResult::Unavailable),
            OverlayAction::Hide
        );
        assert!(!state.is_visible());

        // Scrolling all spans offscreen hides the panel, and scrolling back restores them.
        let _ = state.apply_suggestions(
            &snap,
            &resolved(visible, vec![rect(110.0, 220.0, 28.0, 16.0)]),
        );
        let scrolled_out = SpanBoundsResult::Resolved {
            visible_frame: visible,
            spans: Vec::new(),
            source: BoundsSource::Range,
        };
        assert_eq!(state.reposition(7, &scrolled_out), OverlayAction::Hide);
        assert!(!state.is_visible());
        assert_eq!(state.active_field_id(), Some(7));

        let scrolled_back =
            state.reposition(7, &resolved(visible, vec![rect(110.0, 220.0, 28.0, 16.0)]));
        assert!(matches!(scrolled_back, OverlayAction::Show { .. }));
        assert!(state.is_visible());
    }

    #[test]
    fn slack_plain_draft_uses_editor_offset_mode() {
        let mode =
            offset_mode_for_snapshot(DraftKind::Plain, "com.tinyspeck.slackmacgap", "hi\n\nbye");
        assert_eq!(
            mode,
            BoundsOffsetMode::SlackEditor {
                paragraph_lengths: vec![2, 0, 3],
            }
        );
        assert_eq!(
            offset_mode_for_snapshot(DraftKind::Rich, "com.tinyspeck.slackmacgap", "hi\nbye"),
            BoundsOffsetMode::Utf16
        );
        assert_eq!(
            offset_mode_for_snapshot(DraftKind::Plain, "com.apple.Notes", "hi\nbye"),
            BoundsOffsetMode::Utf16
        );
    }

    #[test]
    fn overlay_state_hit_tests_visible_underlines_and_resolves_suggestion() {
        let mut state = OverlayState::new();
        let visible = rect(100.0, 200.0, 300.0, 80.0);
        let snap = snapshot(7, "teh cat");

        assert_eq!(
            state.hit_test(115.0, 224.0),
            None,
            "expected no hit before underlines are shown"
        );

        let _ = state.apply_suggestions(
            &snap,
            &resolved(visible, vec![rect(110.0, 220.0, 28.0, 16.0)]),
        );
        let hit = state
            .hit_test(115.0, 221.0)
            .expect("expected hit on visible underline");
        assert_eq!(hit.field_id, 7, "expected hit field_id to match snapshot");
        assert_eq!(hit.span_index, 0, "expected hit span_index 0");
        assert_eq!(
            state
                .active_suggestion_for(hit.span_index)
                .map(|s| s.replacement.as_str()),
            Some("the"),
            "expected matching suggestion replacement"
        );

        let _ = state.on_text_changed(7, "the cat");
        assert_eq!(
            state.hit_test(115.0, 221.0),
            None,
            "expected no hit after text change clears overlay"
        );
    }

    #[test]
    fn converts_cg_event_point_to_appkit_coordinates() {
        assert_eq!(cg_point_to_appkit(120.0, 200.0, 900.0), (120.0, 700.0));
        assert_eq!(cg_point_to_appkit(0.0, 900.0, 900.0), (0.0, 0.0));
    }

    #[test]
    fn build_underline_segments_preserves_suggestion_categories() {
        let visible = rect(0.0, 0.0, 400.0, 80.0);
        let spans = vec![
            ResolvedSpanBounds {
                span_index: 0,
                rects: vec![rect(10.0, 20.0, 28.0, 16.0)],
                kind: SpanKind::Range,
                source: BoundsSource::Range,
            },
            ResolvedSpanBounds {
                span_index: 1,
                rects: vec![rect(50.0, 20.0, 6.0, 16.0)],
                kind: SpanKind::Insertion,
                source: BoundsSource::Range,
            },
            ResolvedSpanBounds {
                span_index: 2,
                rects: vec![rect(80.0, 20.0, 34.0, 16.0)],
                kind: SpanKind::Range,
                source: BoundsSource::Range,
            },
        ];
        let suggestions = vec![
            SuggestionSpan {
                paragraph_index: 0,
                start_utf16: 0,
                end_utf16: 3,
                original: String::from("teh"),
                replacement: String::from("the"),
                alternatives: Vec::new(),
                category: UnderlineCategory::Spelling,
                source: crate::active_editor::SuggestionSource::Harper,
            },
            SuggestionSpan {
                paragraph_index: 0,
                start_utf16: 4,
                end_utf16: 4,
                original: String::new(),
                replacement: String::from("very"),
                alternatives: Vec::new(),
                category: UnderlineCategory::Grammar,
                source: crate::active_editor::SuggestionSource::Harper,
            },
            SuggestionSpan {
                paragraph_index: 0,
                start_utf16: 5,
                end_utf16: 10,
                original: String::from("extra"),
                replacement: String::new(),
                alternatives: Vec::new(),
                category: UnderlineCategory::Clarity,
                source: crate::active_editor::SuggestionSource::Harper,
            },
        ];
        let segments = build_underline_segments(&spans, &suggestions, visible);
        let categories: Vec<UnderlineCategory> = segments.iter().map(|s| s.category).collect();
        assert_eq!(
            categories,
            vec![
                UnderlineCategory::Spelling,
                UnderlineCategory::Grammar,
                UnderlineCategory::Clarity,
            ]
        );
    }

    #[test]
    fn on_text_changed_preserves_prefix_and_handles_whitespace_boundary() {
        let mut state = OverlayState::new();
        let visible = rect(100.0, 200.0, 300.0, 80.0);

        // Typing after an underline keeps it visible with no redraw or reposition.
        let single = snapshot(7, "teh cat");
        let _ = state.apply_suggestions(
            &single,
            &resolved(visible, vec![rect(110.0, 220.0, 28.0, 16.0)]),
        );
        assert_eq!(
            state.on_text_changed(7, "teh cat ran"),
            TextChangeOutcome {
                action: OverlayAction::NoChange,
                needs_reposition: false,
            }
        );
        assert!(state.is_visible());
        assert_eq!(state.active_segments().len(), 1);
        assert!(state.hit_test(115.0, 221.0).is_some());

        // Pressing Space after an underlined word keeps it; appending word chars clears it.
        let word = snapshot(7, "teh");
        let _ = state.apply_suggestions(
            &word,
            &resolved(visible, vec![rect(110.0, 220.0, 28.0, 16.0)]),
        );
        assert_eq!(
            state.on_text_changed(7, "teh "),
            TextChangeOutcome {
                action: OverlayAction::NoChange,
                needs_reposition: false,
            }
        );
        assert!(state.is_visible());
        assert_eq!(
            state.on_text_changed(7, "tehs"),
            TextChangeOutcome {
                action: OverlayAction::Hide,
                needs_reposition: false,
            }
        );
        assert!(!state.is_visible());
    }

    #[test]
    fn on_text_changed_shifts_trailing_spans_across_middle_newline_and_overlap_edits() {
        let mut state = OverlayState::new();
        let visible = rect(100.0, 200.0, 300.0, 80.0);

        // Typing a new word in the middle keeps spans before and shifts spans after.
        let long = SuggestionSnapshot {
            app: app(42, "com.apple.Notes"),
            field_id: 7,
            checked_text: String::from("The quik brown fox jumps over teh lazy dog"),
            kind: DraftKind::Plain,
            suggestions: vec![
                SuggestionSpan {
                    paragraph_index: 0,
                    start_utf16: 4,
                    end_utf16: 8,
                    original: String::from("quik"),
                    replacement: String::from("quick"),
                    alternatives: Vec::new(),
                    category: UnderlineCategory::Spelling,
                    source: crate::active_editor::SuggestionSource::Harper,
                },
                SuggestionSpan {
                    paragraph_index: 0,
                    start_utf16: 30,
                    end_utf16: 33,
                    original: String::from("teh"),
                    replacement: String::from("the"),
                    alternatives: Vec::new(),
                    category: UnderlineCategory::Spelling,
                    source: crate::active_editor::SuggestionSource::Harper,
                },
            ],
            large_rewrite: None,
        };
        let long_bounds = SpanBoundsResult::Resolved {
            visible_frame: visible,
            spans: vec![
                ResolvedSpanBounds {
                    span_index: 0,
                    rects: vec![rect(110.0, 220.0, 28.0, 16.0)],
                    kind: SpanKind::Range,
                    source: BoundsSource::Range,
                },
                ResolvedSpanBounds {
                    span_index: 1,
                    rects: vec![rect(210.0, 220.0, 24.0, 16.0)],
                    kind: SpanKind::Range,
                    source: BoundsSource::Range,
                },
            ],
            source: BoundsSource::Range,
        };
        let _ = state.apply_suggestions(&long, &long_bounds);
        let middle_outcome =
            state.on_text_changed(7, "The quik brown very fox jumps over teh lazy dog");
        assert!(middle_outcome.needs_reposition);
        assert_eq!(middle_outcome.action, OverlayAction::NoChange);
        assert_eq!(state.active_suggestions().len(), 2);
        assert_eq!(state.active_suggestions()[0].start_utf16, 4);
        assert_eq!(state.active_suggestions()[0].end_utf16, 8);
        assert_eq!(state.active_suggestions()[1].start_utf16, 35);
        assert_eq!(state.active_suggestions()[1].end_utf16, 38);
        assert_eq!(state.active_suggestions()[1].paragraph_index, 0);

        // Pressing Enter before a trailing span increments its paragraph_index.
        let newline_outcome =
            state.on_text_changed(7, "The quik brown very\nfox jumps over teh lazy dog");
        assert!(newline_outcome.needs_reposition);
        assert_eq!(state.active_suggestions()[0].paragraph_index, 0);
        assert_eq!(state.active_suggestions()[1].paragraph_index, 1);

        // Editing directly inside the first span drops it while keeping and shifting the second.
        let edit_first =
            state.on_text_changed(7, "The quick brown very\nfox jumps over teh lazy dog");
        assert!(edit_first.needs_reposition);
        assert_eq!(state.active_suggestions().len(), 1);
        assert_eq!(state.active_suggestions()[0].original, "teh");
        assert_eq!(state.active_suggestions()[0].start_utf16, 36);
        assert_eq!(state.active_suggestions()[0].end_utf16, 39);
        assert_eq!(state.active_segments().len(), 1);
        assert_eq!(state.active_segments()[0].span_index, 0);
    }
}
