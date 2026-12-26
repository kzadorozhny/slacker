//! `AXObserver` run-loop subscription for live window move, resize, edit, and focus events.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2_application_services::{AXError as RawAxError, AXObserver, AXUIElement};
use objc2_core_foundation::{CFRetained, CFRunLoop, CFString, kCFRunLoopCommonModes};

/// Notifications subscribed on the focused application element.
const APP_NOTIFICATIONS: &[&str] = &["AXFocusedUIElementChanged"];
/// Notifications subscribed on the focused text field element.
const FIELD_NOTIFICATIONS: &[&str] = &[
    "AXValueChanged",
    "AXUIElementDestroyed",
    "AXMoved",
    "AXResized",
];
/// Notifications subscribed on the enclosing `AXWindow` element.
const WINDOW_NOTIFICATIONS: &[&str] = &[
    "AXMoved",
    "AXResized",
    "AXWindowMoved",
    "AXWindowResized",
    "AXWindowMiniaturized",
];
/// Notifications subscribed on the enclosing `AXScrollArea` element.
const SCROLL_NOTIFICATIONS: &[&str] = &["AXMoved", "AXResized", "AXLayoutChanged"];

/// High-level event derived from an Accessibility notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AxFieldEvent {
    MovedOrResized,
    ValueChanged,
    FocusChanged,
    ElementDestroyed,
}

/// Maps a raw Accessibility notification name to an [`AxFieldEvent`].
pub(crate) fn classify_ax_notification(name: &str) -> Option<AxFieldEvent> {
    match name {
        "AXMoved" | "AXResized" | "AXWindowMoved" | "AXWindowResized" | "AXLayoutChanged" => {
            Some(AxFieldEvent::MovedOrResized)
        }
        "AXValueChanged" => Some(AxFieldEvent::ValueChanged),
        "AXFocusedUIElementChanged" => Some(AxFieldEvent::FocusChanged),
        "AXUIElementDestroyed" | "AXWindowMiniaturized" => Some(AxFieldEvent::ElementDestroyed),
        _ => None,
    }
}

type EventCallback = Rc<RefCell<dyn FnMut(AxFieldEvent)>>;

struct ObserverContext {
    callback: EventCallback,
}

struct RegisteredNotification {
    element: CFRetained<AXUIElement>,
    notification: CFRetained<CFString>,
}

/// Active `AXObserver` attached to the main `CFRunLoop`.
///
/// Detaches its run-loop source, removes registered notifications, and drops the
/// `AXObserver` handle before freeing its callback context in [`Drop`].
pub(crate) struct AxEventSubscription {
    observer: Option<CFRetained<AXObserver>>,
    registered: Vec<RegisteredNotification>,
    // Kept behind `Box` so its address stays stable for the C callback `refcon`.
    // Dropped only after `observer` is removed from the run loop and released.
    _context: Box<ObserverContext>,
}

impl std::fmt::Debug for AxEventSubscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AxEventSubscription")
            .field("active", &self.observer.is_some())
            .field("registered_count", &self.registered.len())
            .finish_non_exhaustive()
    }
}

impl AxEventSubscription {
    /// Attaches an `AXObserver` for `pid` to the main run loop and subscribes to the
    /// supported notifications across `app_el`, `field_el`, `window_el`, and `scroll_el`.
    ///
    /// Returns `None` if `AXObserver::create` fails or the main run loop is unavailable.
    /// Unsupported notifications on individual elements are silently ignored.
    pub(crate) fn attach(
        _mtm: MainThreadMarker,
        pid: i32,
        app_el: &CFRetained<AXUIElement>,
        field_el: &CFRetained<AXUIElement>,
        window_el: Option<&CFRetained<AXUIElement>>,
        scroll_el: Option<&CFRetained<AXUIElement>>,
        on_event: impl FnMut(AxFieldEvent) + 'static,
    ) -> Option<Self> {
        let main_loop = CFRunLoop::main()?;
        // SAFETY: `kCFRunLoopCommonModes` is a static immutable Core Foundation constant.
        let common_modes = unsafe { kCFRunLoopCommonModes }?;

        let mut raw_observer: *mut AXObserver = ptr::null_mut();
        // SAFETY: `observer_callback` matches `AXObserverCallback` and `raw_observer` is a valid out-pointer.
        let status = unsafe {
            AXObserver::create(
                pid,
                Some(observer_callback),
                NonNull::from(&mut raw_observer),
            )
        };
        if status != RawAxError::Success {
            return None;
        }
        let observer_ptr = NonNull::new(raw_observer)?;
        // SAFETY: `AXObserverCreate` follows Core Foundation's Create rule and returns a retained handle.
        let observer = unsafe { CFRetained::from_raw(observer_ptr) };

        let mut context = Box::new(ObserverContext {
            callback: Rc::new(RefCell::new(on_event)),
        });
        let refcon: *mut c_void = (&raw mut *context).cast();

        let mut registered = Vec::new();
        register_group(
            &observer,
            app_el,
            APP_NOTIFICATIONS,
            refcon,
            &mut registered,
        );
        register_group(
            &observer,
            field_el,
            FIELD_NOTIFICATIONS,
            refcon,
            &mut registered,
        );
        if let Some(window) = window_el {
            register_group(
                &observer,
                window,
                WINDOW_NOTIFICATIONS,
                refcon,
                &mut registered,
            );
        }
        if let Some(scroll) = scroll_el {
            register_group(
                &observer,
                scroll,
                SCROLL_NOTIFICATIONS,
                refcon,
                &mut registered,
            );
        }

        // SAFETY: `observer` is a valid live `AXObserver`.
        let source = unsafe { observer.run_loop_source() };
        main_loop.add_source(Some(&source), Some(common_modes));

        Some(Self {
            observer: Some(observer),
            registered,
            _context: context,
        })
    }
}

