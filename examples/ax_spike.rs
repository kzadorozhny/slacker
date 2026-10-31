//! Spike: can Slacker read and write the Slack composer through the Accessibility API, and does a
//! Carbon hotkey register and fire?
//!
//! ```text
//! cargo run --example ax_spike -- probe
//! cargo run --example ax_spike -- inspect
//! cargo run --example ax_spike -- read
//! cargo run --example ax_spike -- write <ax-value|selection|select-all> <text>
//! cargo run --example ax_spike -- hotkey [ctrl-opt-g|cmd-space] [seconds]
//! ```
//!
//! The terminal that runs this needs the Accessibility permission. Every command that touches the
//! composer prints a countdown so there is time to click into it first.

use std::env;
use std::ffi::c_void;
use std::process::ExitCode;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_application_services::{
    AXError, AXIsProcessTrustedWithOptions, AXUIElement, AXValue, AXValueType,
    kAXTrustedCheckOptionPrompt,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFRange, CFRetained, CFRunLoop, CFString, CFType, Type,
    kCFRunLoopDefaultMode,
};
use objc2_foundation::NSString;

const SLACK_BUNDLE_ID: &str = "com.tinyspeck.slackmacgap";

/// Roles the composer can have. Slack's composer is expected to be an `AXTextArea`.
const TEXT_ROLES: [&str; 2] = ["AXTextArea", "AXTextField"];

const DEFAULT_COUNTDOWN_SECS: u64 = 5;
const WALK_DEPTH: usize = 12;
const PROBE_DEPTH: usize = 25;
const NODE_BUDGET: usize = 4000;
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

