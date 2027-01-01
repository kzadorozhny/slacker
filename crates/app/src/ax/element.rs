//! Safe wrappers over `objc2-application-services` `AXUIElement` and `AXValue`.

use std::ptr::{self, NonNull};

use objc2_application_services::{
    AXError as RawAxError, AXIsProcessTrusted, AXIsProcessTrustedWithOptions, AXUIElement, AXValue,
    AXValueType, kAXTrustedCheckOptionPrompt,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRange, CFRetained, CFString, CFType, CFURL,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::ax::geometry::Rect;

/// Default IPC messaging timeout applied to newly attached application elements.
const MESSAGING_TIMEOUT_SECS: f32 = 2.0;

/// Returns `true` if this process currently holds macOS Accessibility trust.
pub(crate) fn is_trusted() -> bool {
    // SAFETY: `AXIsProcessTrusted` has no preconditions and takes no arguments.
    unsafe { AXIsProcessTrusted() }
}

/// Checks Accessibility trust and asks macOS to display the system prompt if missing.
#[expect(
    dead_code,
    reason = "wired into Settings Permissions pane in slacker-fgz"
)]
pub(crate) fn prompt_for_trust() -> bool {
    // SAFETY: reading the extern static Core Foundation string constant.
    let prompt_key = unsafe { kAXTrustedCheckOptionPrompt };
    let options = CFDictionary::from_slices(&[prompt_key], &[CFBoolean::new(true)]);
    // SAFETY: `options` is a live CFDictionary for the duration of the call.
    unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) }
}

/// Creates an `AXUIElement` for `pid` with a bounded messaging timeout.
pub(crate) fn app_element(pid: i32) -> CFRetained<AXUIElement> {
    // SAFETY: `AXUIElementCreateApplication` accepts any PID and returns a retained handle.
    let element = unsafe { AXUIElement::new_application(pid) };
    // SAFETY: `element` is valid and setting a timeout has no aliasing preconditions.
    let _ = unsafe { element.set_messaging_timeout(MESSAGING_TIMEOUT_SECS) };
    element
}

/// Copies a named attribute value from `element`.
pub(crate) fn copy_attr(
    element: &AXUIElement,
    name: &str,
) -> Result<CFRetained<CFType>, RawAxError> {
    let attribute = CFString::from_str(name);
    let mut out: *const CFType = ptr::null();
    // SAFETY: `out` is a valid out-pointer and `attribute` outlives the call.
    let status = unsafe { element.copy_attribute_value(&attribute, NonNull::from(&mut out)) };
    if status != RawAxError::Success {
        return Err(status);
    }
    let raw = NonNull::new(out.cast_mut()).ok_or(RawAxError::NoValue)?;
    // SAFETY: Core Foundation's Copy rule hands back a retained object that we now own.
    Ok(unsafe { CFRetained::from_raw(raw) })
}

/// Copies a named parameterized attribute value from `element`.
pub(crate) fn copy_param(
    element: &AXUIElement,
    name: &str,
    parameter: &CFType,
) -> Result<CFRetained<CFType>, RawAxError> {
    let attribute = CFString::from_str(name);
    let mut out: *const CFType = ptr::null();
    // SAFETY: `out` is a valid out-pointer and all references outlive the call.
    let status = unsafe {
        element.copy_parameterized_attribute_value(&attribute, parameter, NonNull::from(&mut out))
    };
    if status != RawAxError::Success {
        return Err(status);
    }
    let raw = NonNull::new(out.cast_mut()).ok_or(RawAxError::NoValue)?;
    // SAFETY: Core Foundation's Copy rule hands back a retained object that we now own.
    Ok(unsafe { CFRetained::from_raw(raw) })
}

/// Writes `value` to a named attribute on `element`.
pub(crate) fn set_attr(element: &AXUIElement, name: &str, value: &CFType) -> RawAxError {
    let attribute = CFString::from_str(name);
    // SAFETY: both references are valid for the duration of the call.
    unsafe { element.set_attribute_value(&attribute, value) }
}

/// Queries whether `name` is reported settable on `element`.
pub(crate) fn is_settable(element: &AXUIElement, name: &str) -> Result<bool, RawAxError> {
    let attribute = CFString::from_str(name);
    let mut settable = 0;
    // SAFETY: `settable` is a valid out-pointer for the duration of the call.
    let status = unsafe { element.is_attribute_settable(&attribute, NonNull::from(&mut settable)) };
    if status == RawAxError::Success {
        Ok(settable != 0)
    } else {
        Err(status)
    }
}

