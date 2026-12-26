//! Pasteboard helpers (explicit UTF-8 copy and multi-type item snapshots)
//! and a timed status-bar icon flash controller.
//!
//! Per ADR 0006, Slacker does not silently overwrite the user's clipboard on
//! stale drafts or large rewrites; instead, callers invoke [`copy_text`] on an
//! explicit Copy action and may flash the menu bar icon with [`StatusIconFlash`].
//! [`PasteboardSnapshot`] captures and restores every `NSPasteboardItem` and
//! UTI representation without disturbing unrelated clipboard changes.

use std::{
    cell::RefCell,
    collections::HashMap,
    fmt,
    rc::{Rc, Weak},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::{MainThreadMarker, rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{NSImage, NSPasteboard, NSPasteboardItem, NSPasteboardWriting, NSStatusItem};
use objc2_foundation::{NSArray, NSData, NSString};

/// Standard macOS UTI for UTF-8 plain text on the pasteboard.
pub(crate) const UTF8_PLAIN_TEXT_TYPE: &str = "public.utf8-plain-text";

/// Marker UTI telling clipboard history managers to ignore transient writes.
#[cfg_attr(not(test), expect(dead_code, reason = "used by pasteboard unit tests"))]
pub(crate) const TRANSIENT_TYPE: &str = "org.nspasteboard.TransientType";

/// Default SF Symbol shown in Slacker's menu bar status item (matches `menu.rs`).
pub(crate) const DEFAULT_SYMBOL_NAME: &str = "text.badge.checkmark";

/// Default fallback button title when the SF Symbol cannot be loaded.
pub(crate) const DEFAULT_FALLBACK_TITLE: &str = "S";

/// Default accessibility description for Slacker's status-bar icon.
pub(crate) const DEFAULT_ACCESSIBILITY_DESC: &str = "Slacker";

/// Default duration for a temporary status-bar icon flash.
pub(crate) const DEFAULT_FLASH_DURATION: Duration = Duration::from_millis(1200);

/// Default template appearance of Slacker's status-bar button.
pub(crate) const DEFAULT_ICON: IconAppearance = IconAppearance {
    symbol_name: DEFAULT_SYMBOL_NAME,
    fallback_title: DEFAULT_FALLBACK_TITLE,
    accessibility_description: DEFAULT_ACCESSIBILITY_DESC,
    is_template: true,
};

static NEXT_FLASH_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// Main-thread registry so `Send + 'static` libdispatch timers can hop back
    /// to AppKit without `unsafe impl Send` on `StatusItem` state.
    static FLASH_REGISTRY: RefCell<HashMap<u64, Weak<FlashInner>>> = RefCell::new(HashMap::new());
}

/// One UTI type and its raw bytes on an `NSPasteboardItem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PasteboardEntry {
    pub(crate) uti: String,
    pub(crate) data: Vec<u8>,
}

/// All captured UTI representations belonging to a single `NSPasteboardItem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PasteboardItemSnapshot {
    pub(crate) entries: Vec<PasteboardEntry>,
}

impl PasteboardItemSnapshot {
    /// Returns the raw bytes for `uti`, if present on this item.
    #[cfg_attr(not(test), expect(dead_code, reason = "used by pasteboard unit tests"))]
    pub(crate) fn data_for_type(&self, uti: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|entry| entry.uti == uti)
            .map(|entry| entry.data.as_slice())
    }
}

/// Multi-item, multi-UTI snapshot of an `NSPasteboard` at a point in time.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by pasteboard snapshot tests")
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PasteboardSnapshot {
    change_count: isize,
    items: Vec<PasteboardItemSnapshot>,
}

/// Result of attempting to restore a [`PasteboardSnapshot`].
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by pasteboard snapshot tests")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestoreOutcome {
    /// Snapshot items (or empty state) were written back to the pasteboard.
    Restored,
    /// Pasteboard did not change since capture, so it was left untouched.
    Unchanged,
    /// Another writer changed the pasteboard after `expected_change_count`.
    SkippedExternalChange,
    /// `NSPasteboard::writeObjects` rejected the restored items.
    WriteFailed,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by pasteboard snapshot tests")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SnapshotContents {
    Empty,
    NonEmpty,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by pasteboard snapshot tests")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestoreAction {
    SkipExternalChange,
    NoOpUnchanged,
    ClearContents,
    WriteItems,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by pasteboard snapshot tests")
)]
const fn decide_restore(
    saved_change_count: isize,
    contents: SnapshotContents,
    current_change_count: isize,
    expected_change_count: isize,
) -> RestoreAction {
    if current_change_count != expected_change_count {
        RestoreAction::SkipExternalChange
    } else if current_change_count == saved_change_count {
        RestoreAction::NoOpUnchanged
    } else {
        match contents {
            SnapshotContents::Empty => RestoreAction::ClearContents,
            SnapshotContents::NonEmpty => RestoreAction::WriteItems,
        }
    }
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by pasteboard snapshot tests")
)]
impl PasteboardSnapshot {
    /// Captures all items and readable UTI data representations from the general pasteboard.
    #[expect(dead_code, reason = "kept for snapshot callers outside unit tests")]
    pub(crate) fn capture_general() -> Self {
        let pasteboard = NSPasteboard::generalPasteboard();
        Self::capture(&pasteboard)
    }

