//! Global hotkey interception via `CGEventTap` with per-app passthrough (ADR 0018).
//!
//! Replaces Carbon `RegisterEventHotKey` (ADR 0002) so the default shortcut
//! (`⇧⌘;`) passes through untouched whenever Slacker is disabled for the frontmost
//! app, Accessibility trust is missing, or Secure Input is active. Under ADR 0015,
//! pressing the global hotkey inside an opted-in active text field drives keyboard
//! active-editor corrections and inline AI rewrites.

use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::c_void,
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::{self, NonNull},
    rc::{Rc, Weak},
    sync::atomic::{AtomicUsize, Ordering},
};

use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType,
};
use slacker_ui::TrustStatus;

use crate::{ax::frontmost_app, menu::check_accessibility_trust};

/// macOS virtual key code for `;` (`kVK_ANSI_Semicolon`).
pub(crate) const K_VK_ANSI_SEMICOLON: u16 = 0x29;

/// Tag written to `CGEventField::EventSourceUserData` on Slacker-synthesized events (`'SLKR'`).
///
/// Any event carrying this tag is passed through immediately at the top of the tap
/// callback to prevent re-injection loops.
pub(crate) const SYNTHETIC_EVENT_TAG: i64 = 0x534C_4B52;

/// Modifier bits considered significant when matching a hotkey chord.
///
/// Masks out Caps Lock (`MaskAlphaShift`), numpad (`MaskNumericPad`), `MaskSecondaryFn`,
/// `MaskHelp`, and device-specific flags so those states never break shortcut matching.
const SIGNIFICANT_MODIFIER_MASK: CGEventFlags = CGEventFlags::from_bits_retain(
    CGEventFlags::MaskShift.bits()
        | CGEventFlags::MaskControl.bits()
        | CGEventFlags::MaskAlternate.bits()
        | CGEventFlags::MaskCommand.bits(),
);

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> bool;
}

/// Returns `true` when macOS Secure Event Input is active (e.g., password fields).
fn is_secure_event_input_enabled() -> bool {
    // SAFETY: `IsSecureEventInputEnabled` is a thread-safe, zero-argument Carbon query.
    unsafe { IsSecureEventInputEnabled() }
}

/// Key code and CoreGraphics modifier mask defining a global shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HotkeySpec {
    pub(crate) key_code: u16,
    pub(crate) modifiers: CGEventFlags,
}

impl HotkeySpec {
    /// Default Slacker global hotkey (`⇧⌘;`).
    pub(crate) const DEFAULT: Self = Self {
        key_code: K_VK_ANSI_SEMICOLON,
        modifiers: CGEventFlags::from_bits_retain(
            CGEventFlags::MaskShift.bits() | CGEventFlags::MaskCommand.bits(),
        ),
    };
}

/// Error returned when installing the `CGEventTap` global hotkey fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HotkeyError {
    /// `CGEvent::tap_create` returned `None` (commonly missing Accessibility trust).
    TapCreateFailed,
    /// `CFMachPort::new_run_loop_source` returned `None`.
    RunLoopSourceUnavailable,
    /// `CFRunLoop::main` returned `None`.
    MainRunLoopUnavailable,
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TapCreateFailed => {
                f.write_str("CGEventTap creation failed (check Accessibility permission)")
            }
            Self::RunLoopSourceUnavailable => {
                f.write_str("CFMachPort run loop source unavailable for global hotkey tap")
            }
            Self::MainRunLoopUnavailable => {
                f.write_str("Main CFRunLoop unavailable for global hotkey tap")
            }
        }
    }
}

impl std::error::Error for HotkeyError {}

/// Inputs describing whether the current frontmost context permits hotkey interception.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InterceptContext<'a> {
    pub(crate) secure_input_enabled: bool,
    pub(crate) trust: TrustStatus,
    pub(crate) frontmost_bundle_id: Option<&'a str>,
}