/// Reads a string attribute if present and typed as `CFString`.
pub(crate) fn text_attr(element: &AXUIElement, name: &str) -> Option<String> {
    copy_attr(element, name)
        .ok()?
        .downcast::<CFString>()
        .ok()
        .map(|s| s.to_string())
}

/// Reads a URL attribute if present, accepting either `CFURL` or `CFString`.
pub(crate) fn url_attr(element: &AXUIElement, name: &str) -> Option<String> {
    let value = copy_attr(element, name).ok()?;
    if let Some(url) = value.downcast_ref::<CFURL>() {
        return Some(url.string().to_string());
    }
    value
        .downcast_ref::<CFString>()
        .map(std::string::ToString::to_string)
}

/// Reads a boolean attribute if present and typed as `CFBoolean`.
pub(crate) fn bool_attr(element: &AXUIElement, name: &str) -> Result<bool, RawAxError> {
    let value = copy_attr(element, name)?;
    value
        .downcast_ref::<CFBoolean>()
        .map(CFBoolean::value)
        .ok_or(RawAxError::NoValue)
}

/// Reads an integer attribute if present and typed as `CFNumber`.
pub(crate) fn i64_attr(element: &AXUIElement, name: &str) -> Option<i64> {
    copy_attr(element, name)
        .ok()?
        .downcast_ref::<CFNumber>()
        .and_then(CFNumber::as_i64)
}

/// Returns the length of an array attribute (e.g. `AXDOMClassList`), or `0` if absent.
pub(crate) fn array_len_attr(element: &AXUIElement, name: &str) -> usize {
    copy_attr(element, name)
        .ok()
        .and_then(|value| value.downcast_ref::<CFArray>().map(CFArray::len))
        .unwrap_or(0)
}

/// Reads a string array attribute (e.g. `AXDOMClassList`), ignoring non-string entries.
pub(crate) fn string_array_attr(element: &AXUIElement, name: &str) -> Vec<String> {
    let Ok(value) = copy_attr(element, name) else {
        return Vec::new();
    };
    let Ok(array) = value.downcast::<CFArray>() else {
        return Vec::new();
    };
    // SAFETY: Core Foundation arrays returned by AX attributes contain CF objects;
    // each element is runtime-checked via `downcast::<CFString>()` below.
    let array: CFRetained<CFArray<CFType>> = unsafe { CFRetained::cast_unchecked(array) };
    (0..array.len())
        .filter_map(|index| array.get(index)?.downcast::<CFString>().ok())
        .map(|s| s.to_string())
        .collect()
}

/// Reads a child-element attribute as an `AXUIElement`.
pub(crate) fn element_attr(element: &AXUIElement, name: &str) -> Option<CFRetained<AXUIElement>> {
    copy_attr(element, name)
        .ok()?
        .downcast::<AXUIElement>()
        .ok()
}

/// Returns the `AXParent` of `element`, if readable.
pub(crate) fn parent(element: &AXUIElement) -> Option<CFRetained<AXUIElement>> {
    element_attr(element, "AXParent")
}

/// Returns the `AXChildren` of `element` as owned handles.
pub(crate) fn children(element: &AXUIElement) -> Vec<CFRetained<AXUIElement>> {
    let Ok(value) = copy_attr(element, "AXChildren") else {
        return Vec::new();
    };
    let Ok(array) = value.downcast::<CFArray>() else {
        return Vec::new();
    };
    // SAFETY: Core Foundation arrays returned by `AXChildren` contain CF objects;
    // each element is runtime-checked via `downcast::<AXUIElement>()` below.
    let array: CFRetained<CFArray<CFType>> = unsafe { CFRetained::cast_unchecked(array) };
    (0..array.len())
        .filter_map(|index| array.get(index)?.downcast::<AXUIElement>().ok())
        .collect()
}

/// Reads `AXSelectedTextRange` as `(location, length)` in UTF-16 code units.
pub(crate) fn selected_range(element: &AXUIElement) -> Option<(usize, usize)> {
    copy_attr(element, "AXSelectedTextRange")
        .ok()
        .and_then(cf_range)
}

