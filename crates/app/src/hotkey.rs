//! Carbon global hotkey registration via `RegisterEventHotKey`.
//!
//! Uses Carbon's `extern "C"` API directly per ADR 0002 so the hotkey consumes
//! keypresses without Input Monitoring permission. Under ADR 0015, pressing the
//! global hotkey (`⌃⌥G`) drives keyboard active-editor corrections and inline AI
//! rewrites (amending ADR 0009); outside opted-in active text fields it does nothing.

use std::{
    ffi::c_void,
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
};

use objc2::MainThreadMarker;

/// Carbon `FourCC` event class `'keyb'`.
pub(crate) const K_EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
/// Carbon event kind `kEventHotKeyPressed`.
pub(crate) const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
/// Carbon event parameter `kEventParamDirectObject` (`'----'`).
pub(crate) const K_EVENT_PARAM_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
/// Carbon event parameter type `typeEventHotKeyID` (`'hkid'`).
pub(crate) const TYPE_EVENT_HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");
/// Slacker's Carbon hotkey signature (`'SLKR'`).
pub(crate) const HOTKEY_SIGNATURE: u32 = u32::from_be_bytes(*b"SLKR");
/// Identifier for the primary editor-opening hotkey.
pub(crate) const DEFAULT_HOTKEY_ID: u32 = 1;

/// Carbon modifier mask for Control (`controlKey`).
pub(crate) const CONTROL_KEY: u32 = 0x1000;
/// Carbon modifier mask for Option (`optionKey`).
pub(crate) const OPTION_KEY: u32 = 0x0800;
/// macOS virtual key code for `G` (`kVK_ANSI_G`).
pub(crate) const K_VK_ANSI_G: u32 = 5;

const NO_ERR: i32 = 0;
const EVENT_NOT_HANDLED_ERR: i32 = -9874;

type EventTargetRef = *mut c_void;
type EventHandlerCallRef = *mut c_void;
type EventRef = *mut c_void;
type EventHandlerRef = *mut c_void;
type EventHotKeyRef = *mut c_void;
type EventHandlerProc = unsafe extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> i32;

#[repr(C)]
#[derive(Clone, Copy)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> EventTargetRef;
    fn InstallEventHandler(
        in_target: EventTargetRef,
        in_handler: EventHandlerProc,
        in_num_types: usize,
        in_list: *const EventTypeSpec,
        in_user_data: *mut c_void,
        out_ref: *mut EventHandlerRef,
    ) -> i32;
    fn RemoveEventHandler(in_handler_ref: EventHandlerRef) -> i32;
    fn RegisterEventHotKey(
        in_hot_key_code: u32,
        in_hot_key_modifiers: u32,
        in_hot_key_id: EventHotKeyID,
        in_target: EventTargetRef,
        in_options: u32,
        out_ref: *mut EventHotKeyRef,
    ) -> i32;
    fn UnregisterEventHotKey(in_hot_key: EventHotKeyRef) -> i32;
    fn GetEventParameter(
        in_event: EventRef,
        in_name: u32,
        in_desired_type: u32,
        out_actual_type: *mut u32,
        in_buffer_size: usize,
        out_actual_size: *mut usize,
        out_data: *mut c_void,
    ) -> i32;
}

/// Key code and Carbon modifier mask defining a global shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HotkeySpec {
    pub(crate) key_code: u32,
    pub(crate) modifiers: u32,
}

impl HotkeySpec {
    /// Default Slacker global hotkey (`⌃⌥G`).
    pub(crate) const DEFAULT: Self = Self {
        key_code: K_VK_ANSI_G,
        modifiers: CONTROL_KEY | OPTION_KEY,
    };
}

/// Error returned when registering the Carbon global hotkey fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HotkeyError {
    /// `GetApplicationEventTarget` returned null.
    TargetUnavailable,
    /// `InstallEventHandler` returned a non-zero `OSStatus`.
    InstallHandlerFailed(i32),
    /// `RegisterEventHotKey` returned a non-zero `OSStatus`.
    RegisterFailed(i32),
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TargetUnavailable => f.write_str("Carbon application event target unavailable"),
            Self::InstallHandlerFailed(status) => {
                write!(f, "InstallEventHandler failed (OSStatus {status})")
            }
            Self::RegisterFailed(status) => {
                write!(f, "RegisterEventHotKey failed (OSStatus {status})")
            }
        }
    }
}