/// Decides whether the global hotkey should be intercepted for the given context.
///
/// Fails open (`false`, passthrough) when Secure Input is active, Accessibility trust
/// is missing, the frontmost bundle ID is unknown or blank, or the app is disabled.
pub(crate) fn should_intercept_for_context(
    ctx: InterceptContext<'_>,
    is_app_enabled: impl FnOnce(&str) -> bool,
) -> bool {
    if ctx.secure_input_enabled || ctx.trust != TrustStatus::Trusted {
        return false;
    }
    let Some(bundle_id) = ctx
        .frontmost_bundle_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return false;
    };
    is_app_enabled(bundle_id)
}

/// Normalized keyboard event fields fed to [`HotkeyTapState::handle_event`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TapEvent {
    pub(crate) event_type: CGEventType,
    pub(crate) key_code: u16,
    pub(crate) flags: CGEventFlags,
    pub(crate) is_autorepeat: bool,
    pub(crate) user_data: i64,
}

/// Pure routing decision returned by [`HotkeyTapState::handle_event`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HotkeyDecision {
    /// Return the original `CGEvent` untouched so the target app handles it normally.
    PassThrough,
    /// Suppress the event without triggering Slacker's action (e.g. matching `KeyUp` or autorepeat).
    SwallowOnly,
    /// Suppress the event and dispatch Slacker's global hotkey action asynchronously.
    SwallowAndTrigger,
}

/// Pure state machine tracking swallowed key-down chords so matching auto-repeats
/// and key-up events are suppressed cleanly without leaving stuck key state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HotkeyTapState {
    spec: HotkeySpec,
    swallowed_key_down: bool,
}

impl HotkeyTapState {
    pub(crate) const fn new(spec: HotkeySpec) -> Self {
        Self {
            spec,
            swallowed_key_down: false,
        }
    }

    pub(crate) const fn matches_initial_key_down(self, event: TapEvent) -> bool {
        event.user_data != SYNTHETIC_EVENT_TAG
            && event.event_type.0 == CGEventType::KeyDown.0
            && !event.is_autorepeat
            && event.key_code == self.spec.key_code
            && (event.flags.bits() & SIGNIFICANT_MODIFIER_MASK.bits()) == self.spec.modifiers.bits()
    }

    pub(crate) fn handle_event(
        &mut self,
        event: TapEvent,
        should_intercept: impl FnOnce() -> bool,
    ) -> HotkeyDecision {
        if event.user_data == SYNTHETIC_EVENT_TAG {
            return HotkeyDecision::PassThrough;
        }

        if event.event_type == CGEventType::KeyUp {
            // Match by keycode alone so releasing Shift or Command before `;` still
            // swallows the paired KeyUp and prevents stuck key state in Electron/Chromium.
            if event.key_code == self.spec.key_code && self.swallowed_key_down {
                self.swallowed_key_down = false;
                return HotkeyDecision::SwallowOnly;
            }
            return HotkeyDecision::PassThrough;
        }

        if event.event_type != CGEventType::KeyDown {
            return HotkeyDecision::PassThrough;
        }

        let mods_match = (event.flags & SIGNIFICANT_MODIFIER_MASK) == self.spec.modifiers;
        if event.key_code != self.spec.key_code || !mods_match {
            return HotkeyDecision::PassThrough;
        }

        if event.is_autorepeat {
            return if self.swallowed_key_down {
                HotkeyDecision::SwallowOnly
            } else {
                HotkeyDecision::PassThrough
            };
        }

        if should_intercept() {
            self.swallowed_key_down = true;
            HotkeyDecision::SwallowAndTrigger
        } else {
            self.swallowed_key_down = false;
            HotkeyDecision::PassThrough
        }
    }
}

type AppEnabledFn = Rc<dyn Fn(&str) -> bool>;
type OnPressFn = Rc<dyn Fn()>;

static NEXT_GLOBAL_HOTKEY_ID: AtomicUsize = AtomicUsize::new(1);

thread_local! {
    static GLOBAL_HOTKEY_REGISTRY: RefCell<HashMap<usize, Weak<RefCell<GlobalHotkeyInner>>>> =
        RefCell::new(HashMap::new());
}