impl Drop for AxEventSubscription {
    fn drop(&mut self) {
        if let Some(observer) = self.observer.take() {
            if let (Some(main_loop), Some(common_modes)) = (
                CFRunLoop::main(),
                // SAFETY: `kCFRunLoopCommonModes` is a static immutable Core Foundation constant.
                unsafe { kCFRunLoopCommonModes },
            ) {
                // SAFETY: `observer` is still live and retained until dropped below.
                let source = unsafe { observer.run_loop_source() };
                main_loop.remove_source(Some(&source), Some(common_modes));
            }
            for entry in self.registered.drain(..) {
                // SAFETY: each entry was registered on this `observer` with valid live CF handles.
                let _ =
                    unsafe { observer.remove_notification(&entry.element, &entry.notification) };
            }
            drop(observer);
        }
    }
}

fn register_group(
    observer: &AXObserver,
    element: &CFRetained<AXUIElement>,
    names: &[&str],
    refcon: *mut c_void,
    registered: &mut Vec<RegisteredNotification>,
) {
    for &name in names {
        let notification = CFString::from_str(name);
        // SAFETY: `observer`, `element`, `notification`, and `refcon` are valid for the subscription lifetime.
        let status = unsafe { observer.add_notification(element, &notification, refcon) };
        if status == RawAxError::Success {
            registered.push(RegisteredNotification {
                element: element.clone(),
                notification,
            });
        }
    }
}

unsafe extern "C-unwind" fn observer_callback(
    _observer: NonNull<AXObserver>,
    _element: NonNull<AXUIElement>,
    notification: NonNull<CFString>,
    refcon: *mut c_void,
) {
    let Some(context_ptr) = NonNull::new(refcon.cast::<ObserverContext>()) else {
        return;
    };
    // SAFETY: `notification` is guaranteed valid by macOS for the duration of the callback.
    let name = unsafe { notification.as_ref() }.to_string();
    let Some(event) = classify_ax_notification(&name) else {
        return;
    };
    // SAFETY: `refcon` points to the live heap-allocated `ObserverContext` owned by
    // `AxEventSubscription`, which removes the run-loop source and drops `AXObserver`
    // before freeing the context. Clone the `Rc` and end the `&ObserverContext` borrow
    // before invoking the callback so a re-entrant drop of `AxEventSubscription` cannot
    // free the `RefCell` while `RefMut` is live.
    let callback = Rc::clone(&unsafe { context_ptr.as_ref() }.callback);
    if let Ok(mut cb) = callback.try_borrow_mut() {
        cb(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_supported_ax_notifications() {
        assert_eq!(
            classify_ax_notification("AXMoved"),
            Some(AxFieldEvent::MovedOrResized)
        );
        assert_eq!(
            classify_ax_notification("AXWindowResized"),
            Some(AxFieldEvent::MovedOrResized)
        );
        assert_eq!(
            classify_ax_notification("AXLayoutChanged"),
            Some(AxFieldEvent::MovedOrResized)
        );
        assert_eq!(
            classify_ax_notification("AXValueChanged"),
            Some(AxFieldEvent::ValueChanged)
        );
        assert_eq!(
            classify_ax_notification("AXFocusedUIElementChanged"),
            Some(AxFieldEvent::FocusChanged)
        );
        assert_eq!(
            classify_ax_notification("AXUIElementDestroyed"),
            Some(AxFieldEvent::ElementDestroyed)
        );
        assert_eq!(
            classify_ax_notification("AXWindowMiniaturized"),
            Some(AxFieldEvent::ElementDestroyed)
        );
        assert_eq!(classify_ax_notification("AXUnknownEvent"), None);
    }
}