impl std::error::Error for HotkeyError {}

struct CallbackBox {
    on_press: Box<dyn Fn()>,
}

/// Live registration for a Carbon global hotkey.
///
/// Dropping this value unregisters the hotkey, removes the Carbon event handler,
/// and frees the boxed callback in that order.
pub(crate) struct GlobalHotkey {
    spec: HotkeySpec,
    hotkey_ref: EventHotKeyRef,
    handler_ref: EventHandlerRef,
    callback_ptr: *mut CallbackBox,
}

impl fmt::Debug for GlobalHotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GlobalHotkey")
            .field("spec", &self.spec)
            .finish_non_exhaustive()
    }
}

impl GlobalHotkey {
    /// Installs a Carbon event handler and registers `spec` on the main application target.
    ///
    /// # Errors
    ///
    /// Returns [`HotkeyError`] if the event target is unavailable or Carbon rejects
    /// handler installation or hotkey registration.
    pub(crate) fn register(
        _mtm: MainThreadMarker,
        spec: HotkeySpec,
        on_press: impl Fn() + 'static,
    ) -> Result<Self, HotkeyError> {
        // SAFETY: Called on the main thread (witnessed by `_mtm`) during NSApplication setup.
        let target = unsafe { GetApplicationEventTarget() };
        if target.is_null() {
            return Err(HotkeyError::TargetUnavailable);
        }

        let callback_ptr = Box::into_raw(Box::new(CallbackBox {
            on_press: Box::new(on_press),
        }));
        let event_spec = EventTypeSpec {
            event_class: K_EVENT_CLASS_KEYBOARD,
            event_kind: K_EVENT_HOT_KEY_PRESSED,
        };
        let mut handler_ref: EventHandlerRef = ptr::null_mut();

        // SAFETY: `target` is non-null, `event_spec` is valid for the duration of the call,
        // `callback_ptr` stays alive until after `RemoveEventHandler` in `Drop`, and
        // `handler_ref` is a valid out-pointer.
        let install_status = unsafe {
            InstallEventHandler(
                target,
                hotkey_handler,
                1,
                &raw const event_spec,
                callback_ptr.cast::<c_void>(),
                &raw mut handler_ref,
            )
        };
        if install_status != NO_ERR || handler_ref.is_null() {
            // SAFETY: `InstallEventHandler` did not retain a live handler reference,
            // so `callback_ptr` is uniquely owned here and safe to reclaim.
            let _ = unsafe { Box::from_raw(callback_ptr) };
            return Err(HotkeyError::InstallHandlerFailed(install_status));
        }

        let hotkey_id = EventHotKeyID {
            signature: HOTKEY_SIGNATURE,
            id: DEFAULT_HOTKEY_ID,
        };
        let mut hotkey_ref: EventHotKeyRef = ptr::null_mut();

        // SAFETY: `target` is non-null, `hotkey_id` is passed by value, and `hotkey_ref`
        // is a valid out-pointer.
        let register_status = unsafe {
            RegisterEventHotKey(
                spec.key_code,
                spec.modifiers,
                hotkey_id,
                target,
                0,
                &raw mut hotkey_ref,
            )
        };
        if register_status != NO_ERR || hotkey_ref.is_null() {
            // SAFETY: `handler_ref` was returned non-null by `InstallEventHandler` above.
            let _ = unsafe { RemoveEventHandler(handler_ref) };
            // SAFETY: The handler has been removed, so `callback_ptr` is uniquely owned.
            let _ = unsafe { Box::from_raw(callback_ptr) };
            return Err(HotkeyError::RegisterFailed(register_status));
        }

        Ok(Self {
            spec,
            hotkey_ref,
            handler_ref,
            callback_ptr,
        })
    }
}

impl Drop for GlobalHotkey {
    fn drop(&mut self) {
        if !self.hotkey_ref.is_null() {
            // SAFETY: `hotkey_ref` was returned by `RegisterEventHotKey` and is unregistered once.
            let _ = unsafe { UnregisterEventHotKey(self.hotkey_ref) };
        }
        if !self.handler_ref.is_null() {
            // SAFETY: `handler_ref` was returned by `InstallEventHandler` and is removed once
            // before freeing `callback_ptr`.
            let _ = unsafe { RemoveEventHandler(self.handler_ref) };
        }
        if !self.callback_ptr.is_null() {
            // SAFETY: The hotkey and event handler have already been unregistered/removed,
            // so no further Carbon callbacks can dereference `callback_ptr`.
            let _ = unsafe { Box::from_raw(self.callback_ptr) };
        }
    }
}