struct GlobalHotkeyInner {
    state: HotkeyTapState,
    is_app_enabled: AppEnabledFn,
    on_press: OnPressFn,
    port: Option<CFRetained<CFMachPort>>,
    source: Option<CFRetained<CFRunLoopSource>>,
    pause_depth: usize,
}

/// Ref-counted guard that temporarily disables active [`GlobalHotkey`] `CGEventTap`s.
///
/// While Slacker posts synthetic keystrokes and blocks waiting for the target editor
/// on the main thread, an enabled `CGEventTapOptions::Default` tap on `CFRunLoop::main()`
/// deadlocks `WindowServer` delivery until the wait times out.
pub(crate) struct GlobalHotkeyPauseGuard {
    paused_ids: Vec<usize>,
}

impl GlobalHotkeyPauseGuard {
    /// Pauses every live [`GlobalHotkey`] tap until the returned guard is dropped.
    pub(crate) fn pause_all() -> Self {
        let entries: Vec<(usize, Rc<RefCell<GlobalHotkeyInner>>)> = GLOBAL_HOTKEY_REGISTRY
            .with_borrow(|registry| {
                registry
                    .iter()
                    .filter_map(|(&id, weak)| weak.upgrade().map(|rc| (id, rc)))
                    .collect()
            });

        let mut paused_ids = Vec::with_capacity(entries.len());
        for (id, inner_rc) in entries {
            let port_to_disable = {
                let mut inner = inner_rc.borrow_mut();
                let was_active = inner.pause_depth == 0;
                inner.pause_depth = inner.pause_depth.saturating_add(1);
                was_active.then(|| inner.port.clone()).flatten()
            };
            if let Some(port) = port_to_disable {
                CGEvent::tap_enable(&port, false);
            }
            paused_ids.push(id);
        }

        Self { paused_ids }
    }
}

impl Drop for GlobalHotkeyPauseGuard {
    fn drop(&mut self) {
        let ids = std::mem::take(&mut self.paused_ids);
        let entries: Vec<Rc<RefCell<GlobalHotkeyInner>>> =
            GLOBAL_HOTKEY_REGISTRY.with_borrow(|registry| {
                ids.into_iter()
                    .filter_map(|id| registry.get(&id).and_then(Weak::upgrade))
                    .collect()
            });

        for inner_rc in entries {
            let port_to_enable = {
                let mut inner = inner_rc.borrow_mut();
                inner.pause_depth = inner.pause_depth.saturating_sub(1);
                (inner.pause_depth == 0)
                    .then(|| inner.port.clone())
                    .flatten()
            };
            if let Some(port) = port_to_enable {
                CGEvent::tap_enable(&port, true);
            }
        }
    }
}

/// Live `CGEventTap` registration for Slacker's global hotkey.
///
/// Dropping this value removes its registry entry, detaches the run loop source,
/// and invalidates the `CFMachPort`.
pub(crate) struct GlobalHotkey {
    id: usize,
    spec: HotkeySpec,
    inner: Rc<RefCell<GlobalHotkeyInner>>,
}

impl fmt::Debug for GlobalHotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GlobalHotkey")
            .field("id", &self.id)
            .field("spec", &self.spec)
            .finish_non_exhaustive()
    }
}

const fn event_mask_for_type(event_type: CGEventType) -> CGEventMask {
    1_u64 << event_type.0
}

fn live_should_intercept(is_app_enabled: &dyn Fn(&str) -> bool) -> bool {
    if is_secure_event_input_enabled() {
        return false;
    }
    let trust = check_accessibility_trust();
    if trust != TrustStatus::Trusted {
        return false;
    }
    let frontmost = frontmost_app();
    let ctx = InterceptContext {
        secure_input_enabled: false,
        trust,
        frontmost_bundle_id: frontmost.as_ref().map(|app| app.bundle_id.as_str()),
    };
    should_intercept_for_context(ctx, is_app_enabled)
}