    /// Captures all items and readable UTI data representations from `pasteboard`.
    pub(crate) fn capture(pasteboard: &NSPasteboard) -> Self {
        let change_count = pasteboard.changeCount();
        let items = pasteboard
            .pasteboardItems()
            .map(|ns_items| {
                ns_items
                    .iter()
                    .filter_map(|item| {
                        let entries: Vec<PasteboardEntry> = item
                            .types()
                            .iter()
                            .filter_map(|uti| {
                                let data = item.dataForType(&uti)?;
                                Some(PasteboardEntry {
                                    uti: uti.to_string(),
                                    data: data.to_vec(),
                                })
                            })
                            .collect();
                        (!entries.is_empty()).then_some(PasteboardItemSnapshot { entries })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            change_count,
            items,
        }
    }

    /// Builds a snapshot directly from captured items (useful for tests).
    #[cfg(test)]
    pub(crate) const fn from_parts(
        change_count: isize,
        items: Vec<PasteboardItemSnapshot>,
    ) -> Self {
        Self {
            change_count,
            items,
        }
    }

    /// Returns the pasteboard `changeCount` observed when this snapshot was captured.
    pub(crate) const fn change_count(&self) -> isize {
        self.change_count
    }

    /// Returns the captured pasteboard items in their original order.
    pub(crate) fn items(&self) -> &[PasteboardItemSnapshot] {
        &self.items
    }

    /// Returns `true` if no items with readable data were present at capture time.
    pub(crate) const fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Restores this snapshot onto the general pasteboard unless it changed
    /// after `expected_change_count`.
    #[expect(dead_code, reason = "kept for snapshot callers outside unit tests")]
    pub(crate) fn restore_general(&self, expected_change_count: isize) -> RestoreOutcome {
        let pasteboard = NSPasteboard::generalPasteboard();
        self.restore(&pasteboard, expected_change_count)
    }

    /// Restores this snapshot onto `pasteboard` unless its `changeCount` no
    /// longer matches `expected_change_count`.
    ///
    /// If the pasteboard has not changed at all since [`Self::capture`], this
    /// is a no-op that avoids bumping `changeCount` or alerting clipboard managers.
    /// If the pasteboard was originally empty and was subsequently written to,
    /// its contents are cleared.
    pub(crate) fn restore(
        &self,
        pasteboard: &NSPasteboard,
        expected_change_count: isize,
    ) -> RestoreOutcome {
        let contents = if self.items.is_empty() {
            SnapshotContents::Empty
        } else {
            SnapshotContents::NonEmpty
        };
        match decide_restore(
            self.change_count,
            contents,
            pasteboard.changeCount(),
            expected_change_count,
        ) {
            RestoreAction::SkipExternalChange => RestoreOutcome::SkippedExternalChange,
            RestoreAction::NoOpUnchanged => RestoreOutcome::Unchanged,
            RestoreAction::ClearContents => {
                let _ = pasteboard.clearContents();
                RestoreOutcome::Restored
            }
            RestoreAction::WriteItems => {
                if write_items(pasteboard, &self.items) {
                    RestoreOutcome::Restored
                } else {
                    RestoreOutcome::WriteFailed
                }
            }
        }
    }
}

/// Copies `text` as UTF-8 plain text onto the general pasteboard.
///
/// This is intended for explicit user Copy actions and is intentionally not
/// marked with [`TRANSIENT_TYPE`] so clipboard history managers retain it.
pub(crate) fn copy_text(text: &str) -> bool {
    let pasteboard = NSPasteboard::generalPasteboard();
    copy_text_to(&pasteboard, text)
}

/// Copies `text` as UTF-8 plain text onto `pasteboard`.
pub(crate) fn copy_text_to(pasteboard: &NSPasteboard, text: &str) -> bool {
    write_single_text_item(pasteboard, text, &[])
}

/// Writes `text` as UTF-8 plain text onto `pasteboard` with a transient marker
/// so clipboard managers skip it during short-lived save/restore sequences.
#[cfg_attr(not(test), expect(dead_code, reason = "used by pasteboard unit tests"))]
pub(crate) fn write_transient_text_to(pasteboard: &NSPasteboard, text: &str) -> bool {
    write_single_text_item(pasteboard, text, &[(TRANSIENT_TYPE, &[1])])
}

fn write_single_text_item(
    pasteboard: &NSPasteboard,
    text: &str,
    extra_entries: &[(&str, &[u8])],
) -> bool {
    let mut entries = Vec::with_capacity(1 + extra_entries.len());
    entries.push(PasteboardEntry {
        uti: String::from(UTF8_PLAIN_TEXT_TYPE),
        data: text.as_bytes().to_vec(),
    });
    for &(uti, data) in extra_entries {
        entries.push(PasteboardEntry {
            uti: String::from(uti),
            data: data.to_vec(),
        });
    }
    write_items(pasteboard, &[PasteboardItemSnapshot { entries }])
}

/// Replaces `pasteboard`'s contents with the provided multi-type items.
///
/// Builds all `NSPasteboardItem` instances before clearing `pasteboard`, so a
/// failed `setData_forType` call leaves the existing clipboard untouched.
pub(crate) fn write_items(pasteboard: &NSPasteboard, items: &[PasteboardItemSnapshot]) -> bool {
    if items.is_empty() {
        let _change_count = pasteboard.clearContents();
        return true;
    }
    let mut objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> =
        Vec::with_capacity(items.len());
    for snapshot_item in items {
        let item = NSPasteboardItem::new();
        for entry in &snapshot_item.entries {
            let data = NSData::with_bytes(&entry.data);
            let uti = NSString::from_str(&entry.uti);
            if !item.setData_forType(&data, &uti) {
                return false;
            }
        }
        objects.push(ProtocolObject::from_retained(item));
    }
    let _change_count = pasteboard.clearContents();
    let array = NSArray::from_retained_slice(&objects);
    pasteboard.writeObjects(&array)
}

/// Visual representation applied to the menu bar status item button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IconAppearance {
    pub(crate) symbol_name: &'static str,
    pub(crate) fallback_title: &'static str,
    pub(crate) accessibility_description: &'static str,
    pub(crate) is_template: bool,
}

/// Visual style for a temporary status-bar icon flash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FlashStyle {
    /// Confirms text was copied to the pasteboard.
    Copied,
    /// Signals a fallback or review panel item is ready.
    Fallback,
    /// Signals an edit was skipped or encountered an error.
    #[cfg_attr(not(test), expect(dead_code, reason = "used by flash unit tests"))]
    Warning,
}

impl FlashStyle {
    /// Returns the template icon appearance used while this flash is active.
    pub(crate) const fn appearance(self) -> IconAppearance {
        match self {
            Self::Copied => IconAppearance {
                symbol_name: "doc.on.clipboard.fill",
                fallback_title: "C",
                accessibility_description: "Slacker — copied to clipboard",
                is_template: true,
            },
            Self::Fallback => IconAppearance {
                symbol_name: "text.bubble.fill",
                fallback_title: "!",
                accessibility_description: "Slacker — review available",
                is_template: true,
            },
            Self::Warning => IconAppearance {
                symbol_name: "exclamationmark.triangle",
                fallback_title: "!",
                accessibility_description: "Slacker — attention needed",
                is_template: true,
            },
        }
    }
}

/// Current state of the pure [`FlashStateMachine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FlashPhase {
    Idle,
    Flashing {
        style: FlashStyle,
        generation: u64,
        revert_at: Instant,
    },
}