unsafe extern "C" fn hotkey_handler(
    _next_handler: EventHandlerCallRef,
    event: EventRef,
    user_data: *mut c_void,
) -> i32 {
    if event.is_null() || user_data.is_null() {
        return EVENT_NOT_HANDLED_ERR;
    }

    let mut hotkey_id = EventHotKeyID {
        signature: 0,
        id: 0,
    };
    let mut actual_size: usize = 0;

    // SAFETY: `event` is non-null for the duration of the Carbon callback, and
    // `hotkey_id`/`actual_size` are valid writable pointers of matching size.
    let status = unsafe {
        GetEventParameter(
            event,
            K_EVENT_PARAM_DIRECT_OBJECT,
            TYPE_EVENT_HOT_KEY_ID,
            ptr::null_mut(),
            size_of::<EventHotKeyID>(),
            &raw mut actual_size,
            (&raw mut hotkey_id).cast::<c_void>(),
        )
    };
    if status != NO_ERR
        || actual_size != size_of::<EventHotKeyID>()
        || hotkey_id.signature != HOTKEY_SIGNATURE
    {
        return EVENT_NOT_HANDLED_ERR;
    }

    if hotkey_id.id != DEFAULT_HOTKEY_ID {
        return EVENT_NOT_HANDLED_ERR;
    }

    // SAFETY: `user_data` was created from `Box::into_raw(Box<CallbackBox>)` in
    // `GlobalHotkey::register` and remains valid until after `RemoveEventHandler`.
    let callback = unsafe { &*(user_data.cast::<CallbackBox>()) };
    let result = catch_unwind(AssertUnwindSafe(|| (callback.on_press)()));
    if result.is_err() {
        log::error!("Panic escaped global hotkey callback");
    }
    NO_ERR
}

#[cfg(test)]
mod tests {
    use super::{
        CONTROL_KEY, DEFAULT_HOTKEY_ID, HOTKEY_SIGNATURE, HotkeyError, HotkeySpec,
        K_EVENT_CLASS_KEYBOARD, K_EVENT_HOT_KEY_PRESSED, K_EVENT_PARAM_DIRECT_OBJECT, K_VK_ANSI_G,
        OPTION_KEY, TYPE_EVENT_HOT_KEY_ID,
    };

    #[test]
    fn carbon_fourcc_constants_match_spec() {
        assert_eq!(
            K_EVENT_CLASS_KEYBOARD, 0x6B65_7962,
            "expected 'keyb' FourCC constant"
        );
        assert_eq!(
            K_EVENT_PARAM_DIRECT_OBJECT, 0x2D2D_2D2D,
            "expected '----' FourCC constant"
        );
        assert_eq!(
            TYPE_EVENT_HOT_KEY_ID, 0x686B_6964,
            "expected 'hkid' FourCC constant"
        );
        assert_eq!(
            HOTKEY_SIGNATURE, 0x534C_4B52,
            "expected 'SLKR' FourCC constant"
        );
        assert_eq!(K_EVENT_HOT_KEY_PRESSED, 5, "expected kEventHotKeyPressed=5");
        assert_eq!(DEFAULT_HOTKEY_ID, 1, "expected default hotkey id 1");
    }

    #[test]
    fn default_hotkey_spec_is_control_option_g() {
        assert_eq!(
            HotkeySpec::DEFAULT,
            HotkeySpec {
                key_code: K_VK_ANSI_G,
                modifiers: CONTROL_KEY | OPTION_KEY,
            },
            "default hotkey must be Ctrl+Option+G"
        );
    }

    #[test]
    fn hotkey_error_display_messages_are_descriptive() {
        assert!(
            HotkeyError::TargetUnavailable
                .to_string()
                .contains("event target"),
            "target unavailable display should mention event target"
        );
        assert!(
            HotkeyError::InstallHandlerFailed(-50)
                .to_string()
                .contains("-50"),
            "install failure display should include OSStatus"
        );
        assert!(
            HotkeyError::RegisterFailed(-9868)
                .to_string()
                .contains("-9868"),
            "register failure display should include OSStatus"
        );
    }
}