unsafe extern "C-unwind" fn global_hotkey_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    let tap_id = user_info.addr();
    let Some(inner_rc) = GLOBAL_HOTKEY_REGISTRY
        .with_borrow(|registry| registry.get(&tap_id).and_then(Weak::upgrade))
    else {
        return event.as_ptr();
    };

    if event_type == CGEventType::TapDisabledByTimeout
        || event_type == CGEventType::TapDisabledByUserInput
    {
        if let Ok(inner) = inner_rc.try_borrow()
            && inner.pause_depth == 0
            && let Some(port) = inner.port.as_ref()
        {
            CGEvent::tap_enable(port, true);
        }
        return event.as_ptr();
    }

    // SAFETY: CoreGraphics passes a valid `CGEvent` pointer for the duration of the callback.
    let event_ref = unsafe { event.as_ref() };
    let user_data =
        CGEvent::integer_value_field(Some(event_ref), CGEventField::EventSourceUserData);
    if user_data == SYNTHETIC_EVENT_TAG {
        return event.as_ptr();
    }

    let raw_code =
        CGEvent::integer_value_field(Some(event_ref), CGEventField::KeyboardEventKeycode);
    let Ok(key_code) = u16::try_from(raw_code) else {
        return event.as_ptr();
    };
    let is_autorepeat =
        CGEvent::integer_value_field(Some(event_ref), CGEventField::KeyboardEventAutorepeat) != 0;
    let flags = CGEvent::flags(Some(event_ref));

    let tap_event = TapEvent {
        event_type,
        key_code,
        flags,
        is_autorepeat,
        user_data,
    };

    let (state_snapshot, is_app_enabled) = {
        let Ok(inner) = inner_rc.try_borrow() else {
            return event.as_ptr();
        };
        (inner.state, Rc::clone(&inner.is_app_enabled))
    };

    // Evaluate app opt-in, trust, and Secure Input outside the `RefCell` borrow.
    let allow = state_snapshot.matches_initial_key_down(tap_event)
        && live_should_intercept(&*is_app_enabled);

    let decision = {
        let Ok(mut inner) = inner_rc.try_borrow_mut() else {
            return event.as_ptr();
        };
        inner.state.handle_event(tap_event, || allow)
    };

    match decision {
        HotkeyDecision::PassThrough => event.as_ptr(),
        HotkeyDecision::SwallowOnly => ptr::null_mut(),
        HotkeyDecision::SwallowAndTrigger => {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                DispatchQueue::main().exec_async(move || {
                    let cb = GLOBAL_HOTKEY_REGISTRY.with_borrow(|registry| {
                        registry
                            .get(&tap_id)
                            .and_then(Weak::upgrade)
                            .and_then(|rc| {
                                rc.try_borrow().ok().map(|inner| Rc::clone(&inner.on_press))
                            })
                    });
                    if let Some(cb) = cb {
                        let result = catch_unwind(AssertUnwindSafe(|| cb()));
                        if result.is_err() {
                            log::error!("Panic escaped global hotkey callback");
                        }
                    }
                });
            }));
            ptr::null_mut()
        }
    }
}