/// Side effect requested after calling [`FlashStateMachine::trigger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FlashCommand {
    /// Display `appearance` and schedule a timer for `generation` after `revert_after`.
    Show {
        style: FlashStyle,
        appearance: IconAppearance,
        generation: u64,
        revert_after: Duration,
    },
    /// Revert immediately to the default template appearance without scheduling a timer.
    Revert(IconAppearance),
}

/// Outcome returned when a scheduled timer fires in [`FlashStateMachine::on_timer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimerOutcome {
    /// Timer belonged to a superseded, cancelled, or already-idle flash.
    Ignored,
    /// Timer woke up before `revert_at`; reschedule for the remaining duration.
    Reschedule(Duration),
    /// Flash duration elapsed; revert to the default template appearance.
    Revert(IconAppearance),
}

/// Pure, AppKit-free state machine managing overlapping status-bar icon flashes
/// and timed reverts back to a default template image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FlashStateMachine {
    default_icon: IconAppearance,
    phase: FlashPhase,
    next_generation: u64,
}

impl Default for FlashStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl FlashStateMachine {
    /// Creates a state machine using [`DEFAULT_ICON`].
    pub(crate) const fn new() -> Self {
        Self::with_default_icon(DEFAULT_ICON)
    }

    /// Creates a state machine that reverts to `default_icon`.
    pub(crate) const fn with_default_icon(default_icon: IconAppearance) -> Self {
        Self {
            default_icon,
            phase: FlashPhase::Idle,
            next_generation: 0,
        }
    }