/// Extracts `(location, length)` from an `AXValue` holding a `CFRange`.
fn cf_range(value: CFRetained<CFType>) -> Option<(usize, usize)> {
    let value = value.downcast::<AXValue>().ok()?;
    let mut range = CFRange {
        location: 0,
        length: 0,
    };
    // SAFETY: `range` is a live `CFRange` buffer matching `AXValueType::CFRange`.
    let ok = unsafe { value.value(AXValueType::CFRange, NonNull::from(&mut range).cast()) };
    if !ok {
        return None;
    }
    let location = usize::try_from(range.location).ok()?;
    let length = usize::try_from(range.length).ok()?;
    Some((location, length))
}

/// Sets `AXSelectedTextRange` to `(location, length)` in editor offsets.
pub(crate) fn select_range(element: &AXUIElement, location: usize, length: usize) -> RawAxError {
    let (Ok(location), Ok(length)) = (isize::try_from(location), isize::try_from(length)) else {
        return RawAxError::IllegalArgument;
    };
    let mut range = CFRange { location, length };
    // SAFETY: `range` is a live `CFRange` matching `AXValueType::CFRange`.
    let value = unsafe { AXValue::new(AXValueType::CFRange, NonNull::from(&mut range).cast()) };
    value.map_or(RawAxError::Failure, |val| {
        set_attr(element, "AXSelectedTextRange", &val)
    })
}

/// Reads an element's screen frame in CoreGraphics top-left coordinates.
///
/// Prefers `AXFrame`, falling back to `AXPosition` + `AXSize`.
pub(crate) fn element_frame(element: &AXUIElement) -> Option<Rect> {
    if let Ok(value) = copy_attr(element, "AXFrame")
        && let Some(rect) = ax_rect_value(&value)
    {
        return Rect::from_cg(
            rect.origin.x,
            rect.origin.y,
            rect.size.width,
            rect.size.height,
        );
    }
    let pos_val = copy_attr(element, "AXPosition").ok()?;
    let size_val = copy_attr(element, "AXSize").ok()?;
    let pos = ax_point_value(&pos_val)?;
    let size = ax_size_value(&size_val)?;
    Rect::from_cg(pos.x, pos.y, size.width, size.height)
}

pub(super) fn ax_rect_value(value: &CFType) -> Option<NSRect> {
    let ax_value = value.downcast_ref::<AXValue>()?;
    let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
    // SAFETY: `NSRect` is a type alias for `CGRect`, matching `AXValueType::CGRect`.
    let ok = unsafe { ax_value.value(AXValueType::CGRect, NonNull::from(&mut rect).cast()) };
    ok.then_some(rect)
}

fn ax_point_value(value: &CFType) -> Option<NSPoint> {
    let ax_value = value.downcast_ref::<AXValue>()?;
    let mut point = NSPoint::new(0.0, 0.0);
    // SAFETY: `NSPoint` is a type alias for `CGPoint`, matching `AXValueType::CGPoint`.
    let ok = unsafe { ax_value.value(AXValueType::CGPoint, NonNull::from(&mut point).cast()) };
    ok.then_some(point)
}

fn ax_size_value(value: &CFType) -> Option<NSSize> {
    let ax_value = value.downcast_ref::<AXValue>()?;
    let mut size = NSSize::new(0.0, 0.0);
    // SAFETY: `NSSize` is a type alias for `CGSize`, matching `AXValueType::CGSize`.
    let ok = unsafe { ax_value.value(AXValueType::CGSize, NonNull::from(&mut size).cast()) };
    ok.then_some(size)
}

/// Formats an `AXError` code with its symbolic name for diagnostics.
pub(crate) fn error_name(status: RawAxError) -> String {
    let name = match status {
        RawAxError::Success => "Success",
        RawAxError::Failure => "Failure",
        RawAxError::IllegalArgument => "IllegalArgument",
        RawAxError::InvalidUIElement => "InvalidUIElement",
        RawAxError::CannotComplete => "CannotComplete",
        RawAxError::AttributeUnsupported => "AttributeUnsupported",
        RawAxError::ActionUnsupported => "ActionUnsupported",
        RawAxError::NotImplemented => "NotImplemented",
        RawAxError::APIDisabled => "APIDisabled",
        RawAxError::NoValue => "NoValue",
        RawAxError::NotEnoughPrecision => "NotEnoughPrecision",
        _ => "other",
    };
    format!("{name} ({})", status.0)
}