impl GlobalHotkey {
    /// Installs a `CGEventTap` for `spec` on the main run loop with per-app passthrough.
    ///
    /// # Errors
    ///
    /// Returns [`HotkeyError`] if CoreGraphics refuses tap creation (for example when
    /// Accessibility permission is missing) or if the main run loop source cannot be attached.
    pub(crate) fn register(
        _mtm: MainThreadMarker,
        spec: HotkeySpec,
        is_app_enabled: impl Fn(&str) -> bool + 'static,
        on_press: impl Fn() + 'static,
    ) -> Result<Self, HotkeyError> {
        let id = NEXT_GLOBAL_HOTKEY_ID.fetch_add(1, Ordering::Relaxed);
        let inner = Rc::new(RefCell::new(GlobalHotkeyInner {
            state: HotkeyTapState::new(spec),
            is_app_enabled: Rc::new(is_app_enabled),
            on_press: Rc::new(on_press),
            port: None,
            source: None,
            pause_depth: 0,
        }));
        GLOBAL_HOTKEY_REGISTRY.with_borrow_mut(|registry| {
            registry.insert(id, Rc::downgrade(&inner));
        });

        let mask =
            event_mask_for_type(CGEventType::KeyDown) | event_mask_for_type(CGEventType::KeyUp);
        // SAFETY: `SessionEventTap` with `Default` is a public CoreGraphics API. `id` is a
        // strict-provenance integer key looked up in `GLOBAL_HOTKEY_REGISTRY`, and `Drop`
        // removes the registry entry before invalidating the port.
        let Some(port) = (unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                mask,
                Some(global_hotkey_tap_callback),
                ptr::without_provenance_mut(id),
            )
        }) else {
            GLOBAL_HOTKEY_REGISTRY.with_borrow_mut(|registry| {
                registry.remove(&id);
            });
            return Err(HotkeyError::TapCreateFailed);
        };

        let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
            port.invalidate();
            GLOBAL_HOTKEY_REGISTRY.with_borrow_mut(|registry| {
                registry.remove(&id);
            });
            return Err(HotkeyError::RunLoopSourceUnavailable);
        };

        let Some(run_loop) = CFRunLoop::main() else {
            port.invalidate();
            GLOBAL_HOTKEY_REGISTRY.with_borrow_mut(|registry| {
                registry.remove(&id);
            });
            return Err(HotkeyError::MainRunLoopUnavailable);
        };

        // SAFETY: `kCFRunLoopCommonModes` is an immutable CoreFoundation constant.
        let common_modes = unsafe { kCFRunLoopCommonModes };
        run_loop.add_source(Some(&source), common_modes);
        CGEvent::tap_enable(&port, true);

        let mut guard = inner.borrow_mut();
        guard.port = Some(port);
        guard.source = Some(source);
        drop(guard);

        Ok(Self { id, spec, inner })
    }
}