    /// Returns the default appearance shown when idle.
    #[cfg_attr(not(test), expect(dead_code, reason = "used by flash unit tests"))]
    pub(crate) const fn default_icon(&self) -> IconAppearance {
        self.default_icon
    }

    /// Returns the current flash phase.
    #[cfg_attr(not(test), expect(dead_code, reason = "used by flash unit tests"))]
    pub(crate) const fn phase(&self) -> FlashPhase {
        self.phase
    }

    /// Returns the appearance that should currently be displayed.
    #[cfg_attr(not(test), expect(dead_code, reason = "used by flash unit tests"))]
    pub(crate) const fn current_appearance(&self) -> IconAppearance {
        match self.phase {
            FlashPhase::Idle => self.default_icon,
            FlashPhase::Flashing { style, .. } => style.appearance(),
        }
    }

    /// Starts (or replaces) a flash for `duration` starting at `now`.
    ///
    /// A zero duration (or one that overflows `Instant`) cancels any active
    /// flash and reverts immediately to the default appearance.
    pub(crate) fn trigger(
        &mut self,
        style: FlashStyle,
        duration: Duration,
        now: Instant,
    ) -> FlashCommand {
        let generation = self.bump_generation();
        if duration.is_zero() {
            self.phase = FlashPhase::Idle;
            return FlashCommand::Revert(self.default_icon);
        }
        let Some(revert_at) = now.checked_add(duration) else {
            self.phase = FlashPhase::Idle;
            return FlashCommand::Revert(self.default_icon);
        };
        self.phase = FlashPhase::Flashing {
            style,
            generation,
            revert_at,
        };
        FlashCommand::Show {
            style,
            appearance: style.appearance(),
            generation,
            revert_after: duration,
        }
    }

    /// Processes a timer callback for `generation` arriving at `now`.
    pub(crate) fn on_timer(&mut self, generation: u64, now: Instant) -> TimerOutcome {
        let FlashPhase::Flashing {
            generation: active_generation,
            revert_at,
            ..
        } = self.phase
        else {
            return TimerOutcome::Ignored;
        };
        if active_generation != generation {
            return TimerOutcome::Ignored;
        }
        if now >= revert_at {
            self.phase = FlashPhase::Idle;
            TimerOutcome::Revert(self.default_icon)
        } else {
            TimerOutcome::Reschedule(revert_at.duration_since(now))
        }
    }

    /// Cancels an active flash, returning the default icon to restore if one was active.
    pub(crate) fn cancel(&mut self) -> Option<IconAppearance> {
        if matches!(self.phase, FlashPhase::Idle) {
            return None;
        }
        let _ = self.bump_generation();
        self.phase = FlashPhase::Idle;
        Some(self.default_icon)
    }

    const fn bump_generation(&mut self) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1);
        self.next_generation
    }
}

struct FlashInner {
    id: u64,
    status_item: Retained<NSStatusItem>,
    state: RefCell<FlashStateMachine>,
    mtm: MainThreadMarker,
}

/// Decoupled controller that temporarily swaps an `NSStatusItem`'s template
/// image and reverts it via the main dispatch queue.
pub(crate) struct StatusIconFlash {
    inner: Rc<FlashInner>,
}

impl fmt::Debug for StatusIconFlash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StatusIconFlash")
            .field("id", &self.inner.id)
            .field("state", &self.inner.state.borrow())
            .finish_non_exhaustive()
    }
}

impl Drop for StatusIconFlash {
    fn drop(&mut self) {
        FLASH_REGISTRY.with(|registry| {
            let _ = registry.borrow_mut().remove(&self.inner.id);
        });
        let revert = self.inner.state.borrow_mut().cancel();
        if let Some(default_icon) = revert {
            apply_icon(self.inner.mtm, &self.inner.status_item, default_icon);
        }
    }
}

impl StatusIconFlash {
    /// Creates a flash controller reverting to [`DEFAULT_ICON`].
    pub(crate) fn new(mtm: MainThreadMarker, status_item: Retained<NSStatusItem>) -> Self {
        Self::with_default_icon(mtm, status_item, DEFAULT_ICON)
    }