type Result<T> = std::result::Result<T, String>;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let outcome = match args.as_slice() {
        ["probe"] => probe(),
        ["inspect"] => inspect(),
        ["read"] => read(),
        ["write", method, text] => write(method, text),
        ["hotkey"] => hotkey("ctrl-opt-g", 20),
        ["hotkey", combo] => hotkey(combo, 20),
        ["hotkey", combo, secs] => secs
            .parse()
            .map_err(|err| format!("seconds: {err}"))
            .and_then(|secs| hotkey(combo, secs)),
        _ => Err("usage: probe | inspect | read | write <ax-value|selection|select-all> <text> | hotkey [combo] [seconds]".into()),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            println!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------------------------

/// Non-interactive: trust, frontmost app agreement, and how long the text area takes to appear.
fn probe() -> Result<()> {
    let slack = attach_slack()?;

    println!("frontmost per NSWorkspace: {}", frontmost_bundle_id());
    println!(
        "focused app per AX: {}",
        focused_app_pid().map_or("none".into(), |p| p.to_string())
    );

    // Only AXTextArea counts here: Slack's search field is an AXTextField and is always exposed.
    let mut budget = NODE_BUDGET;
    let before = find_text_input(&slack, &["AXTextArea"], PROBE_DEPTH, &mut budget);
    println!(
        "text area before enabling: {} (nodes visited: {})",
        before.map_or("none", |_| "found"),
        NODE_BUDGET - budget
    );

    let started = Instant::now();
    println!(
        "AXManualAccessibility = true -> {}",
        set_manual_accessibility(&slack, "AXManualAccessibility")
    );
    while started.elapsed() < PROBE_TIMEOUT {
        let mut budget = NODE_BUDGET;
        if let Some(found) = find_text_input(&slack, &["AXTextArea"], PROBE_DEPTH, &mut budget) {
            println!(
                "text input appeared after {:.2?} (nodes visited: {})",
                started.elapsed(),
                NODE_BUDGET - budget
            );
            dump(&found);
            return Ok(());
        }
        thread::sleep(Duration::from_millis(250));
    }
    println!("no text input after {PROBE_TIMEOUT:?}; trying AXEnhancedUserInterface");
    println!(
        "AXEnhancedUserInterface = true -> {}",
        set_manual_accessibility(&slack, "AXEnhancedUserInterface")
    );
    thread::sleep(Duration::from_secs(5));
    let mut budget = NODE_BUDGET;
    match find_text_input(&slack, &["AXTextArea"], PROBE_DEPTH, &mut budget) {
        Some(found) => dump(&found),
        None => println!(
            "still no text input (nodes visited: {})",
            NODE_BUDGET - budget
        ),
    }
    Ok(())
}

fn inspect() -> Result<()> {
    let composer = open_composer()?;
    dump(&composer);
    Ok(())
}

/// Reads the text and the selection twice, a second apart, and reports whether the reads match.
fn read() -> Result<()> {
    let composer = open_composer()?;
    let first = snapshot(&composer);
    println!("read 1: {first:?}");
    thread::sleep(Duration::from_secs(1));
    let second = snapshot(&composer);
    println!("read 2: {second:?}");
    println!("identical: {}", first == second);
    Ok(())
}

fn write(method: &str, text: &str) -> Result<()> {
    let composer = open_composer()?;
    let original = snapshot(&composer);
    println!("before: {original:?}");

    let cf_text = CFString::from_str(text);
    let mut expected = text.to_owned();
    match method {
        "splice" => {
            let (location, length) =
                selected_range(&composer).ok_or("no readable AXSelectedTextRange")?;
            let mut units: Vec<u16> = original.value.encode_utf16().collect();
            let end = (location + length).min(units.len());
            let replacement: Vec<u16> = text.encode_utf16().collect();
            let caret = location + replacement.len();
            units.splice(location.min(end)..end, replacement);
            expected = String::from_utf16(&units).map_err(|err| err.to_string())?;
            report(
                "set AXValue (spliced)",
                set_attr(&composer, "AXValue", &CFString::from_str(&expected)),
            );
            report(
                "set AXSelectedTextRange (caret)",
                select_range(&composer, caret, 0),
            );
        }
        "ax-value" => report("set AXValue", set_attr(&composer, "AXValue", &cf_text)),
        "selection" => report(
            "set AXSelectedText",
            set_attr(&composer, "AXSelectedText", &cf_text),
        ),
        "select-all" => {
            let length = original.value.encode_utf16().count();
            report(
                "set AXSelectedTextRange (all)",
                select_range(&composer, 0, length),
            );
            report(
                "set AXSelectedText",
                set_attr(&composer, "AXSelectedText", &cf_text),
            );
        }
        other => return Err(format!("unknown write method {other:?}")),
    }

    thread::sleep(Duration::from_millis(300));
    let after = snapshot(&composer);
    println!("after:  {after:?}");
    println!(
        "read-back equals expected text: {}",
        after.value == expected
    );
    println!(
        "Now judge the real editor state: look at the field, press cmd-Z, press Enter in the self-DM."
    );
    Ok(())
}

/// Registers a Carbon hotkey and logs how often the handler fires.
fn hotkey(combo: &str, seconds: u64) -> Result<()> {
    let (key_code, modifiers) = match combo {
        "ctrl-opt-g" => (KEY_G, CONTROL_KEY | OPTION_KEY),
        "cmd-space" => (KEY_SPACE, COMMAND_KEY),
        other => return Err(format!("unknown combo {other:?}")),
    };

    let spec = EventTypeSpec {
        event_class: EVENT_CLASS_KEYBOARD,
        event_kind: EVENT_HOT_KEY_PRESSED,
    };
    // SAFETY: no preconditions; returns the process-wide event target.
    let target = unsafe { GetApplicationEventTarget() };
    let mut handler_ref: *mut c_void = ptr::null_mut();
    // SAFETY: `spec` and `handler_ref` outlive the call, and the handler matches EventHandlerUPP.
    let status = unsafe {
        InstallEventHandler(
            target,
            on_hot_key,
            1,
            &raw const spec,
            ptr::null_mut(),
            &raw mut handler_ref,
        )
    };
    println!("InstallEventHandler -> {status}");

    let mut hot_key_ref: *mut c_void = ptr::null_mut();
    let id = EventHotKeyID {
        signature: u32::from_be_bytes(*b"slkr"),
        id: 1,
    };
    // SAFETY: `hot_key_ref` outlives the call; the target comes from GetApplicationEventTarget.
    let status =
        unsafe { RegisterEventHotKey(key_code, modifiers, id, target, 0, &raw mut hot_key_ref) };
    println!("RegisterEventHotKey({combo}) -> {status} (0 = registered)");
    if status != 0 {
        return Ok(());
    }

    let deadline = Instant::now() + Duration::from_secs(seconds);
    if env::var("SPIKE_PUMP").is_ok_and(|pump| pump == "carbon") {
        println!("press {combo} within {seconds}s (Carbon event pump)");
        pump_carbon(deadline);
    } else {
        println!("press {combo} within {seconds}s (CFRunLoop pump)");
        pump_cf_run_loop(deadline);
    }
    println!(
        "handler fired {} time(s)",
        HOT_KEY_PRESSES.load(Ordering::Relaxed)
    );
    // SAFETY: `hot_key_ref` came from a successful RegisterEventHotKey.
    let status = unsafe { UnregisterEventHotKey(hot_key_ref) };
    println!("UnregisterEventHotKey -> {status}");
    Ok(())
}

fn pump_cf_run_loop(deadline: Instant) {
    while Instant::now() < deadline {
        // SAFETY: reading the extern static mode constant.
        let mode = unsafe { kCFRunLoopDefaultMode };
        CFRunLoop::run_in_mode(mode, 0.25, false);
        thread::sleep(Duration::from_millis(50));
    }
}

/// Pulls events off the Carbon queue and dispatches them, as `RunApplicationEventLoop` would.
fn pump_carbon(deadline: Instant) {
    // SAFETY: no preconditions; returns the process-wide dispatcher target.
    let dispatcher = unsafe { GetEventDispatcherTarget() };
    while Instant::now() < deadline {
        let mut event: *mut c_void = ptr::null_mut();
        // SAFETY: `event` outlives the call; a null type list accepts any event.
        let status = unsafe { ReceiveNextEvent(0, ptr::null(), 0.25, 1, &raw mut event) };
        if status == 0 && !event.is_null() {
            // SAFETY: `event` came from ReceiveNextEvent and is released right after.
            let _ = unsafe { SendEventToEventTarget(event, dispatcher) };
            // SAFETY: `event` is a live EventRef owned by us.
            unsafe { ReleaseEvent(event) };
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Slack and composer lookup
// ---------------------------------------------------------------------------------------------

/// Checks the Accessibility grant (prompting if missing) and returns Slack's application element.
fn attach_slack() -> Result<CFRetained<AXUIElement>> {
    // SAFETY: reading the extern static key constant.
    let prompt_key = unsafe { kAXTrustedCheckOptionPrompt };
    let options = CFDictionary::from_slices(&[prompt_key], &[CFBoolean::new(true)]);
    // SAFETY: `options` is a valid dictionary for the duration of the call.
    let trusted = unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) };
    println!("AXIsProcessTrusted: {trusted}");
    if !trusted {
        return Err("grant Accessibility to this terminal in System Settings, then rerun".into());
    }

    let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(
        SLACK_BUNDLE_ID,
    ));
    let app = apps.firstObject().ok_or("Slack is not running")?;
    let pid = app.processIdentifier();
    println!("Slack pid {pid}");

    // SAFETY: any pid is accepted; the call only wraps it in an element.
    let element = unsafe { AXUIElement::new_application(pid) };
    // SAFETY: plain setter on a valid element.
    let status = unsafe { element.set_messaging_timeout(2.0) };
    println!("AXUIElementSetMessagingTimeout -> {}", error_name(status));
    Ok(element)
}

/// Sets the switch that makes Chromium expose its accessibility tree, and names the result.
fn set_manual_accessibility(slack: &AXUIElement, attribute: &str) -> String {
    error_name(set_attr(slack, attribute, CFBoolean::new(true)))
}

/// Attaches to Slack, enables its tree, waits for the user to focus the composer, and finds it.
fn open_composer() -> Result<CFRetained<AXUIElement>> {
    let slack = attach_slack()?;
    println!(
        "AXManualAccessibility = true -> {}",
        set_manual_accessibility(&slack, "AXManualAccessibility")
    );

    let countdown = env::var("SPIKE_COUNTDOWN")
        .ok()
        .and_then(|secs| secs.parse().ok())
        .unwrap_or(DEFAULT_COUNTDOWN_SECS);
    for left in (1..=countdown).rev() {
        println!("click into the Slack composer ({left}s)");
        thread::sleep(Duration::from_secs(1));
    }

    println!("frontmost per NSWorkspace: {}", frontmost_bundle_id());
    println!(
        "focused app pid per AX: {}",
        focused_app_pid().map_or("none".into(), |pid| pid.to_string())
    );
    let focused = element_attr(&slack, "AXFocusedUIElement");
    println!(
        "focused element role: {}",
        focused
            .as_ref()
            .map_or("none".into(), |el| text_attr(el, "AXRole")
                .unwrap_or_default())
    );
    let mut budget = NODE_BUDGET;
    let from_focus = focused
        .as_ref()
        .and_then(|el| find_text_input(el, &TEXT_ROLES, WALK_DEPTH, &mut budget));
    let composer = from_focus.or_else(|| {
        println!("focus read did not lead to a text input; walking from AXFocusedWindow");
        let window = element_attr(&slack, "AXFocusedWindow")?;
        find_text_input(&window, &TEXT_ROLES, WALK_DEPTH, &mut budget)
    });
    composer.ok_or_else(|| "no text input found; run probe first".to_string())
}

fn frontmost_bundle_id() -> String {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .and_then(|app| app.bundleIdentifier())
        .map_or_else(|| "none".into(), |id| id.to_string())
}

fn focused_app_pid() -> Option<i32> {
    // SAFETY: creates the system-wide element; no preconditions.
    let system = unsafe { AXUIElement::new_system_wide() };
    let app = element_attr(&system, "AXFocusedApplication")?;
    let mut pid = 0;
    // SAFETY: `pid` outlives the call.
    let status = unsafe { app.pid(NonNull::from(&mut pid)) };
    (status == AXError::Success).then_some(pid)
}

/// Depth-first search for the first text input that is not a secure field.
fn find_text_input(
    root: &AXUIElement,
    roles: &[&str],
    depth: usize,
    budget: &mut usize,
) -> Option<CFRetained<AXUIElement>> {
    if *budget == 0 {
        return None;
    }
    *budget -= 1;

    let role = text_attr(root, "AXRole").unwrap_or_default();
    let secure = text_attr(root, "AXSubrole").is_some_and(|subrole| subrole == "AXSecureTextField");
    if roles.contains(&role.as_str()) && !secure {
        return Some(root.retain());
    }
    if depth == 0 {
        return None;
    }
    children(root)
        .iter()
        .find_map(|child| find_text_input(child, roles, depth - 1, budget))
}

fn children(element: &AXUIElement) -> Vec<CFRetained<AXUIElement>> {
    let Ok(value) = copy_attr(element, "AXChildren") else {
        return Vec::new();
    };
    let Ok(array) = value.downcast::<CFArray>() else {
        return Vec::new();
    };
    // SAFETY: AXChildren is an array of AXUIElement.
    let array: CFRetained<CFArray<AXUIElement>> = unsafe { CFRetained::cast_unchecked(array) };
    (0..array.len())
        .filter_map(|index| array.get(index))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Attribute helpers
// ---------------------------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    value: String,
    selected_text: String,
    selected_range: String,
}

fn snapshot(element: &AXUIElement) -> Snapshot {
    Snapshot {
        value: text_attr(element, "AXValue").unwrap_or_else(|| "<unreadable>".into()),
        selected_text: text_attr(element, "AXSelectedText")
            .unwrap_or_else(|| "<unreadable>".into()),
        selected_range: copy_attr(element, "AXSelectedTextRange")
            .map_or_else(error_name, |range| format!("{range:?}")),
    }
}

fn dump(element: &AXUIElement) {
    for name in [
        "AXRole",
        "AXSubrole",
        "AXRoleDescription",
        "AXDescription",
        "AXPlaceholderValue",
        "AXNumberOfCharacters",
        "AXSelectedTextRange",
        "AXValue",
        "AXSelectedText",
    ] {
        match copy_attr(element, name) {
            Ok(value) => println!("{name}: {value:?}"),
            Err(err) => println!("{name}: {}", error_name(err)),
        }
    }
    let exact = text_attr(element, "AXValue");
    println!(
        "AXValue as Rust string: {exact:?} (utf16 units: {})",
        exact.as_ref().map_or(0, |text| text.encode_utf16().count())
    );
    for name in ["AXValue", "AXSelectedText", "AXSelectedTextRange"] {
        println!("{name} settable: {}", is_settable(element, name));
    }
}

fn copy_attr(
    element: &AXUIElement,
    name: &str,
) -> std::result::Result<CFRetained<CFType>, AXError> {
    let attribute = CFString::from_str(name);
    let mut out: *const CFType = ptr::null();
    // SAFETY: `out` is a valid out-pointer for the duration of the call.
    let status = unsafe { element.copy_attribute_value(&attribute, NonNull::from(&mut out)) };
    if status != AXError::Success {
        return Err(status);
    }
    let raw = NonNull::new(out.cast_mut()).ok_or(AXError::NoValue)?;
    // SAFETY: the Copy rule hands back a retained object that we now own.
    Ok(unsafe { CFRetained::from_raw(raw) })
}

fn text_attr(element: &AXUIElement, name: &str) -> Option<String> {
    let value = copy_attr(element, name).ok()?;
    value
        .downcast::<CFString>()
        .ok()
        .map(|string| string.to_string())
}

fn element_attr(element: &AXUIElement, name: &str) -> Option<CFRetained<AXUIElement>> {
    copy_attr(element, name)
        .ok()?
        .downcast::<AXUIElement>()
        .ok()
}

fn set_attr(element: &AXUIElement, name: &str, value: &CFType) -> AXError {
    let attribute = CFString::from_str(name);
    // SAFETY: both references are valid for the duration of the call.
    unsafe { element.set_attribute_value(&attribute, value) }
}

fn is_settable(element: &AXUIElement, name: &str) -> String {
    let attribute = CFString::from_str(name);
    let mut settable = 0;
    // SAFETY: `settable` outlives the call.
    let status = unsafe { element.is_attribute_settable(&attribute, NonNull::from(&mut settable)) };
    if status == AXError::Success {
        (settable != 0).to_string()
    } else {
        error_name(status)
    }
}

/// The selection as (location, length) in UTF-16 units.
fn selected_range(element: &AXUIElement) -> Option<(usize, usize)> {
    let value = copy_attr(element, "AXSelectedTextRange")
        .ok()?
        .downcast::<AXValue>()
        .ok()?;
    let mut range = CFRange {
        location: 0,
        length: 0,
    };
    // SAFETY: `range` is a CFRange and outlives the call.
    let ok = unsafe { value.value(AXValueType::CFRange, NonNull::from(&mut range).cast()) };
    ok.then(|| {
        (
            usize::try_from(range.location).ok(),
            usize::try_from(range.length).ok(),
        )
    })
    .and_then(|(location, length)| Some((location?, length?)))
}

fn select_range(element: &AXUIElement, location: usize, length: usize) -> AXError {
    let (Ok(location), Ok(length)) = (isize::try_from(location), isize::try_from(length)) else {
        return AXError::IllegalArgument;
    };
    let mut range = CFRange { location, length };
    // SAFETY: `range` is a CFRange and outlives the call.
    let value = unsafe { AXValue::new(AXValueType::CFRange, NonNull::from(&mut range).cast()) };
    value.map_or(AXError::Failure, |value| {
        set_attr(element, "AXSelectedTextRange", &value)
    })
}

fn report(what: &str, status: AXError) {
    println!("{what} -> {}", error_name(status));
}

fn error_name(status: AXError) -> String {
    let name = match status {
        AXError::Success => "Success",
        AXError::Failure => "Failure",
        AXError::IllegalArgument => "IllegalArgument",
        AXError::InvalidUIElement => "InvalidUIElement",
        AXError::CannotComplete => "CannotComplete",
        AXError::AttributeUnsupported => "AttributeUnsupported",
        AXError::ActionUnsupported => "ActionUnsupported",
        AXError::NotImplemented => "NotImplemented",
        AXError::APIDisabled => "APIDisabled",
        AXError::NoValue => "NoValue",
        AXError::NotEnoughPrecision => "NotEnoughPrecision",
        _ => "other",
    };
    format!("{name} ({})", status.0)
}

// ---------------------------------------------------------------------------------------------
// Carbon hotkeys (objc2 has no wrapper for these)
// ---------------------------------------------------------------------------------------------

const EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const EVENT_HOT_KEY_PRESSED: u32 = 5;
const KEY_G: u32 = 5;
const KEY_SPACE: u32 = 49;
const COMMAND_KEY: u32 = 1 << 8;
const OPTION_KEY: u32 = 1 << 11;
const CONTROL_KEY: u32 = 1 << 12;

static HOT_KEY_PRESSES: AtomicU32 = AtomicU32::new(0);

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

type EventHandler =
    extern "C" fn(call_ref: *mut c_void, event: *mut c_void, user_data: *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: EventHandler,
        type_count: u32,
        types: *const EventTypeSpec,
        user_data: *mut c_void,
        handler_ref: *mut *mut c_void,
    ) -> i32;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyID,
        target: *mut c_void,
        options: u32,
        hot_key_ref: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(hot_key_ref: *mut c_void) -> i32;
    fn GetEventDispatcherTarget() -> *mut c_void;
    fn ReceiveNextEvent(
        type_count: u32,
        types: *const EventTypeSpec,
        timeout_secs: f64,
        pull_event: u8,
        event: *mut *mut c_void,
    ) -> i32;
    fn SendEventToEventTarget(event: *mut c_void, target: *mut c_void) -> i32;
    fn ReleaseEvent(event: *mut c_void);
}

extern "C" fn on_hot_key(
    _call_ref: *mut c_void,
    _event: *mut c_void,
    _user_data: *mut c_void,
) -> i32 {
    let count = HOT_KEY_PRESSES.fetch_add(1, Ordering::Relaxed) + 1;
    println!(
        "hotkey handler fired (#{count}), frontmost: {}",
        frontmost_bundle_id()
    );
    0
}