impl Drop for GlobalHotkey {
    fn drop(&mut self) {
        GLOBAL_HOTKEY_REGISTRY.with_borrow_mut(|registry| {
            registry.remove(&self.id);
        });
        let (port, source) = {
            let mut inner = self.inner.borrow_mut();
            (inner.port.take(), inner.source.take())
        };
        if let Some(port) = port.as_ref() {
            CGEvent::tap_enable(port, false);
        }
        if let Some(source) = source
            && let Some(run_loop) = CFRunLoop::main()
        {
            // SAFETY: `kCFRunLoopCommonModes` is an immutable CoreFoundation constant.
            let mode = unsafe { kCFRunLoopCommonModes };
            run_loop.remove_source(Some(&source), mode);
        }
        if let Some(port) = port {
            port.invalidate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_down(key_code: u16, flags: CGEventFlags) -> TapEvent {
        TapEvent {
            event_type: CGEventType::KeyDown,
            key_code,
            flags,
            is_autorepeat: false,
            user_data: 0,
        }
    }

    fn key_up(key_code: u16, flags: CGEventFlags) -> TapEvent {
        TapEvent {
            event_type: CGEventType::KeyUp,
            key_code,
            flags,
            is_autorepeat: false,
            user_data: 0,
        }
    }

    #[test]
    fn default_hotkey_spec_is_shift_command_semicolon() {
        assert_eq!(
            HotkeySpec::DEFAULT,
            HotkeySpec {
                key_code: K_VK_ANSI_SEMICOLON,
                modifiers: CGEventFlags::MaskShift | CGEventFlags::MaskCommand,
            },
            "default hotkey must be Shift+Cmd+;"
        );
        assert_eq!(K_VK_ANSI_SEMICOLON, 0x29, "kVK_ANSI_Semicolon is 0x29");
    }

    #[test]
    fn modifier_mask_ignores_capslock_and_numpad_but_rejects_extra_modifiers() {
        let mut state = HotkeyTapState::new(HotkeySpec::DEFAULT);
        let with_noise = CGEventFlags::MaskShift
            | CGEventFlags::MaskCommand
            | CGEventFlags::MaskAlphaShift
            | CGEventFlags::MaskNumericPad
            | CGEventFlags::MaskSecondaryFn;

        assert_eq!(
            state.handle_event(key_down(K_VK_ANSI_SEMICOLON, with_noise), || true),
            HotkeyDecision::SwallowAndTrigger,
            "Caps Lock / numpad / fn flags should not prevent matching Shift+Cmd+;"
        );
        assert_eq!(
            state.handle_event(key_up(K_VK_ANSI_SEMICOLON, CGEventFlags::empty()), || false),
            HotkeyDecision::SwallowOnly,
            "paired KeyUp should be swallowed even after modifiers were released"
        );

        let with_option =
            CGEventFlags::MaskShift | CGEventFlags::MaskCommand | CGEventFlags::MaskAlternate;
        let with_control =
            CGEventFlags::MaskShift | CGEventFlags::MaskCommand | CGEventFlags::MaskControl;
        assert_eq!(
            state.handle_event(key_down(K_VK_ANSI_SEMICOLON, with_option), || true),
            HotkeyDecision::PassThrough,
            "Shift+Option+Cmd+; must pass through"
        );
        assert_eq!(
            state.handle_event(key_down(K_VK_ANSI_SEMICOLON, with_control), || true),
            HotkeyDecision::PassThrough,
            "Ctrl+Shift+Cmd+; must pass through"
        );
    }

    #[test]
    fn synthetic_event_tag_always_passes_through() {
        let mut state = HotkeyTapState::new(HotkeySpec::DEFAULT);
        let mut event = key_down(K_VK_ANSI_SEMICOLON, HotkeySpec::DEFAULT.modifiers);
        event.user_data = SYNTHETIC_EVENT_TAG;
        assert_eq!(
            state.handle_event(event, || true),
            HotkeyDecision::PassThrough,
            "Slacker-tagged synthetic events must bypass interception"
        );
    }

    #[test]
    fn context_gate_fails_open_on_secure_input_untrusted_unknown_or_disabled() {
        let enabled_slack = |id: &str| id == "com.tinyspeck.slackmacgap";

        assert!(should_intercept_for_context(
            InterceptContext {
                secure_input_enabled: false,
                trust: TrustStatus::Trusted,
                frontmost_bundle_id: Some("com.tinyspeck.slackmacgap"),
            },
            enabled_slack,
        ));

        assert!(
            !should_intercept_for_context(
                InterceptContext {
                    secure_input_enabled: true,
                    trust: TrustStatus::Trusted,
                    frontmost_bundle_id: Some("com.tinyspeck.slackmacgap"),
                },
                enabled_slack,
            ),
            "must fail open when Secure Input is active"
        );

        assert!(
            !should_intercept_for_context(
                InterceptContext {
                    secure_input_enabled: false,
                    trust: TrustStatus::Untrusted,
                    frontmost_bundle_id: Some("com.tinyspeck.slackmacgap"),
                },
                enabled_slack,
            ),
            "must fail open when Accessibility trust is missing"
        );

        assert!(
            !should_intercept_for_context(
                InterceptContext {
                    secure_input_enabled: false,
                    trust: TrustStatus::Trusted,
                    frontmost_bundle_id: None,
                },
                enabled_slack,
            ),
            "must fail open when frontmost bundle ID is unknown"
        );

        assert!(
            !should_intercept_for_context(
                InterceptContext {
                    secure_input_enabled: false,
                    trust: TrustStatus::Trusted,
                    frontmost_bundle_id: Some("   "),
                },
                enabled_slack,
            ),
            "must fail open when frontmost bundle ID is blank"
        );

        assert!(
            !should_intercept_for_context(
                InterceptContext {
                    secure_input_enabled: false,
                    trust: TrustStatus::Trusted,
                    frontmost_bundle_id: Some("com.brave.Browser"),
                },
                enabled_slack,
            ),
            "must pass through for disabled apps"
        );
    }

    #[test]
    fn disabled_app_passes_through_keydown_repeat_and_keyup() {
        let mut state = HotkeyTapState::new(HotkeySpec::DEFAULT);
        let mods = HotkeySpec::DEFAULT.modifiers;

        assert_eq!(
            state.handle_event(key_down(K_VK_ANSI_SEMICOLON, mods), || false),
            HotkeyDecision::PassThrough
        );

        let mut repeat = key_down(K_VK_ANSI_SEMICOLON, mods);
        repeat.is_autorepeat = true;
        assert_eq!(
            state.handle_event(repeat, || true),
            HotkeyDecision::PassThrough,
            "autorepeat following a passed-through KeyDown must keep passing through"
        );

        assert_eq!(
            state.handle_event(key_up(K_VK_ANSI_SEMICOLON, mods), || false),
            HotkeyDecision::PassThrough,
            "KeyUp following a passed-through KeyDown must pass through"
        );
    }

    #[test]
    fn enabled_app_swallows_keydown_autorepeat_and_matching_keyup_once() {
        let mut state = HotkeyTapState::new(HotkeySpec::DEFAULT);
        let mods = HotkeySpec::DEFAULT.modifiers;

        assert_eq!(
            state.handle_event(key_down(K_VK_ANSI_SEMICOLON, mods), || true),
            HotkeyDecision::SwallowAndTrigger
        );

        let mut repeat = key_down(K_VK_ANSI_SEMICOLON, mods);
        repeat.is_autorepeat = true;
        assert_eq!(
            state.handle_event(repeat, || true),
            HotkeyDecision::SwallowOnly,
            "autorepeat of a swallowed chord must be swallowed without re-triggering"
        );

        assert_eq!(
            state.handle_event(key_up(K_VK_ANSI_SEMICOLON, CGEventFlags::empty()), || false),
            HotkeyDecision::SwallowOnly,
            "matching KeyUp must be swallowed even without modifiers"
        );

        assert_eq!(
            state.handle_event(key_up(K_VK_ANSI_SEMICOLON, CGEventFlags::empty()), || false),
            HotkeyDecision::PassThrough,
            "subsequent unmatched KeyUp must pass through"
        );
    }

    #[test]
    fn hotkey_error_display_messages_are_descriptive() {
        assert!(
            HotkeyError::TapCreateFailed
                .to_string()
                .contains("Accessibility"),
            "tap creation failure should mention Accessibility"
        );
        assert!(
            HotkeyError::RunLoopSourceUnavailable
                .to_string()
                .contains("run loop source"),
            "run loop source failure should mention run loop source"
        );
        assert!(
            HotkeyError::MainRunLoopUnavailable
                .to_string()
                .contains("Main CFRunLoop"),
            "main run loop failure should mention Main CFRunLoop"
        );
    }

    #[test]
    fn pause_guard_tracks_nested_pause_depth_and_restores_on_drop() {
        struct Cleanup(usize);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                GLOBAL_HOTKEY_REGISTRY.with_borrow_mut(|registry| {
                    registry.remove(&self.0);
                });
            }
        }

        let id = NEXT_GLOBAL_HOTKEY_ID.fetch_add(1, Ordering::Relaxed);
        let inner = Rc::new(RefCell::new(GlobalHotkeyInner {
            state: HotkeyTapState::new(HotkeySpec::DEFAULT),
            is_app_enabled: Rc::new(|_| true),
            on_press: Rc::new(|| {}),
            port: None,
            source: None,
            pause_depth: 0,
        }));
        GLOBAL_HOTKEY_REGISTRY.with_borrow_mut(|registry| {
            registry.insert(id, Rc::downgrade(&inner));
        });
        let _cleanup = Cleanup(id);

        assert_eq!(inner.borrow().pause_depth, 0);
        let outer = GlobalHotkeyPauseGuard::pause_all();
        assert_eq!(inner.borrow().pause_depth, 1);
        {
            let _inner_guard = GlobalHotkeyPauseGuard::pause_all();
            assert_eq!(inner.borrow().pause_depth, 2);
        }
        assert_eq!(inner.borrow().pause_depth, 1);
        drop(outer);
        assert_eq!(inner.borrow().pause_depth, 0);
    }
}