    /// Creates a flash controller reverting to `default_icon`.
    pub(crate) fn with_default_icon(
        mtm: MainThreadMarker,
        status_item: Retained<NSStatusItem>,
        default_icon: IconAppearance,
    ) -> Self {
        let id = NEXT_FLASH_ID.fetch_add(1, Ordering::Relaxed);
        let inner = Rc::new(FlashInner {
            id,
            status_item,
            state: RefCell::new(FlashStateMachine::with_default_icon(default_icon)),
            mtm,
        });
        let weak = Rc::downgrade(&inner);
        FLASH_REGISTRY.with(|registry| {
            let _ = registry.borrow_mut().insert(id, weak);
        });
        Self { inner }
    }

    /// Flashes `style` for [`DEFAULT_FLASH_DURATION`].
    pub(crate) fn flash(&self, style: FlashStyle) {
        self.flash_for(style, DEFAULT_FLASH_DURATION);
    }

    /// Flashes `style` for `duration`, superseding any active flash.
    pub(crate) fn flash_for(&self, style: FlashStyle, duration: Duration) {
        let command = self
            .inner
            .state
            .borrow_mut()
            .trigger(style, duration, Instant::now());
        match command {
            FlashCommand::Show {
                appearance,
                generation,
                revert_after,
                ..
            } => {
                apply_icon(self.inner.mtm, &self.inner.status_item, appearance);
                if !schedule_revert_timer(self.inner.id, generation, revert_after) {
                    let revert = self.inner.state.borrow_mut().cancel();
                    if let Some(default_icon) = revert {
                        apply_icon(self.inner.mtm, &self.inner.status_item, default_icon);
                    }
                }
            }
            FlashCommand::Revert(default_icon) => {
                apply_icon(self.inner.mtm, &self.inner.status_item, default_icon);
            }
        }
    }

    /// Cancels any active flash and immediately restores the default template icon.
    pub(crate) fn reset(&self) {
        let revert = self.inner.state.borrow_mut().cancel();
        if let Some(default_icon) = revert {
            apply_icon(self.inner.mtm, &self.inner.status_item, default_icon);
        }
    }

    /// Returns the current phase of the underlying state machine.
    #[expect(dead_code, reason = "kept for status flash inspection")]
    pub(crate) fn phase(&self) -> FlashPhase {
        self.inner.state.borrow().phase()
    }
}

fn schedule_revert_timer(id: u64, generation: u64, delay: Duration) -> bool {
    let Ok(when) = DispatchTime::try_from(delay) else {
        return false;
    };
    DispatchQueue::main()
        .after(when, move || on_timer_fired(id, generation))
        .is_ok()
}

fn on_timer_fired(id: u64, generation: u64) {
    // Only touch the thread-local registry on the AppKit main thread.
    if MainThreadMarker::new().is_none() {
        return;
    }
    let Some(inner) =
        FLASH_REGISTRY.with(|registry| registry.borrow().get(&id).and_then(Weak::upgrade))
    else {
        return;
    };
    let outcome = inner
        .state
        .borrow_mut()
        .on_timer(generation, Instant::now());
    match outcome {
        TimerOutcome::Ignored => {}
        TimerOutcome::Reschedule(remaining) => {
            if !schedule_revert_timer(id, generation, remaining) {
                let revert = inner.state.borrow_mut().cancel();
                if let Some(default_icon) = revert {
                    apply_icon(inner.mtm, &inner.status_item, default_icon);
                }
            }
        }
        TimerOutcome::Revert(default_icon) => {
            apply_icon(inner.mtm, &inner.status_item, default_icon);
        }
    }
}

fn apply_icon(mtm: MainThreadMarker, status_item: &NSStatusItem, appearance: IconAppearance) {
    let Some(button) = status_item.button(mtm) else {
        return;
    };
    let symbol_name = NSString::from_str(appearance.symbol_name);
    let description = NSString::from_str(appearance.accessibility_description);
    if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &symbol_name,
        Some(&description),
    ) {
        image.setTemplate(appearance.is_template);
        button.setImage(Some(&image));
        button.setTitle(&NSString::from_str(""));
    } else {
        button.setImage(None);
        button.setTitle(&NSString::from_str(appearance.fallback_title));
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use objc2::msg_send;
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::NSString;

    use super::{
        DEFAULT_FLASH_DURATION, DEFAULT_ICON, FlashCommand, FlashPhase, FlashStateMachine,
        FlashStyle, IconAppearance, PasteboardEntry, PasteboardItemSnapshot, PasteboardSnapshot,
        RestoreAction, RestoreOutcome, SnapshotContents, TRANSIENT_TYPE, TimerOutcome,
        UTF8_PLAIN_TEXT_TYPE, copy_text_to, decide_restore, write_items, write_transient_text_to,
    };

    /// Owns an isolated pasteboard created via `pasteboardWithUniqueName`.
    struct TestPasteboard {
        pasteboard: objc2::rc::Retained<NSPasteboard>,
    }

    impl TestPasteboard {
        fn new() -> Self {
            Self {
                pasteboard: NSPasteboard::pasteboardWithUniqueName(),
            }
        }

        fn as_ref(&self) -> &NSPasteboard {
            &self.pasteboard
        }
    }

    impl Drop for TestPasteboard {
        fn drop(&mut self) {
            let _ = self.pasteboard.clearContents();
            // SAFETY: `self.pasteboard` was created with `pasteboardWithUniqueName`
            // and is exclusively owned by this guard; it is not accessed again after drop.
            unsafe {
                let _: () = msg_send![&self.pasteboard, releaseGlobally];
            }
        }
    }

    fn item(entries: &[(&str, &[u8])]) -> PasteboardItemSnapshot {
        PasteboardItemSnapshot {
            entries: entries
                .iter()
                .map(|&(uti, data)| PasteboardEntry {
                    uti: String::from(uti),
                    data: data.to_vec(),
                })
                .collect(),
        }
    }

    #[test]
    fn copy_text_to_writes_utf8_without_transient_marker() {
        let pb = TestPasteboard::new();
        let sample = "Hello, Slack! café — 👋";
        assert!(copy_text_to(pb.as_ref(), sample));

        let snapshot = PasteboardSnapshot::capture(pb.as_ref());
        assert_eq!(snapshot.items().len(), 1);
        assert_eq!(
            snapshot.items()[0].data_for_type(UTF8_PLAIN_TEXT_TYPE),
            Some(sample.as_bytes())
        );
        assert_eq!(snapshot.items()[0].data_for_type(TRANSIENT_TYPE), None);

        let uti = NSString::from_str(UTF8_PLAIN_TEXT_TYPE);
        let read_back = pb
            .as_ref()
            .stringForType(&uti)
            .expect("UTF-8 string should read back");
        assert_eq!(read_back.to_string(), sample);

        // SAFETY: `NSPasteboardTypeString` is a static immutable AppKit pasteboard type constant.
        let string_type = unsafe { NSPasteboardTypeString };
        let appkit_read_back = pb
            .as_ref()
            .stringForType(string_type)
            .expect("NSPasteboardTypeString should read back");
        assert_eq!(appkit_read_back.to_string(), sample);
    }

    #[test]
    fn copy_text_to_handles_empty_string() {
        let pb = TestPasteboard::new();
        assert!(copy_text_to(pb.as_ref(), "initial"));
        assert!(copy_text_to(pb.as_ref(), ""));

        let snapshot = PasteboardSnapshot::capture(pb.as_ref());
        assert_eq!(snapshot.items().len(), 1);
        assert_eq!(
            snapshot.items()[0].data_for_type(UTF8_PLAIN_TEXT_TYPE),
            Some(&[][..])
        );
    }

    #[test]
    fn write_transient_text_to_adds_transient_type() {
        let pb = TestPasteboard::new();
        assert!(write_transient_text_to(pb.as_ref(), "temp"));

        let snapshot = PasteboardSnapshot::capture(pb.as_ref());
        assert_eq!(snapshot.items().len(), 1);
        assert_eq!(
            snapshot.items()[0].data_for_type(UTF8_PLAIN_TEXT_TYPE),
            Some(&b"temp"[..])
        );
        assert_eq!(
            snapshot.items()[0].data_for_type(TRANSIENT_TYPE),
            Some(&[1u8][..])
        );
    }

    #[test]
    fn decide_restore_covers_all_change_count_cases() {
        assert_eq!(
            decide_restore(5, SnapshotContents::NonEmpty, 7, 6),
            RestoreAction::SkipExternalChange
        );
        assert_eq!(
            decide_restore(5, SnapshotContents::Empty, 7, 6),
            RestoreAction::SkipExternalChange
        );
        assert_eq!(
            decide_restore(5, SnapshotContents::NonEmpty, 5, 5),
            RestoreAction::NoOpUnchanged
        );
        assert_eq!(
            decide_restore(5, SnapshotContents::Empty, 5, 5),
            RestoreAction::NoOpUnchanged
        );
        assert_eq!(
            decide_restore(5, SnapshotContents::Empty, 6, 6),
            RestoreAction::ClearContents
        );
        assert_eq!(
            decide_restore(5, SnapshotContents::NonEmpty, 6, 6),
            RestoreAction::WriteItems
        );
    }

    #[test]
    fn snapshot_round_trips_multiple_items_and_custom_utis() {
        let pb = TestPasteboard::new();
        let original = vec![
            item(&[
                (UTF8_PLAIN_TEXT_TYPE, b"first item"),
                ("public.html", b"<b>first</b>"),
                ("com.slacker.custom.blob", &[0x00, 0x01, 0xFE, 0xFF]),
            ]),
            item(&[(UTF8_PLAIN_TEXT_TYPE, b"second item")]),
        ];
        assert!(write_items(pb.as_ref(), &original));

        let saved = PasteboardSnapshot::capture(pb.as_ref());
        assert_eq!(saved.items(), original.as_slice());
        assert!(!saved.is_empty());

        // Overwrite with temporary plain text and verify restore puts every item & UTI back.
        assert!(write_transient_text_to(pb.as_ref(), "scratch"));
        let temp_count = pb.as_ref().changeCount();
        assert_ne!(temp_count, saved.change_count());

        assert_eq!(
            saved.restore(pb.as_ref(), temp_count),
            RestoreOutcome::Restored
        );
        let restored = PasteboardSnapshot::capture(pb.as_ref());
        assert_eq!(restored.items(), original.as_slice());
    }

    #[test]
    fn restore_skips_when_pasteboard_unchanged_since_capture() {
        let pb = TestPasteboard::new();
        assert!(copy_text_to(pb.as_ref(), "keep me"));

        let saved = PasteboardSnapshot::capture(pb.as_ref());
        let count_before = pb.as_ref().changeCount();
        assert_eq!(
            saved.restore(pb.as_ref(), count_before),
            RestoreOutcome::Unchanged
        );
        assert_eq!(pb.as_ref().changeCount(), count_before);
    }

    #[test]
    fn restore_skips_when_another_writer_modified_pasteboard() {
        let pb = TestPasteboard::new();
        assert!(copy_text_to(pb.as_ref(), "original"));
        let saved = PasteboardSnapshot::capture(pb.as_ref());

        assert!(write_transient_text_to(pb.as_ref(), "temporary"));
        let temp_count = pb.as_ref().changeCount();

        // Simulate the user copying something else before restore runs.
        assert!(copy_text_to(pb.as_ref(), "user copy"));
        let user_count = pb.as_ref().changeCount();

        assert_eq!(
            saved.restore(pb.as_ref(), temp_count),
            RestoreOutcome::SkippedExternalChange
        );
        assert_eq!(pb.as_ref().changeCount(), user_count);
        let after = PasteboardSnapshot::capture(pb.as_ref());
        assert_eq!(
            after.items()[0].data_for_type(UTF8_PLAIN_TEXT_TYPE),
            Some(&b"user copy"[..])
        );
    }

    #[test]
    fn restore_clears_pasteboard_when_snapshot_was_originally_empty() {
        let pb = TestPasteboard::new();
        let _ = pb.as_ref().clearContents();
        let saved = PasteboardSnapshot::capture(pb.as_ref());
        assert!(saved.is_empty());

        assert!(write_transient_text_to(pb.as_ref(), "temp"));
        let temp_count = pb.as_ref().changeCount();

        assert_eq!(
            saved.restore(pb.as_ref(), temp_count),
            RestoreOutcome::Restored
        );
        let after = PasteboardSnapshot::capture(pb.as_ref());
        assert!(after.is_empty());
    }

    #[test]
    fn snapshot_from_parts_exposes_metadata() {
        let snapshot =
            PasteboardSnapshot::from_parts(42, vec![item(&[(UTF8_PLAIN_TEXT_TYPE, b"x")])]);
        assert_eq!(snapshot.change_count(), 42);
        assert!(!snapshot.is_empty());
        assert_eq!(snapshot.items().len(), 1);
    }

    #[test]
    fn flash_state_machine_transitions_and_reverts_on_timer() {
        let mut sm = FlashStateMachine::new();
        let t0 = Instant::now();
        assert_eq!(sm.phase(), FlashPhase::Idle);
        assert_eq!(sm.current_appearance(), DEFAULT_ICON);

        let cmd = sm.trigger(FlashStyle::Copied, DEFAULT_FLASH_DURATION, t0);
        let gen1 = match cmd {
            FlashCommand::Show {
                style,
                appearance,
                generation,
                revert_after,
            } => {
                assert_eq!(style, FlashStyle::Copied);
                assert_eq!(appearance, FlashStyle::Copied.appearance());
                assert!(appearance.is_template);
                assert_eq!(revert_after, DEFAULT_FLASH_DURATION);
                generation
            }
            FlashCommand::Revert(_) => panic!("expected Show command"),
        };
        assert_eq!(sm.current_appearance(), FlashStyle::Copied.appearance());

        // Timer waking slightly early asks for a reschedule rather than sticking or reverting early.
        let early = t0 + Duration::from_millis(500);
        let expected_remaining = DEFAULT_FLASH_DURATION
            .checked_sub(Duration::from_millis(500))
            .expect("500 ms should be shorter than DEFAULT_FLASH_DURATION");
        assert_eq!(
            sm.on_timer(gen1, early),
            TimerOutcome::Reschedule(expected_remaining)
        );
        assert_eq!(sm.current_appearance(), FlashStyle::Copied.appearance());

        // Timer arriving at or after deadline reverts cleanly to default template image.
        let done = t0 + DEFAULT_FLASH_DURATION;
        assert_eq!(sm.on_timer(gen1, done), TimerOutcome::Revert(DEFAULT_ICON));
        assert_eq!(sm.phase(), FlashPhase::Idle);
        assert_eq!(sm.current_appearance(), DEFAULT_ICON);

        // Repeated firing of the same timer is ignored.
        assert_eq!(sm.on_timer(gen1, done), TimerOutcome::Ignored);
    }

    #[test]
    fn overlapping_flash_supersedes_previous_timer() {
        let mut sm = FlashStateMachine::new();
        let t0 = Instant::now();
        let FlashCommand::Show {
            generation: gen1, ..
        } = sm.trigger(FlashStyle::Copied, Duration::from_millis(1000), t0)
        else {
            panic!("expected first Show command");
        };

        let t1 = t0 + Duration::from_millis(300);
        let FlashCommand::Show {
            style,
            generation: gen2,
            ..
        } = sm.trigger(FlashStyle::Fallback, Duration::from_millis(800), t1)
        else {
            panic!("expected second Show command");
        };
        assert_ne!(gen1, gen2);
        assert_eq!(style, FlashStyle::Fallback);
        assert_eq!(sm.current_appearance(), FlashStyle::Fallback.appearance());

        // Old timer from gen1 must be ignored even after its original deadline passes.
        assert_eq!(
            sm.on_timer(gen1, t0 + Duration::from_millis(1000)),
            TimerOutcome::Ignored
        );
        assert_eq!(sm.current_appearance(), FlashStyle::Fallback.appearance());

        // New timer reverts back to default icon at gen2's deadline.
        assert_eq!(
            sm.on_timer(gen2, t1 + Duration::from_millis(800)),
            TimerOutcome::Revert(DEFAULT_ICON)
        );
        assert_eq!(sm.phase(), FlashPhase::Idle);
    }

    #[test]
    fn zero_duration_and_cancel_invalidate_active_flash() {
        let custom_default = IconAppearance {
            symbol_name: "sparkles",
            fallback_title: "*",
            accessibility_description: "Custom Slacker",
            is_template: true,
        };
        let mut sm = FlashStateMachine::with_default_icon(custom_default);
        let t0 = Instant::now();
        assert_eq!(sm.default_icon(), custom_default);
        assert_eq!(sm.cancel(), None);

        let FlashCommand::Show {
            generation: gen1, ..
        } = sm.trigger(FlashStyle::Warning, Duration::from_millis(900), t0)
        else {
            panic!("expected Show command");
        };
        assert_eq!(sm.cancel(), Some(custom_default));
        assert_eq!(sm.phase(), FlashPhase::Idle);
        assert_eq!(
            sm.on_timer(gen1, t0 + Duration::from_millis(900)),
            TimerOutcome::Ignored
        );

        let FlashCommand::Show {
            generation: gen2, ..
        } = sm.trigger(FlashStyle::Copied, Duration::from_millis(900), t0)
        else {
            panic!("expected Show command");
        };
        assert_eq!(
            sm.trigger(FlashStyle::Fallback, Duration::ZERO, t0),
            FlashCommand::Revert(custom_default)
        );
        assert_eq!(
            sm.on_timer(gen2, t0 + Duration::from_millis(900)),
            TimerOutcome::Ignored
        );

        // Overflowing duration reverts immediately instead of sticking forever.
        assert_eq!(
            sm.trigger(FlashStyle::Warning, Duration::MAX, t0),
            FlashCommand::Revert(custom_default)
        );
        assert_eq!(sm.phase(), FlashPhase::Idle);
    }
}
