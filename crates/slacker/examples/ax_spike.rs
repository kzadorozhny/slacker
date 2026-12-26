//! Spike: can Slacker read and write the Slack composer through the Accessibility API, and does a
//! Carbon hotkey register and fire? The second half probes the rich text editor: what the AX tree
//! exposes about mentions, emoji and links, and what Slack puts on the pasteboard.
//!
//! ```text
//! cargo run --example ax_spike -- [options] probe
//! cargo run --example ax_spike -- inspect
//! cargo run --example ax_spike -- read
//! cargo run --example ax_spike -- write <ax-value|selection|select-all|splice> <text>
//! cargo run --example ax_spike -- hotkey [ctrl-opt-g|cmd-space] [seconds]
//! cargo run --example ax_spike -- structure
//! cargo run --example ax_spike -- delta
//! cargo run --example ax_spike -- offsets
//! cargo run --example ax_spike -- markers
//! cargo run --example ax_spike -- patch <corrected text>
//! cargo run --example ax_spike -- patch-keys <corrected text>
//! cargo run --example ax_spike -- patch-ax <corrected text>
//! cargo run --example ax_spike -- patch-markers <corrected text>
//! cargo run --example ax_spike -- patch-markers-paste <corrected text>
//! cargo run --example ax_spike -- delta-edit <corrected plain text>
//! cargo run --example ax_spike -- menu [paste]
//! ```
//!
//! The terminal that runs this needs the Accessibility permission. Every command that touches the
//! composer prints a countdown so there is time to click into it first. `delta` posts cmd-A and
//! cmd-C to Slack and replaces the clipboard for a moment, then restores it.
//!
//! `patch-ax` and `patch-markers` retest the range-level `AXSelectedText` write that Grammarly is
//! reported to use: select the span (by `AXSelectedTextRange` or by text markers), wait for the
//! selection to settle, then set `AXSelectedText`. They post no keys and leave the clipboard alone.
//!
//! Options come before the subcommand (all optional; the defaults keep the behaviour of earlier
//! runs). Everything from the first argument that does not start with `--` is the subcommand and
//! its arguments, so a corrected text that starts with a dash is passed through untouched.
//!
//! - `--app <slack|claude|grok|bundle-id>`: app under test. Default `slack`.
//! - `--dry`: stop before anything is written.
//! - `--marker-cache`: `patch` with marker addressing builds the marker table once and reuses it
//!   for both passes. Default: rebuild it for every span.
//! - `--pass-one <select|verify|skip>`: `select` (default) selects each span; `verify` (marker
//!   addressing) reads the marker range's text without selecting; `skip` runs no pass one.
//! - `--delay-ms <n>`: `delta-edit` sleeps this long between the edit and the paste, so the
//!   composer can be changed by hand to test the text check. Default 0.
//! - `--paste-gap-ms <n>`: pass two sleeps this long after each applied span. Default 0.
//! - `--countdown <secs>`: seconds to wait for a click into the composer. Default 5.
//! - `--stay-front`: `menu background` leaves the app under test in front.
//! - `--hold-secs <n>`: `menu background` waits this many seconds before the presses so control
//!   and option can be held. Default 0.
//! - `--pump <cf|carbon>`: event pump `hotkey` runs while it waits. Default `cf`.

use std::collections::HashSet;
use std::env;
use std::ffi::c_void;
use std::process::ExitCode;
use std::ptr::{self, NonNull};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSApplicationActivationOptions, NSPasteboard, NSPasteboardItem, NSPasteboardWriting,
    NSRunningApplication, NSWorkspace,
};
use objc2_application_services::{
    AXError, AXIsProcessTrustedWithOptions, AXTextMarkerRange, AXUIElement, AXValue, AXValueType,
    kAXTrustedCheckOptionPrompt,
};
use objc2_core_foundation::{
    CFArray, CFAttributedString, CFBoolean, CFData, CFDictionary, CFMachPort, CFNumber, CFRange,
    CFRetained, CFRunLoop, CFString, CFType, Type, kCFRunLoopDefaultMode,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventSource, CGEventSourceStateID,
    CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
    CGKeyCode, CGPreflightPostEventAccess, CGRequestPostEventAccess,
};
use objc2_foundation::{NSArray, NSData, NSString};
use serde_json::Value;

const SLACK_BUNDLE_ID: &str = "com.tinyspeck.slackmacgap";
const CLAUDE_BUNDLE_ID: &str = "com.anthropic.claudefordesktop";
const GROK_BUNDLE_ID: &str = "com.todesktop.230313mzl4w4u92";

/// Bundle ID of the app under test (`--app`).
fn target_bundle_id() -> &'static str {
    &options().bundle_id
}

/// Event pump `hotkey` runs while it waits (`--pump`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pump {
    CfRunLoop,
    Carbon,
}

/// The command-line options in front of the subcommand.
#[derive(Debug, PartialEq, Eq)]
struct Options {
    /// Bundle ID of the app under test.
    bundle_id: String,
    /// Stop before anything is written.
    dry: bool,
    /// Build the marker table once for both passes of `patch`.
    marker_cache: bool,
    pass_one: PassOne,
    /// `delta-edit` sleeps this long between the edit and the paste.
    delay: Duration,
    /// Pass two sleeps this long after each applied span.
    paste_gap: Duration,
    /// Seconds to wait for a click into the composer.
    countdown_secs: u64,
    /// `menu background` leaves the app under test in front.
    stay_front: bool,
    /// `menu background` waits this many seconds before the presses.
    hold_secs: u64,
    pump: Pump,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            bundle_id: SLACK_BUNDLE_ID.to_owned(),
            dry: false,
            marker_cache: false,
            pass_one: PassOne::Select,
            delay: Duration::ZERO,
            paste_gap: Duration::ZERO,
            countdown_secs: DEFAULT_COUNTDOWN_SECS,
            stay_front: false,
            hold_secs: 0,
            pump: Pump::CfRunLoop,
        }
    }
}

/// Set once by `main`, after the arguments are parsed.
static OPTIONS: OnceLock<Options> = OnceLock::new();

fn options() -> &'static Options {
    OPTIONS
        .get()
        .expect("main stores the options before any command runs")
}

/// Splits the leading `--` options off `args`. The rest is the subcommand and its arguments,
/// returned untouched.
fn parse_options<'a>(args: &'a [&'a str]) -> Result<(Options, &'a [&'a str])> {
    let mut options = Options::default();
    let mut rest = args;
    while let [flag, tail @ ..] = rest {
        if !flag.starts_with("--") {
            break;
        }
        rest = tail;
        match *flag {
            "--dry" => options.dry = true,
            "--marker-cache" => options.marker_cache = true,
            "--stay-front" => options.stay_front = true,
            "--app" => {
                bundle_id_for(take_value(flag, &mut rest)?).clone_into(&mut options.bundle_id);
            }
            "--pass-one" => options.pass_one = PassOne::parse(take_value(flag, &mut rest)?)?,
            "--delay-ms" => options.delay = parse_millis(flag, take_value(flag, &mut rest)?)?,
            "--paste-gap-ms" => {
                options.paste_gap = parse_millis(flag, take_value(flag, &mut rest)?)?;
            }
            "--countdown" => {
                options.countdown_secs = parse_number(flag, take_value(flag, &mut rest)?)?;
            }
            "--hold-secs" => {
                options.hold_secs = parse_number(flag, take_value(flag, &mut rest)?)?;
            }
            "--pump" => options.pump = Pump::parse(take_value(flag, &mut rest)?)?,
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    Ok((options, rest))
}

/// The argument after `flag`, which `rest` loses.
fn take_value<'a>(flag: &str, rest: &mut &'a [&'a str]) -> Result<&'a str> {
    let [value, tail @ ..] = *rest else {
        return Err(format!("{flag}: missing value"));
    };
    *rest = tail;
    Ok(value)
}

/// `slack`, `claude` and `grok` name their bundle IDs; anything else is taken as a bundle ID.
fn bundle_id_for(app: &str) -> &str {
    match app {
        "slack" => SLACK_BUNDLE_ID,
        "claude" => CLAUDE_BUNDLE_ID,
        "grok" => GROK_BUNDLE_ID,
        other => other,
    }
}

fn parse_number(flag: &str, value: &str) -> Result<u64> {
    value
        .parse()
        .map_err(|_| format!("{flag}: expected a whole number, got {value:?}"))
}

fn parse_millis(flag: &str, value: &str) -> Result<Duration> {
    parse_number(flag, value).map(Duration::from_millis)
}

impl Pump {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "cf" => Ok(Self::CfRunLoop),
            "carbon" => Ok(Self::Carbon),
            other => Err(format!("--pump: expected cf or carbon, got {other:?}")),
        }
    }
}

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
    let (options, command) = match parse_options(&args) {
        Ok(parsed) => parsed,
        Err(message) => {
            println!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    OPTIONS
        .set(options)
        .expect("main is the only place that stores the options");
    let outcome = match command {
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
        ["caret", location] => caret(location),
        ["replace-range", start, length, text] => replace_range(start, length, text),
        ["structure"] => structure(),
        ["ax-caps"] => ax_caps(),
        ["child-write", idx, text] => child_write(idx, "AXValue", text),
        ["child-write", idx, attr, text] => child_write(idx, attr, text),
        ["rtf"] => rtf(),
        ["write-value", corrected] => write_value(corrected),
        ["delta"] => delta(Scope::Composer),
        ["delta-selection"] => delta(Scope::Selection),
        ["offsets"] => offsets(),
        ["markers"] => markers(),
        ["markers-all"] => markers_all(),
        ["patch", corrected] => patch(corrected, SpanWrite::Paste, Addressing::Range),
        ["patch-keys", corrected] => patch(corrected, SpanWrite::Keys, Addressing::Range),
        ["patch-ax", corrected] => patch(corrected, SpanWrite::SelectedText, Addressing::Range),
        ["patch-markers", corrected] => {
            patch(corrected, SpanWrite::SelectedText, Addressing::Marker)
        }
        ["patch-markers-paste", corrected] => {
            patch(corrected, SpanWrite::Paste, Addressing::Marker)
        }
        ["patch-caret-keys", corrected] => {
            patch(corrected, SpanWrite::CaretKeys, Addressing::Marker)
        }
        ["delta-edit", corrected] => delta_edit(corrected, Scope::Composer),
        ["delta-edit-selection", corrected] => delta_edit(corrected, Scope::Selection),
        ["menu"] => menu(MenuRun::Inspect),
        ["menu", "paste"] => menu(MenuRun::PressPaste),
        ["menu", "background"] => menu(MenuRun::Background),
        ["watch"] => watch(15),
        ["watch", secs] => secs
            .parse()
            .map_err(|err| format!("seconds: {err}"))
            .and_then(watch),
        _ => Err("usage: [--app <slack|claude|grok|bundle-id>] [--dry] [--marker-cache] [--pass-one select|verify|skip] [--delay-ms <n>] [--paste-gap-ms <n>] [--countdown <secs>] [--stay-front] [--hold-secs <n>] [--pump cf|carbon] <command>; commands: probe | inspect | read | write <ax-value|selection|select-all|splice> <text> | hotkey [combo] [seconds] | structure | ax-caps | child-write <idx> [attr] <text> | rtf | write-value <corrected> | delta | offsets | markers | patch <corrected> | patch-keys <corrected> | patch-ax <corrected> | patch-markers <corrected> | patch-markers-paste <corrected> | patch-caret-keys <corrected> | replace-range <start> <length> <text> | delta-edit <corrected> | delta-selection | delta-edit-selection <corrected> | menu [paste] | watch [seconds]".into()),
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

/// Sets a bare caret position, with no value write, and reads it back over time.
fn caret(location: &str) -> Result<()> {
    let location: usize = location.parse().map_err(|err| format!("location: {err}"))?;
    let composer = open_composer()?;
    println!("caret before: {:?}", selected_range(&composer));
    report(
        "set AXSelectedTextRange",
        select_range(&composer, location, 0),
    );
    for wait_ms in [0, 300, 1000] {
        thread::sleep(Duration::from_millis(wait_ms));
        println!("caret after +{wait_ms} ms: {:?}", selected_range(&composer));
    }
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
    match options().pump {
        Pump::Carbon => {
            println!("press {combo} within {seconds}s (Carbon event pump)");
            pump_carbon(deadline);
        }
        Pump::CfRunLoop => {
            println!("press {combo} within {seconds}s (CFRunLoop pump)");
            pump_cf_run_loop(deadline);
        }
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

/// Read-only: what the composer exposes about its rich parts, through the tree and the range and
/// text-marker attributes, and the protected ranges that follow from it.
fn structure() -> Result<()> {
    let composer = open_composer()?;
    let value = text_attr(&composer, "AXValue").unwrap_or_default();
    println!("AXValue: {value:?}");

    println!("-- composer subtree");
    let mut budget = TREE_BUDGET;
    dump_tree(&composer, 0, &mut budget);

    println!("-- attribute names: {}", names(&composer, NameList::Plain));
    println!(
        "-- parameterized attribute names: {}",
        names(&composer, NameList::Parameterized)
    );

    let mut protected = Vec::new();
    let length = value.encode_utf16().count();
    match range_value(0, length) {
        Some(range) => {
            for name in ["AXStringForRange", "AXAttributedStringForRange"] {
                println!("-- {name}(0, {length})");
                match copy_param(&composer, name, &range) {
                    Ok(result) => protected.extend(describe(&result)),
                    Err(err) => println!("{}", error_name(err)),
                }
            }
        }
        None => println!("could not build a CFRange value"),
    }

    for name in ["AXStartTextMarker", "AXEndTextMarker"] {
        match copy_attr(&composer, name) {
            Ok(marker) => println!("{name}: {marker:?}"),
            Err(err) => println!("{name}: {}", error_name(err)),
        }
    }
    println!("-- AXTextMarkerRangeForUIElement");
    match copy_param(&composer, "AXTextMarkerRangeForUIElement", &composer) {
        Ok(marker_range) => {
            for name in [
                "AXStringForTextMarkerRange",
                "AXAttributedStringForTextMarkerRange",
            ] {
                println!("-- {name}");
                match copy_param(&composer, name, &marker_range) {
                    Ok(result) => protected.extend(describe(&result)),
                    Err(err) => println!("{}", error_name(err)),
                }
            }
        }
        Err(err) => println!("{}", error_name(err)),
    }

    protected.sort_unstable();
    protected.dedup();
    let units: Vec<u16> = value.encode_utf16().collect();
    println!(
        "-- protected ranges (AXValue UTF-16 offsets): {}",
        protected.len()
    );
    for (start, end) in protected {
        let slice = units
            .get(start..end)
            .map_or_else(|| "<out of range>".into(), String::from_utf16_lossy);
        println!("{start}..{end} {slice:?}");
    }
    Ok(())
}

/// Read-only: enumerates every node in the composer subtree, its settable attributes and actions,
/// and the full attribute/parameterized-attribute lists once per distinct `(AXRole, AXSubrole)`.
fn ax_caps() -> Result<()> {
    let composer = open_composer()?;
    let mut budget = TREE_BUDGET;
    let mut nodes = Vec::new();
    collect_subtree(&composer, 0, &mut budget, &mut nodes);

    let mut seen_roles: HashSet<(String, String)> = HashSet::new();
    for (idx, (depth, node)) in nodes.iter().enumerate() {
        let role = text_attr(node, "AXRole").unwrap_or_else(|| "<no role>".into());
        let subrole = text_attr(node, "AXSubrole").unwrap_or_default();
        let subrole_suffix = if subrole.is_empty() {
            String::new()
        } else {
            format!("/{subrole}")
        };
        let value = text_attr(node, "AXValue").map_or_else(
            || "<none>".into(),
            |text| format!("{:?}", truncate(&text, 60)),
        );
        let class = copy_attr(node, "AXDOMClassList").map_or_else(
            |_| String::new(),
            |val| format!(" class={}", truncate(&format!("{val:?}"), 60)),
        );
        let indent = "  ".repeat(*depth);
        println!("[{idx}] {indent}{role}{subrole_suffix} value={value}{class}");

        let plain = name_list(node, NameList::Plain);
        let settable: Vec<&str> = match &plain {
            Ok(attrs) => attrs
                .iter()
                .filter(|attr| is_settable_bool(node, attr) == Ok(true))
                .map(String::as_str)
                .collect(),
            Err(_) => Vec::new(),
        };
        let settable_str = if settable.is_empty() {
            "none".into()
        } else {
            settable.join(", ")
        };
        println!("{indent}  settable: [{settable_str}]");

        if let Ok(actions) = name_list(node, NameList::Actions)
            && !actions.is_empty()
        {
            println!("{indent}  actions: [{}]", actions.join(", "));
        }

        if idx == 0 || seen_roles.insert((role, subrole)) {
            let plain_str = match &plain {
                Ok(attrs) => attrs.join(", "),
                Err(err) => error_name(*err),
            };
            println!("{indent}  attrs: {plain_str}");
            println!(
                "{indent}  param_attrs: {}",
                names(node, NameList::Parameterized)
            );
        }
    }
    Ok(())
}

/// Attempts to write `text` to `attr` on subtree node `idx` (from `ax-caps`) and polls for 500 ms
/// to see whether the node or composer updates and whether rich siblings survive.
fn child_write(idx_str: &str, attr: &str, text: &str) -> Result<()> {
    let idx: usize = idx_str
        .parse()
        .map_err(|err| format!("index {idx_str:?}: {err}"))?;
    let composer = open_composer()?;
    let mut budget = TREE_BUDGET;
    let mut nodes = Vec::new();
    collect_subtree(&composer, 0, &mut budget, &mut nodes);

    let (_, target) = nodes
        .get(idx)
        .ok_or_else(|| format!("index {idx} out of range (0..{})", nodes.len()))?;

    let role = text_attr(target, "AXRole").unwrap_or_else(|| "<no role>".into());
    let subrole = text_attr(target, "AXSubrole").unwrap_or_default();
    let target_before = text_attr(target, "AXValue");
    let composer_before = text_attr(&composer, "AXValue");
    let images_before = count_role(&composer, "AXImage", TREE_DEPTH);

    println!(
        "target [{idx}]: {role}{} settable({attr})={}",
        if subrole.is_empty() {
            String::new()
        } else {
            format!("/{subrole}")
        },
        is_settable(target, attr)
    );
    println!("target AXValue before: {target_before:?}");
    println!("composer AXValue before: {composer_before:?}");
    println!("composer AXImage count before: {images_before}");

    if options().dry {
        println!("dry run: would set {attr} on [{idx}] to {text:?}");
        return Ok(());
    }

    let started = Instant::now();
    report(
        &format!("set {attr} on [{idx}]"),
        set_attr(target, attr, &CFString::from_str(text)),
    );

    let deadline = started + Duration::from_millis(500);
    let mut changed_at = None;
    while Instant::now() < deadline {
        let target_now = text_attr(target, "AXValue");
        let composer_now = text_attr(&composer, "AXValue");
        if target_now != target_before || composer_now != composer_before {
            changed_at = Some(started.elapsed());
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    match changed_at {
        Some(elapsed) => println!("changed after {elapsed:.2?}"),
        None => println!("unchanged after 500ms"),
    }

    println!("target AXValue after: {:?}", text_attr(target, "AXValue"));
    println!(
        "composer AXValue after: {:?}",
        text_attr(&composer, "AXValue")
    );
    println!(
        "composer AXImage count after: {}",
        count_role(&composer, "AXImage", TREE_DEPTH)
    );
    println!("-- composer subtree after");
    let mut post_budget = TREE_BUDGET;
    dump_tree(&composer, 0, &mut post_budget);
    Ok(())
}

static WATCH_START: OnceLock<Instant> = OnceLock::new();
static WATCH_STOP: AtomicBool = AtomicBool::new(false);

fn watch_elapsed_ms() -> u128 {
    WATCH_START
        .get()
        .map_or(0, |start| start.elapsed().as_millis())
}

extern "C-unwind" fn watch_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    _user_info: *mut c_void,
) -> *mut CGEvent {
    let kind = match event_type {
        CGEventType::KeyDown => "KeyDown",
        CGEventType::KeyUp => "KeyUp",
        CGEventType::FlagsChanged => "FlagsChanged",
        _ => return event.as_ptr(),
    };
    // SAFETY: `event` is a live CGEvent passed by the system tap for the duration of this callback.
    let ev = unsafe { event.as_ref() };
    let keycode = CGEvent::integer_value_field(Some(ev), CGEventField::KeyboardEventKeycode);
    let pid = CGEvent::integer_value_field(Some(ev), CGEventField::EventSourceUnixProcessID);
    let flags = CGEvent::flags(Some(ev)).0;
    let mut buf = [0u16; 16];
    let mut actual_len: u64 = 0;
    // SAFETY: `buf` holds 16 UTF-16 code units and `actual_len` is a valid out-pointer.
    unsafe {
        CGEvent::keyboard_get_unicode_string(Some(ev), 16, &raw mut actual_len, buf.as_mut_ptr());
    }
    let count = usize::try_from(actual_len).unwrap_or(0).min(buf.len());
    let unicode = String::from_utf16_lossy(&buf[..count]);
    println!(
        "[+{}ms] CGEvent {kind} key={keycode} flags=0x{flags:x} pid={pid} unicode={unicode:?}",
        watch_elapsed_ms()
    );
    event.as_ptr()
}

/// Passively logs `CGEvent` keystrokes, pasteboard changes, and composer AX selection/value
/// changes for `seconds` seconds (useful for observing Grammarly or other tools).
fn watch(seconds: u64) -> Result<()> {
    let composer = open_composer()?;
    let pasteboard = NSPasteboard::generalPasteboard();
    let mut last_pb = pasteboard.changeCount();
    let mut last_range = selected_range(&composer);
    let mut last_sel = text_attr(&composer, "AXSelectedText");
    let mut last_val = text_attr(&composer, "AXValue");

    println!("watching for {seconds}s...");
    println!("initial AXValue: {last_val:?}");
    println!("initial AXSelectedTextRange: {last_range:?}, AXSelectedText: {last_sel:?}");
    println!("initial pasteboard changeCount: {last_pb}");

    let _ = WATCH_START.set(Instant::now());
    WATCH_STOP.store(false, Ordering::Relaxed);

    let tap_handle = thread::spawn(|| {
        let mask: CGEventMask = (1u64 << CGEventType::KeyDown.0)
            | (1u64 << CGEventType::KeyUp.0)
            | (1u64 << CGEventType::FlagsChanged.0);
        // SAFETY: `watch_tap_callback` is a valid `CGEventTapCallBack` and `user_info` is null.
        let port = unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::ListenOnly,
                mask,
                Some(watch_tap_callback),
                ptr::null_mut(),
            )
        };
        let Some(port) = port else {
            println!(
                "CGEventTap failed (Input Monitoring / Accessibility needed); continuing with AX + pasteboard watch"
            );
            return;
        };
        let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
            println!("CFMachPort::new_run_loop_source failed");
            return;
        };
        let Some(run_loop) = CFRunLoop::current() else {
            println!("CFRunLoop::current failed");
            return;
        };
        // SAFETY: reading the extern static mode constant.
        let mode = unsafe { kCFRunLoopDefaultMode };
        run_loop.add_source(Some(&source), mode);
        while !WATCH_STOP.load(Ordering::Relaxed) {
            CFRunLoop::run_in_mode(mode, 0.1, false);
        }
    });

    let deadline = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        let pb_now = pasteboard.changeCount();
        if pb_now != last_pb {
            last_pb = pb_now;
            let items = save_pasteboard(&pasteboard);
            let summary: Vec<String> = items
                .items
                .iter()
                .flat_map(|item| {
                    item.iter()
                        .map(|(kind, bytes)| format!("{kind} ({}B)", bytes.len()))
                })
                .collect();
            println!(
                "[+{}ms] PASTEBOARD count={pb_now} types=[{}]",
                watch_elapsed_ms(),
                summary.join(", ")
            );
        }

        let range_now = selected_range(&composer);
        let sel_now = text_attr(&composer, "AXSelectedText");
        if range_now != last_range || sel_now != last_sel {
            last_range = range_now;
            last_sel.clone_from(&sel_now);
            println!(
                "[+{}ms] AX range={range_now:?} selected={sel_now:?}",
                watch_elapsed_ms()
            );
        }

        let val_now = text_attr(&composer, "AXValue");
        if val_now != last_val {
            last_val.clone_from(&val_now);
            let shown = val_now.as_deref().map_or_else(
                || "<none>".into(),
                |text| format!("{:?}", truncate(text, 120)),
            );
            println!("[+{}ms] AX value={shown}", watch_elapsed_ms());
        }

        thread::sleep(Duration::from_millis(10));
    }

    WATCH_STOP.store(true, Ordering::Relaxed);
    let _ = tap_handle.join();
    println!("watch finished");
    Ok(())
}

/// Read-only: copies the whole composer with cmd-A, cmd-C, lists every pasteboard type, decodes
/// the Chromium custom data and prints the `slack/texty` ops. Restores the clipboard and selection.
/// With `Scope::Selection` it copies the existing selection instead of selecting everything.
fn delta(scope: Scope) -> Result<()> {
    require_post_access()?;
    let composer = open_composer()?;
    let selection = selected_range(&composer);
    require_selection(scope, selection)?;
    let pasteboard = NSPasteboard::generalPasteboard();
    let saved = save_pasteboard(&pasteboard);
    println!(
        "saved clipboard: {} item(s), changeCount {}",
        saved.items.len(),
        saved.change_count
    );

    let started = Instant::now();
    let outcome = copy_composer(&pasteboard, saved.change_count, scope).and_then(|()| {
        println!("copy landed after {:.2?}", started.elapsed());
        inspect_copy(&pasteboard)
    });

    restore_pasteboard(&pasteboard, &saved, pasteboard.changeCount());
    if let Some((location, length)) = selection {
        report(
            "restore AXSelectedTextRange",
            select_range(&composer, location, length),
        );
    }
    println!("total {:.2?}", started.elapsed());
    outcome
}

/// Read-only: selects every word of `AXValue` by its UTF-16 range and checks that
/// `AXSelectedText` returns the same slice. The first mismatch is where offsets stop agreeing.
fn offsets() -> Result<()> {
    let composer = open_composer()?;
    let value = text_attr(&composer, "AXValue").ok_or("AXValue is unreadable")?;
    let original = selected_range(&composer);
    let units: Vec<u16> = value.encode_utf16().collect();

    let mut first_mismatch = None;
    let mut mismatches = 0;
    let words = word_ranges(&units);
    for &(start, end) in &words {
        let status = select_range(&composer, start, end - start);
        thread::sleep(Duration::from_millis(30));
        let expected = units
            .get(start..end)
            .map(String::from_utf16_lossy)
            .unwrap_or_default();
        let actual = text_attr(&composer, "AXSelectedText").unwrap_or_default();
        let agrees = status == AXError::Success && actual == expected;
        if !agrees {
            mismatches += 1;
            first_mismatch.get_or_insert(start);
        }
        println!(
            "{} {start:>5}..{end:<5} expected {expected:?} got {actual:?} ({})",
            if agrees { "ok " } else { "BAD" },
            error_name(status)
        );
    }

    if let Some((location, length)) = original {
        report(
            "restore AXSelectedTextRange",
            select_range(&composer, location, length),
        );
    }
    println!(
        "{} word(s), {mismatches} mismatch(es), first at {}",
        words.len(),
        first_mismatch.map_or_else(|| "none".into(), |at| at.to_string())
    );
    Ok(())
}

/// How pass two replaces a selected span.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SpanWrite {
    /// Pasteboard plus a synthesised cmd-V.
    Paste,
    /// Unicode key events.
    Keys,
    /// Set `AXSelectedText` on the composer, the way Grammarly is reported to write.
    SelectedText,
    /// Collapsed marker caret at span end, then Backspace and chunked Unicode key events.
    CaretKeys,
}

/// How a span is addressed and selected.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Addressing {
    /// UTF-16 offsets into `AXValue`, selected with `AXSelectedTextRange`.
    Range,
    /// UTF-16 offsets into `AXStringForTextMarkerRange` of the composer, turned into text markers
    /// with `AXTextMarkerForIndex` and selected with `AXSelectedTextMarkerRange`.
    Marker,
}

/// What `patch` does before it writes anything (`--pass-one`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PassOne {
    /// Select each span and check `AXSelectedText`. Selections flash on screen.
    Select,
    /// Read the marker range's text for each span without selecting it.
    Verify,
    /// No pass one.
    Skip,
}

impl PassOne {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "select" => Ok(Self::Select),
            "verify" => Ok(Self::Verify),
            "skip" => Ok(Self::Skip),
            other => Err(format!(
                "--pass-one: expected select, verify or skip, got {other:?}"
            )),
        }
    }
}

/// What the Delta commands copy and paste over: the whole composer (cmd-A first) or the
/// selection the user already made.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Composer,
    Selection,
}

#[derive(Clone, Copy)]
enum MenuRun {
    Inspect,
    PressPaste,
    /// Presses Copy and Paste with Slack left in the background.
    Background,
}

/// Most style runs `rtf` prints before it stops.
const STYLE_RUN_LIMIT: usize = 60;

/// How long a selection write gets to show up in `AXSelectedText`. Chromium applies it
/// asynchronously in the renderer.
const SELECTION_WAIT: Duration = Duration::from_millis(500);

/// Replaces the words that differ between the live composer text and `corrected`. Pass one only
/// selects. Pass two pastes, types or sets `AXSelectedText`, and only if every span matched.
fn patch(corrected: &str, write: SpanWrite, addressing: Addressing) -> Result<()> {
    let mut pass_one = options().pass_one;
    if write == SpanWrite::CaretKeys && pass_one == PassOne::Select {
        println!("--pass-one select would flash; using verify for patch-caret-keys");
        pass_one = PassOne::Verify;
    }
    if pass_one == PassOne::Verify && addressing == Addressing::Range {
        println!("--pass-one verify needs marker addressing; ran select instead");
        pass_one = PassOne::Select;
    }
    if write != SpanWrite::SelectedText {
        require_post_access()?;
    }
    let composer = open_composer()?;
    let original = read_text(&composer, addressing).ok_or("composer text is unreadable")?;
    let selection = selected_range(&composer);
    let marker_selection = copy_attr(&composer, "AXSelectedTextMarkerRange").ok();
    println!("original-hex: {}", hex(original.as_bytes()));
    let cache = addressing == Addressing::Marker && options().marker_cache;
    let table = cache
        .then(|| build_marker_table(&composer))
        .transpose()
        .map_err(|status| format!("marker table: {}", error_name(status)))?;
    if addressing == Addressing::Marker {
        println!(
            "marker table: {}",
            if cache {
                "built once, reused for both passes"
            } else {
                "rebuilt for every span"
            }
        );
    }

    let mut protected = mention_ranges(&composer, &original);
    protected.extend(placeholder_ranges(&original));
    protected.sort_unstable();
    println!(
        "{} protected range(s) (mentions and U+FFFC); {} emoji image(s) in the tree",
        protected.len(),
        count_role(&composer, "AXImage", TREE_DEPTH)
    );
    let units: Vec<u16> = original.encode_utf16().collect();
    let edits = build_edits(&original, corrected, &units, &protected, write);

    println!("pass one mode: {pass_one:?}");
    let pass_one_started = Instant::now();
    let pass_one_ok = run_pass_one(
        &composer,
        &edits,
        &units,
        pass_one,
        addressing,
        table.as_deref(),
    );
    println!(
        "pass one ({pass_one:?}) took {:.2?}",
        pass_one_started.elapsed()
    );
    if pass_one == PassOne::Select {
        restore_selection(&composer, selection, marker_selection.as_deref());
    }
    print_marker_walks(addressing);
    if !pass_one_ok {
        println!("pass one failed; composer not changed");
        return Ok(());
    }
    if edits.is_empty() {
        println!("nothing to write");
        return Ok(());
    }
    if options().dry {
        println!("--dry given; composer not changed");
        return Ok(());
    }

    write_spans(
        &composer,
        &edits,
        &units,
        write,
        addressing,
        table.as_deref(),
    )
}

/// Pass one: checks every span, last to first, and returns whether all of them agreed. `Select`
/// selects the span and reads `AXSelectedText`; `Verify` reads the marker range's text and
/// selects nothing.
fn run_pass_one(
    composer: &AXUIElement,
    edits: &[Edit],
    units: &[u16],
    mode: PassOne,
    addressing: Addressing,
    table: Option<&Markers>,
) -> bool {
    let verify = match mode {
        PassOne::Skip => return true,
        PassOne::Verify => true,
        PassOne::Select => false,
    };
    let mut all_ok = true;
    for edit in edits.iter().rev() {
        let expected = utf16_slice(units, edit.start, edit.end);
        let (status, actual) = if verify {
            match marker_span_text(composer, table, edit.start, edit.end) {
                Ok(text) => (AXError::Success, text),
                Err(status) => (status, String::new()),
            }
        } else {
            let status = select_span(composer, addressing, table, edit.start, edit.end);
            (status, wait_for_selection(composer, &expected))
        };
        let agrees = status == AXError::Success && actual == expected;
        all_ok &= agrees;
        println!(
            "{} pass1 {}..{} expected {expected:?} got {actual:?} ({})",
            if agrees { "ok " } else { "BAD" },
            edit.start,
            edit.end,
            error_name(status)
        );
    }
    all_ok
}

/// `--paste-gap-ms`, printed when it is set.
fn paste_gap() -> Duration {
    let gap = options().paste_gap;
    if !gap.is_zero() {
        println!("--paste-gap-ms: pausing {gap:.2?} after each applied span");
    }
    gap
}

fn select_and_write_span(
    composer: &AXUIElement,
    edit: &Edit,
    expected_slice: &str,
    write: SpanWrite,
    addressing: Addressing,
    table: Option<&Markers>,
    pasteboard: &NSPasteboard,
) -> Result<Option<Instant>> {
    let started = Instant::now();
    report(
        "select span",
        select_span(composer, addressing, table, edit.start, edit.end),
    );
    let selected = wait_for_selection(composer, expected_slice);
    if selected != expected_slice {
        println!("stop: selection reads {selected:?}, expected {expected_slice:?}");
        return Ok(None);
    }
    println!(
        "selection settled after {:.2?} (frontmost: {})",
        started.elapsed(),
        frontmost_bundle_id()
    );
    let shown = Instant::now();
    match write {
        SpanWrite::Keys => post_unicode(&edit.replacement)?,
        SpanWrite::SelectedText => report(
            "set AXSelectedText",
            set_attr(
                composer,
                "AXSelectedText",
                &CFString::from_str(&edit.replacement),
            ),
        ),
        SpanWrite::Paste => {
            let count_before = pasteboard.changeCount();
            let placed = write_text(pasteboard, &edit.replacement);
            println!(
                "pasteboard write: {placed} (took {:.2?})",
                started.elapsed()
            );
            if pasteboard.changeCount() == count_before {
                println!("stop: pasteboard did not change");
                return Ok(None);
            }
            let posted = Instant::now();
            post_command_key(KEY_V)?;
            println!("cmd-V posted after {:.2?}", posted.elapsed());
        }
        SpanWrite::CaretKeys => unreachable!("handled in write_spans"),
    }
    Ok(Some(shown))
}

fn write_spans(
    composer: &AXUIElement,
    edits: &[Edit],
    units: &[u16],
    write: SpanWrite,
    addressing: Addressing,
    table: Option<&Markers>,
) -> Result<()> {
    let paste_gap = paste_gap();
    let pasteboard = NSPasteboard::generalPasteboard();
    let saved = (write == SpanWrite::Paste).then(|| save_pasteboard(&pasteboard));
    let initial_caret = (write == SpanWrite::CaretKeys)
        .then(|| current_marker_caret(composer, table))
        .flatten();
    let mut expected_units = units.to_vec();
    let mut applied = 0;
    let run_started = Instant::now();
    let mut on_screen = Duration::ZERO;
    for edit in edits.iter().rev() {
        let front = frontmost_bundle_id();
        let live = read_text(composer, addressing).unwrap_or_default();
        let expected_now = String::from_utf16_lossy(&expected_units);
        // An AXSelectedText write does not post keys, so it may work with Slack in the
        // background; let it run and record where the text lands.
        let needs_front = write != SpanWrite::SelectedText;
        if (needs_front && front != target_bundle_id()) || !same_text(&live, &expected_now) {
            println!("stop: focus is {front} or the text changed before this span");
            break;
        }
        let started = Instant::now();
        let expected_slice = utf16_slice(&expected_units, edit.start, edit.end);
        let shown = if write == SpanWrite::CaretKeys {
            let settled = set_collapsed_caret(composer, table, edit.end)?;
            let delete_count = expected_slice.chars().count();
            println!(
                "collapsed caret settled after {settled:.2?} (frontmost: {front}, del={delete_count}, ins={:?})",
                edit.replacement
            );
            post_backspaces_and_unicode(delete_count, &edit.replacement)?;
            None
        } else {
            let Some(shown) = select_and_write_span(
                composer,
                edit,
                &expected_slice,
                write,
                addressing,
                table,
                &pasteboard,
            )?
            else {
                break;
            };
            Some(shown)
        };
        let replacement: Vec<u16> = edit.replacement.encode_utf16().collect();
        let end = edit.end.min(expected_units.len());
        let start = edit.start.min(end);
        expected_units.splice(start..end, replacement);
        let expected_after = String::from_utf16_lossy(&expected_units);
        let arrived = poll_text(composer, addressing, &expected_after, PASTEBOARD_WAIT);
        if let Some(shown) = shown {
            on_screen += shown.elapsed();
        }
        println!(
            "{} span {}..{} -> {:?} ({:.2?})",
            if arrived { "ok " } else { "BAD" },
            edit.start,
            edit.end,
            edit.replacement,
            started.elapsed()
        );
        if !arrived {
            println!(
                "stop: the composer does not match after {applied} span(s); now {:?}",
                read_text(composer, addressing)
            );
            break;
        }
        applied += 1;
        if !paste_gap.is_zero() && applied < edits.len() {
            thread::sleep(paste_gap);
        }
    }
    print_marker_walks(addressing);
    println!(
        "visible: a selection was on screen for {on_screen:.2?} in total over {applied} span(s); first select to last paste took {:.2?}",
        run_started.elapsed()
    );
    if let Some(saved) = &saved {
        let restore_started = Instant::now();
        restore_pasteboard(&pasteboard, saved, pasteboard.changeCount());
        println!("clipboard restore took {:.2?}", restore_started.elapsed());
    }
    if write == SpanWrite::CaretKeys
        && applied == edits.len()
        && let Some(orig_caret) = initial_caret
    {
        let target_caret = adjust_caret_offset(orig_caret, edits);
        match set_collapsed_caret(composer, None, target_caret) {
            Ok(elapsed) => {
                println!("restored caret {orig_caret} -> {target_caret} in {elapsed:.2?}");
            }
            Err(err) => println!("warn: could not restore caret to {target_caret}: {err}"),
        }
    }
    println!("applied {applied} of {} span(s)", edits.len());
    print_final_state(composer, addressing);
    Ok(())
}

fn print_final_state(composer: &AXUIElement, addressing: Addressing) {
    println!("after: {:?}", read_text(composer, addressing));
    println!("caret/selection after: {:?}", selected_range(composer));
    println!(
        "Now judge the editor: the mention chip, emoji and formatting, how many cmd-Z presses undo the fix, and whether Enter sends it."
    );
}

/// Read-only: the text-marker counterpart of `offsets`. Selects every word of the composer's
/// text-marker string through `AXSelectedTextMarkerRange` and checks `AXSelectedText`, and prints
/// what `AXSelectedTextRange` reports for the same selection.
fn markers() -> Result<()> {
    let composer = open_composer()?;
    let value = text_attr(&composer, "AXValue").unwrap_or_default();
    println!(
        "AXSelectedTextMarkerRange settable: {}",
        is_settable(&composer, "AXSelectedTextMarkerRange")
    );
    let marker_string = marker_text(&composer).ok_or("AXStringForTextMarkerRange is unreadable")?;
    let value_units: Vec<u16> = value.encode_utf16().collect();
    let units: Vec<u16> = marker_string.encode_utf16().collect();
    println!("AXValue:       {value:?} ({} units)", value_units.len());
    println!("marker string: {marker_string:?} ({} units)", units.len());
    println!(
        "first difference: {}",
        first_difference(&value_units, &units).map_or_else(|| "none".into(), |at| at.to_string())
    );

    for &(start, end) in word_ranges(&units).iter().take(3) {
        debug_marker_range(&composer, start, end);
    }
    let selection = selected_range(&composer);
    let marker_selection = copy_attr(&composer, "AXSelectedTextMarkerRange").ok();
    let mut first_mismatch = None;
    let mut mismatches = 0;
    let words = word_ranges(&units);
    for &(start, end) in &words {
        let status = select_span(&composer, Addressing::Marker, None, start, end);
        let expected = utf16_slice(&units, start, end);
        let actual = wait_for_selection(&composer, &expected);
        let agrees = status == AXError::Success && actual == expected;
        if !agrees {
            mismatches += 1;
            first_mismatch.get_or_insert(start);
        }
        println!(
            "{} {start:>5}..{end:<5} expected {expected:?} got {actual:?} range {:?} ({})",
            if agrees { "ok " } else { "BAD" },
            selected_range(&composer),
            error_name(status)
        );
    }
    restore_selection(&composer, selection, marker_selection.as_deref());
    println!(
        "{} word(s), {mismatches} mismatch(es), first at {}",
        words.len(),
        first_mismatch.map_or_else(|| "none".into(), |at| at.to_string())
    );
    Ok(())
}

/// Prints what a marker range built for `start..end` says about itself: the index of each end
/// marker and the text the range covers. This separates a wrongly built range from a set that
/// Slack ignores.
fn debug_marker_range(composer: &AXUIElement, start: usize, end: usize) {
    let index_of = |marker: &CFType| {
        copy_param(composer, "AXIndexForTextMarker", marker)
            .ok()
            .and_then(|index| index.downcast::<CFNumber>().ok())
            .and_then(|index| index.as_isize())
    };
    let describe = |index: usize| {
        let Ok(position) = isize::try_from(index) else {
            return "overflow".to_owned();
        };
        match copy_param(
            composer,
            "AXTextMarkerForIndex",
            &CFNumber::new_isize(position),
        ) {
            Ok(marker) => format!("marker for {index} has index {:?}", index_of(&marker)),
            Err(status) => format!("marker for {index}: {}", error_name(status)),
        }
    };
    println!(
        "debug {start}..{end}: {}; {}",
        describe(start),
        describe(end)
    );
    match marker_range(composer, start, end) {
        Ok(range) => {
            let text = copy_param(composer, "AXStringForTextMarkerRange", &range)
                .ok()
                .and_then(|text| text.downcast::<CFString>().ok())
                .map(|text| text.to_string());
            println!("debug {start}..{end}: built range covers {text:?}");
        }
        Err(status) => println!(
            "debug {start}..{end}: range not built ({})",
            error_name(status)
        ),
    }
}

/// Sets `AXSelectedTextMarkerRange` to whole-composer marker ranges that Slack hands out itself,
/// without `AXTextMarkerForIndex`. A selection that still does not move means Slack ignores the
/// write, not that the indexes were wrong.
fn markers_all() -> Result<()> {
    let composer = open_composer()?;
    let whole_text = marker_text(&composer).ok_or("AXStringForTextMarkerRange is unreadable")?;
    let selection = selected_range(&composer);
    let marker_selection = copy_attr(&composer, "AXSelectedTextMarkerRange").ok();
    println!("marker string: {whole_text:?}");
    println!("selection before: {selection:?}");

    let for_element = copy_param(&composer, "AXTextMarkerRangeForUIElement", &composer);
    try_marker_range(&composer, "AXTextMarkerRangeForUIElement", for_element);

    let from_ends = copy_attr(&composer, "AXStartTextMarker").and_then(|start| {
        let end = copy_attr(&composer, "AXEndTextMarker")?;
        let pair = CFArray::<CFType>::from_objects(&[&*start, &*end]);
        copy_param(&composer, "AXTextMarkerRangeForUnorderedTextMarkers", &pair)
    });
    try_marker_range(&composer, "AXStartTextMarker..AXEndTextMarker", from_ends);

    restore_selection(&composer, selection, marker_selection.as_deref());
    Ok(())
}

/// Sets one marker range, waits for it to settle and prints what the composer reports.
fn try_marker_range(
    composer: &AXUIElement,
    label: &str,
    range: std::result::Result<CFRetained<CFType>, AXError>,
) {
    let range = match range {
        Ok(range) => range,
        Err(status) => {
            println!("{label}: not available ({})", error_name(status));
            return;
        }
    };
    let status = set_attr(composer, "AXSelectedTextMarkerRange", &range);
    // Nothing here knows the expected text, so this waits out the full settle time.
    let selected = wait_for_selection(composer, "\u{0}");
    let read_back = copy_attr(composer, "AXSelectedTextMarkerRange")
        .and_then(|marker_range| copy_param(composer, "AXStringForTextMarkerRange", &marker_range))
        .ok()
        .and_then(|text| text.downcast::<CFString>().ok())
        .map(|text| text.to_string());
    println!(
        "{label}: set -> {}; AXSelectedText {selected:?}; AXSelectedTextRange {:?}; marker read-back {read_back:?}",
        error_name(status),
        selected_range(composer)
    );
}

/// Pastes over the whole composer (selecting it first) or over the existing selection, polling
/// instead of sleeping so the printed times show how long the selection and the replacement are
/// on screen.
fn paste_over(composer: &AXUIElement, scope: Scope) -> Result<()> {
    let before = text_attr(composer, "AXValue");
    let pasted = Instant::now();
    if scope == Scope::Composer {
        post_command_key(KEY_A)?;
        let selected_all = wait_until(Duration::from_millis(500), || {
            selected_range(composer).is_some_and(|(_, length)| length > 0)
        });
        println!(
            "select-all visible after {:.2?} (seen: {selected_all})",
            pasted.elapsed()
        );
    }
    let shown = Instant::now();
    post_command_key(KEY_V)?;
    let replaced = wait_until(Duration::from_secs(2), || {
        text_attr(composer, "AXValue") != before
    });
    println!(
        "visible: the selection was on screen for {:.2?}; text replaced (seen: {replaced}) after {:.2?} from the start",
        shown.elapsed(),
        pasted.elapsed()
    );
    Ok(())
}

/// A selection-scoped command needs a non-empty selection to copy.
fn require_selection(scope: Scope, selection: Option<(usize, usize)>) -> Result<()> {
    match (scope, selection) {
        (Scope::Selection, Some((location, length))) if length > 0 => {
            println!("selection to copy: {location}..{}", location + length);
            Ok(())
        }
        (Scope::Selection, _) => Err(
            "no selection in the composer; select text first and do not click during the countdown"
                .into(),
        ),
        (Scope::Composer, _) => Ok(()),
    }
}

/// Rewrites the plain runs of the `slack/texty` entry and packs the pasteboard blob again. Returns
/// the blob and the plain-text flavour, or `None` when nothing should be pasted.
fn edit_delta(
    entries: Vec<(String, String)>,
    corrected: &str,
) -> Result<Option<(Vec<u8>, String)>> {
    let texty = entries
        .iter()
        .find(|(key, _)| key == TEXTY_KEY)
        .map(|(_, value)| value.as_str())
        .ok_or(format!("no {TEXTY_KEY} entry"))?;
    let mut delta: Value =
        serde_json::from_str(texty).map_err(|err| format!("{TEXTY_KEY}: {err}"))?;
    let ops = delta
        .get_mut("ops")
        .and_then(Value::as_array_mut)
        .ok_or("no ops array")?;
    let plain = plain_with_placeholders(ops);
    println!("plain-hex: {}", hex(plain.as_bytes()));
    let edits = word_edits(&plain, corrected);
    let dropped = apply_plain_edits(ops, &edits);
    for edit in &dropped {
        println!(
            "drop {}..{} {:?} (not inside one plain run)",
            edit.start, edit.end, edit.replacement
        );
    }
    if !dropped.is_empty() {
        println!(
            "not pasting: {} edit(s) do not fit a plain run",
            dropped.len()
        );
        return Ok(None);
    }
    if options().dry {
        println!("--dry given; composer not changed");
        return Ok(None);
    }
    let plain_text = plain_for_pasteboard(ops);
    let rewritten = serde_json::to_string(&delta).map_err(|err| err.to_string())?;
    let mut packed_entries = entries;
    for (key, value) in &mut packed_entries {
        if key == TEXTY_KEY {
            value.clone_from(&rewritten);
        }
    }
    Ok(Some((pack_pickle(&packed_entries), plain_text)))
}

/// Edits the plain runs of the `slack/texty` Delta and pastes it back over the whole composer, or
/// over the selection with `Scope::Selection`.
fn delta_edit(corrected: &str, scope: Scope) -> Result<()> {
    let delay = options().delay;
    require_post_access()?;
    let composer = open_composer()?;
    let selection = selected_range(&composer);
    require_selection(scope, selection)?;
    let pasteboard = NSPasteboard::generalPasteboard();
    let saved = save_pasteboard(&pasteboard);
    let outcome = (|| {
        let cycle_started = Instant::now();
        copy_composer(pasteboard.as_ref(), saved.change_count, scope)?;
        let read_took = cycle_started.elapsed();
        let text_at_copy = text_attr(&composer, "AXValue").unwrap_or_default();
        let parse_started = Instant::now();
        let bytes = custom_data(pasteboard.as_ref())?;
        let entries = parse_custom_data(&bytes)?;
        let Some((blob, plain_text)) = edit_delta(entries, corrected)? else {
            return Ok(());
        };
        let parse_took = parse_started.elapsed();
        let started = Instant::now();
        let wrote = write_pasteboard(
            pasteboard.as_ref(),
            &[vec![
                (CUSTOM_DATA_TYPE.to_string(), blob.clone()),
                (
                    "public.utf8-plain-text".to_string(),
                    plain_text.into_bytes(),
                ),
                (TRANSIENT_TYPE.to_string(), vec![1]),
            ]],
        );
        let read_back = custom_data(pasteboard.as_ref()).unwrap_or_default();
        let write_took = started.elapsed();
        println!(
            "write {wrote}, read-back matches {}, {write_took:.2?}",
            read_back == blob
        );
        if read_back != blob {
            println!("not pasting: the pasteboard did not return the blob");
            return Ok(());
        }
        if !delay.is_zero() {
            println!("--delay-ms: waiting {delay:.2?} before the paste; change the composer now");
            thread::sleep(delay);
        }
        let text_before_paste = text_attr(&composer, "AXValue").unwrap_or_default();
        if !same_text(&text_at_copy, &text_before_paste) {
            println!("composer text changed between copy and paste; not pasting");
            println!("at copy:       {text_at_copy:?}");
            println!("before paste:  {text_before_paste:?}");
            return Ok(());
        }
        let paste_started = Instant::now();
        paste_over(&composer, scope)?;
        let paste_took = paste_started.elapsed();
        println!("after: {:?}", text_attr(&composer, "AXValue"));
        println!("caret after paste: {:?}", selected_range(&composer));
        println!(
            "select-all presses posted: {}",
            SELECT_ALL_PRESSES.load(Ordering::Relaxed)
        );
        println!(
            "delta-edit timing: read {read_took:.2?}, parse and edit {parse_took:.2?}, pasteboard write {write_took:.2?}, paste {paste_took:.2?}, total {:.2?}{}",
            cycle_started.elapsed(),
            if delay.is_zero() {
                ""
            } else {
                " (includes --delay-ms)"
            }
        );
        Ok(())
    })();
    let restore_started = Instant::now();
    restore_pasteboard(&pasteboard, &saved, pasteboard.changeCount());
    println!("clipboard restore took {:.2?}", restore_started.elapsed());
    if let Some((location, length)) = selection
        && (outcome.is_err() || options().dry)
    {
        report(
            "restore selection",
            select_range(&composer, location, length),
        );
    }
    outcome
}

/// Prints Slack's Edit menu items. `paste` presses Paste over the first word.
fn menu(run: MenuRun) -> Result<()> {
    let origin = frontmost_bundle_id();
    let slack = attach_slack()?;
    println!(
        "AXManualAccessibility = true -> {}",
        set_manual_accessibility(&slack, "AXManualAccessibility")
    );
    activate_slack();
    thread::sleep(Duration::from_millis(300));
    let bar = find_role(&slack, "AXMenuBar", 6).ok_or("no AXMenuBar in Slack's tree")?;
    println!(
        "menu bar: {}",
        text_attr(&bar, "AXTitle").unwrap_or_default()
    );
    let mut budget = NODE_BUDGET;
    dump_menu(&bar, 0, &mut budget);

    if matches!(run, MenuRun::Inspect) {
        return Ok(());
    }
    if matches!(run, MenuRun::Background) {
        return menu_background(&bar, &origin);
    }
    let paste = find_titled(&bar, "Paste", 8).ok_or("no Paste item")?;
    println!(
        "Paste enabled: {}",
        copy_attr(&paste, "AXEnabled").map_or_else(error_name, |value| format!("{value:?}"))
    );
    let composer = open_composer()?;
    let before = text_attr(&composer, "AXValue").unwrap_or_default();
    report(
        "select first word",
        select_range(&composer, 0, 4.min(before.encode_utf16().count())),
    );
    let pasteboard = NSPasteboard::generalPasteboard();
    let saved = save_pasteboard(&pasteboard);
    let wrote = write_text(pasteboard.as_ref(), "Hello");
    println!("pasteboard write: {wrote}");
    let started = Instant::now();
    report("AXPress Paste", press(&paste));
    thread::sleep(Duration::from_millis(300));
    println!(
        "after {:.2?}: {:?}",
        started.elapsed(),
        text_attr(&composer, "AXValue")
    );
    restore_pasteboard(&pasteboard, &saved, pasteboard.changeCount());
    Ok(())
}

/// Presses Edit > Copy and Edit > Paste on the first word of the composer with Slack in the
/// background. Slack's focus attributes read nothing while it is in the background, so the composer
/// is found with Slack forward, then the app that was frontmost when the command started is
/// brought back (`--stay-front` leaves Slack forward). Pass `--countdown 0` to skip the countdown.
/// `--hold-secs n` waits n seconds before the presses so control and option can be held, as they
/// are while the hotkey is down.
fn menu_background(bar: &AXUIElement, origin: &str) -> Result<()> {
    let copy = find_titled(bar, "Copy", 8).ok_or("no Copy item")?;
    let paste = find_titled(bar, "Paste", 8).ok_or("no Paste item")?;
    let composer = open_composer()?;
    if !options().stay_front {
        activate_app(origin);
        thread::sleep(Duration::from_secs(1));
    }
    for left in (1..=options().hold_secs).rev() {
        println!("hold control and option now ({left}s)");
        thread::sleep(Duration::from_secs(1));
    }
    let flags = CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState);
    println!(
        "frontmost: {}; control held: {}; option held: {}",
        frontmost_bundle_id(),
        flags.intersects(CGEventFlags::MaskControl),
        flags.intersects(CGEventFlags::MaskAlternate)
    );
    for (name, item) in [("Copy", &copy), ("Paste", &paste)] {
        println!(
            "{name} enabled: {}",
            copy_attr(item, "AXEnabled").map_or_else(error_name, |value| format!("{value:?}"))
        );
    }

    let before = text_attr(&composer, "AXValue").unwrap_or_default();
    let units: Vec<u16> = before.encode_utf16().collect();
    let word_end = units.len().min(4);
    let word = utf16_slice(&units, 0, word_end);
    report("select first word", select_range(&composer, 0, word_end));
    println!(
        "selection settled to {:?} (expected {word:?})",
        wait_for_selection(&composer, &word)
    );

    let pasteboard = NSPasteboard::generalPasteboard();
    let saved = save_pasteboard(&pasteboard);
    write_text(pasteboard.as_ref(), "SENTINEL");
    let count = pasteboard.changeCount();
    report("AXPress Copy", press(&copy));
    let copied = wait_until(Duration::from_secs(1), || pasteboard.changeCount() != count);
    let plain = pasteboard.stringForType(&NSString::from_str("public.utf8-plain-text"));
    println!("Copy: pasteboard changed {copied}; text {plain:?}; expected {word:?}");

    write_text(pasteboard.as_ref(), "Hello");
    report("AXPress Paste", press(&paste));
    let pasted = wait_until(Duration::from_secs(1), || {
        text_attr(&composer, "AXValue").is_some_and(|text| text != before)
    });
    println!(
        "Paste: composer changed {pasted}; now {:?}",
        text_attr(&composer, "AXValue")
    );
    println!("frontmost after: {}", frontmost_bundle_id());
    restore_pasteboard(&pasteboard, &saved, pasteboard.changeCount());
    Ok(())
}

/// Calls the parameterized attribute `AXReplaceRangeWithText` with (range, text) on the composer
/// and reports whether `AXValue` changed. It posts no keys and makes no selection; the selection
/// is polled every 5 ms for half a second to catch any flash.
fn replace_range(start: &str, length: &str, text: &str) -> Result<()> {
    let start: usize = start.parse().map_err(|err| format!("start: {err}"))?;
    let length: usize = length.parse().map_err(|err| format!("length: {err}"))?;
    let composer = open_composer()?;
    println!("frontmost: {}", frontmost_bundle_id());
    let before = text_attr(&composer, "AXValue").unwrap_or_default();
    let selection_before = selected_range(&composer);
    println!("before: {before:?}; selection {selection_before:?}");
    let range = range_value(start, length).ok_or("cannot build the range value")?;
    let replacement = CFString::from_str(text);
    let start_number = CFNumber::new_i64(i64::try_from(start).map_err(|err| err.to_string())?);
    let length_number = CFNumber::new_i64(i64::try_from(length).map_err(|err| err.to_string())?);
    let shapes: [(&str, Vec<&CFType>); 3] = [
        ("[range, text]", vec![&range, &replacement]),
        ("[text, range]", vec![&replacement, &range]),
        (
            "[start, length, text]",
            vec![&start_number, &length_number, &replacement],
        ),
    ];
    let started = Instant::now();
    for (label, items) in shapes {
        let parameter = CFArray::<CFType>::from_objects(&items);
        let outcome = copy_param(&composer, "AXReplaceRangeWithText", &parameter);
        println!(
            "AXReplaceRangeWithText {label} after {:.2?}: {}",
            started.elapsed(),
            outcome
                .as_ref()
                .map_or_else(|status| error_name(*status), |value| format!("{value:?}"))
        );
        thread::sleep(Duration::from_millis(300));
        let now = text_attr(&composer, "AXValue").unwrap_or_default();
        if now != before {
            println!("AXValue after {label}: {now:?}");
            break;
        }
    }
    let mut widest_selection = 0;
    let changed_at = loop {
        if let Some((_, selected)) = selected_range(&composer) {
            widest_selection = widest_selection.max(selected);
        }
        let now = text_attr(&composer, "AXValue").unwrap_or_default();
        if now != before || started.elapsed() >= Duration::from_millis(500) {
            break (now != before).then(|| started.elapsed());
        }
        thread::sleep(Duration::from_millis(5));
    };
    println!("AXValue changed after: {changed_at:?}; widest selection seen: {widest_selection}");
    thread::sleep(Duration::from_millis(500));
    println!("after: {:?}", text_attr(&composer, "AXValue"));
    println!("selection after: {:?}", selected_range(&composer));
    Ok(())
}

fn activate_slack() {
    activate_app(target_bundle_id());
}

fn activate_app(bundle_id: &str) {
    let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(
        bundle_id,
    ));
    if let Some(app) = apps.firstObject() {
        let ok = app.activateWithOptions(NSApplicationActivationOptions::empty());
        println!("activate {bundle_id}: {ok}");
    }
}

fn press(element: &AXUIElement) -> AXError {
    let action = CFString::from_str("AXPress");
    // SAFETY: `action` is a valid action name and outlives the call.
    unsafe { element.perform_action(&action) }
}

fn find_role(root: &AXUIElement, role: &str, depth: usize) -> Option<CFRetained<AXUIElement>> {
    if text_attr(root, "AXRole").as_deref() == Some(role) {
        return Some(root.retain());
    }
    if depth == 0 {
        return None;
    }
    children(root)
        .iter()
        .find_map(|child| find_role(child, role, depth - 1))
}

fn find_titled(root: &AXUIElement, title: &str, depth: usize) -> Option<CFRetained<AXUIElement>> {
    if text_attr(root, "AXTitle").as_deref() == Some(title) {
        return Some(root.retain());
    }
    if depth == 0 {
        return None;
    }
    children(root)
        .iter()
        .find_map(|child| find_titled(child, title, depth - 1))
}

fn dump_menu(element: &AXUIElement, depth: usize, budget: &mut usize) {
    if *budget == 0 || depth > 4 {
        return;
    }
    *budget -= 1;
    let title = text_attr(element, "AXTitle").unwrap_or_default();
    let role = text_attr(element, "AXRole").unwrap_or_default();
    if matches!(
        title.as_str(),
        "Edit" | "Paste" | "Copy" | "Undo" | "Select All"
    ) {
        let enabled = copy_attr(element, "AXEnabled").map_or_else(error_name, |value| {
            value
                .downcast_ref::<CFBoolean>()
                .map_or_else(|| format!("{value:?}"), |flag| flag.value().to_string())
        });
        println!("{}{role} {title:?} enabled={enabled}", "  ".repeat(depth));
    }
    for child in children(element) {
        dump_menu(&child, depth + 1, budget);
    }
}

/// Ranges in `value` of static-text nodes that are mentions (their text starts with `@`).
fn mention_ranges(root: &AXUIElement, value: &str) -> Vec<(usize, usize)> {
    let units: Vec<u16> = value.encode_utf16().collect();
    let mut ranges = Vec::new();
    let mut budget = NODE_BUDGET;
    collect_mentions(root, &units, &mut ranges, TREE_DEPTH, &mut budget);
    ranges.sort_unstable();
    ranges.dedup();
    ranges
}

fn collect_mentions(
    element: &AXUIElement,
    units: &[u16],
    ranges: &mut Vec<(usize, usize)>,
    depth: usize,
    budget: &mut usize,
) {
    if *budget == 0 {
        return;
    }
    *budget -= 1;
    let role = text_attr(element, "AXRole").unwrap_or_default();
    if role == "AXStaticText" {
        let text = text_attr(element, "AXValue").unwrap_or_default();
        if text.starts_with('@') {
            let needle: Vec<u16> = text.encode_utf16().collect();
            if let Some(start) = find_units(units, &needle) {
                ranges.push((start, start + needle.len()));
            } else {
                println!("mention {text:?} is not a unique slice of AXValue");
            }
        }
    }
    if depth > 0 {
        for child in children(element) {
            collect_mentions(&child, units, ranges, depth - 1, budget);
        }
    }
}

fn count_role(element: &AXUIElement, role: &str, depth: usize) -> usize {
    let here = usize::from(text_attr(element, "AXRole").as_deref() == Some(role));
    if depth == 0 {
        return here;
    }
    here + children(element)
        .iter()
        .map(|child| count_role(child, role, depth - 1))
        .sum::<usize>()
}

fn find_units(haystack: &[u16], needle: &[u16]) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let first = haystack
        .windows(needle.len())
        .position(|window| window == needle)?;
    let another = haystack[first + 1..]
        .windows(needle.len())
        .any(|window| window == needle);
    (!another).then_some(first)
}

fn poll_text(
    element: &AXUIElement,
    addressing: Addressing,
    expected: &str,
    timeout: Duration,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if read_text(element, addressing).is_some_and(|text| same_text(&text, expected)) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// Equal once U+FEFF is ignored. Slack drops a trailing U+FEFF after a paste, which made the
/// whole-text check stop the first `patch` run after one span.
fn same_text(left: &str, right: &str) -> bool {
    let strip = |text: &str| {
        text.chars()
            .filter(|&c| c != '\u{FEFF}')
            .collect::<String>()
    };
    strip(left) == strip(right)
}

/// Polls `done` every 5 ms until it returns true or `limit` passes. Returns whether it did.
fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Polls `AXSelectedText` until it equals `expected` or `SELECTION_WAIT` runs out, and returns
/// the last read.
fn wait_for_selection(composer: &AXUIElement, expected: &str) -> String {
    let deadline = Instant::now() + SELECTION_WAIT;
    loop {
        let actual = text_attr(composer, "AXSelectedText").unwrap_or_default();
        if actual == expected || Instant::now() >= deadline {
            return actual;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn read_text(composer: &AXUIElement, addressing: Addressing) -> Option<String> {
    match addressing {
        Addressing::Range => text_attr(composer, "AXValue"),
        Addressing::Marker => marker_text(composer),
    }
}

/// The marker range for UTF-16 `start..end`, from `table` when there is one, else from a table
/// built for this call.
fn span_marker_range(
    composer: &AXUIElement,
    table: Option<&Markers>,
    start: usize,
    end: usize,
) -> std::result::Result<CFRetained<CFType>, AXError> {
    match table {
        Some(table) => marker_range_in(composer, table, start, end),
        None => marker_range(composer, start, end),
    }
}

/// Read-only: asks the composer for its RTF over the whole text and walks its style runs with
/// `AXStyleRangeForIndex`, to see whether rich content can be detected without selecting anything.
fn rtf() -> Result<()> {
    let composer = open_composer()?;
    let value = text_attr(&composer, "AXValue").unwrap_or_default();
    let units: Vec<u16> = value.encode_utf16().collect();
    println!("AXValue ({} units): {value:?}", units.len());
    let range = range_value(0, units.len()).ok_or("cannot build the range value")?;
    match copy_param(&composer, "AXRTFForRange", &range) {
        Ok(rtf) => match rtf.downcast::<CFData>() {
            Ok(data) => {
                let bytes = data.to_vec();
                println!("AXRTFForRange: {} bytes", bytes.len());
                println!("{}", String::from_utf8_lossy(&bytes));
            }
            Err(other) => println!("AXRTFForRange returned {other:?}"),
        },
        Err(status) => println!("AXRTFForRange -> {}", error_name(status)),
    }
    let mut index = 0;
    for run in 0..STYLE_RUN_LIMIT {
        if index >= units.len() {
            break;
        }
        let number = CFNumber::new_i64(i64::try_from(index).map_err(|err| err.to_string())?);
        match copy_param(&composer, "AXStyleRangeForIndex", &number) {
            Ok(value) => match cf_range(value) {
                Some((location, length)) if length > 0 => {
                    let end = (location + length).min(units.len());
                    println!(
                        "style run {run}: {location}..{end} {:?}",
                        utf16_slice(&units, location, end)
                    );
                    if end <= index {
                        break;
                    }
                    index = end;
                }
                other => {
                    println!("style run {run} at {index}: unusable range {other:?}");
                    break;
                }
            },
            Err(status) => {
                println!("AXStyleRangeForIndex({index}) -> {}", error_name(status));
                break;
            }
        }
    }
    Ok(())
}

/// The draft's paragraphs, read from the tree, or why it is not plain. Plain means every paragraph
/// is a group holding at most one static text, with no quote level and no block class. An empty
/// group is an empty paragraph (a blank line), which `AXValue` leaves out. Reads only the tree, so
/// nothing is selected.
fn plain_paragraphs(composer: &AXUIElement) -> std::result::Result<Vec<String>, String> {
    let mut paragraphs = Vec::new();
    for (index, paragraph) in children(composer).iter().enumerate() {
        let role = text_attr(paragraph, "AXRole").unwrap_or_default();
        if role != "AXGroup" {
            return Err(format!("child {index} is {role}"));
        }
        if text_attr(paragraph, "AXSubrole").as_deref() == Some("AXEmptyGroup") {
            paragraphs.push(String::new());
            continue;
        }
        let quote_level = copy_attr(paragraph, "AXBlockQuoteLevel")
            .ok()
            .and_then(|value| value.downcast_ref::<CFNumber>().and_then(CFNumber::as_i64))
            .unwrap_or(0);
        if quote_level > 0 {
            return Err(format!("paragraph {index} has quote level {quote_level}"));
        }
        let classes = copy_attr(paragraph, "AXDOMClassList")
            .ok()
            .and_then(|value| value.downcast_ref::<CFArray>().map(CFArray::len))
            .unwrap_or(0);
        if classes > 0 {
            return Err(format!("paragraph {index} has a block class"));
        }
        let inner = children(paragraph);
        let roles: Vec<String> = inner
            .iter()
            .map(|child| text_attr(child, "AXRole").unwrap_or_default())
            .collect();
        if roles.iter().any(|role| role != "AXStaticText") || inner.len() > 1 {
            return Err(format!("paragraph {index} holds {roles:?}"));
        }
        paragraphs.push(
            inner
                .first()
                .and_then(|text| text_attr(text, "AXValue"))
                .unwrap_or_default(),
        );
    }
    Ok(paragraphs)
}

/// UTF-16 lengths of the paragraphs.
fn paragraph_lengths(paragraphs: &[String]) -> Vec<usize> {
    paragraphs
        .iter()
        .map(|text| text.encode_utf16().count())
        .collect()
}

/// The offset `AXSelectedTextRange` reports for `within` units into paragraph `paragraph`.
/// Fitted to three drafts, not a documented rule: a paragraph counts its text length, an empty
/// paragraph counts 1, and a paragraph break counts 0.
fn editor_offset(lengths: &[usize], paragraph: usize, within: usize) -> usize {
    lengths[..paragraph]
        .iter()
        .map(|&len| len.max(1))
        .sum::<usize>()
        + within
}

/// The inverse of `editor_offset`: the paragraph and the position inside it. An offset on the
/// boundary between two paragraphs belongs to the earlier one.
fn locate_editor_offset(lengths: &[usize], offset: usize) -> Option<(usize, usize)> {
    let mut start = 0;
    for (index, &len) in lengths.iter().enumerate() {
        if offset <= start + len {
            return Some((index, offset - start));
        }
        start += len.max(1);
    }
    None
}

/// The offset in the paragraphs joined by one newline each.
fn joined_offset(lengths: &[usize], paragraph: usize, within: usize) -> usize {
    lengths[..paragraph]
        .iter()
        .map(|&len| len + 1)
        .sum::<usize>()
        + within
}

/// The inverse of `joined_offset`.
fn locate_joined_offset(lengths: &[usize], offset: usize) -> Option<(usize, usize)> {
    let mut start = 0;
    for (index, &len) in lengths.iter().enumerate() {
        if offset <= start + len {
            return Some((index, offset - start));
        }
        start += len + 1;
    }
    None
}

/// Replaces the whole value with `corrected` when the tree says the draft is plain, waits for the
/// tree to show the new paragraphs, puts the caret back where the fixes leave it, and samples the
/// caret and the selection so any jump or flash shows up. `corrected` has one newline between
/// paragraphs and must have as many paragraphs as the draft. Paragraphs are written with the
/// Unicode line separator, because a newline in the written value adds an empty paragraph. No
/// keys, no selection, no clipboard.
fn write_value(corrected: &str) -> Result<()> {
    let composer = open_composer()?;
    let caret = selected_range(&composer);
    let paragraphs = match plain_paragraphs(&composer) {
        Ok(paragraphs) => paragraphs,
        Err(reason) => {
            println!("tree check: not plain ({reason}); not writing");
            return Ok(());
        }
    };
    println!("tree check: plain; paragraphs {paragraphs:?}; caret {caret:?}");
    let wanted: Vec<String> = corrected.split('\n').map(str::to_owned).collect();
    if wanted.len() != paragraphs.len() {
        println!(
            "not writing: the draft has {} paragraph(s) and the corrected text {}",
            paragraphs.len(),
            wanted.len()
        );
        return Ok(());
    }
    let old_lengths = paragraph_lengths(&paragraphs);
    let new_lengths = paragraph_lengths(&wanted);
    let before = paragraphs.join("\n");
    let edits = word_edits(&before, corrected);
    let target = caret.and_then(|(location, _)| {
        let (paragraph, within) = locate_editor_offset(&old_lengths, location)?;
        let joined = joined_offset(&old_lengths, paragraph, within);
        let shift: isize = edits
            .iter()
            .filter(|edit| edit.end <= joined)
            .map(|edit| {
                let added = edit.replacement.encode_utf16().count();
                isize::try_from(added).unwrap_or(0)
                    - isize::try_from(edit.end - edit.start).unwrap_or(0)
            })
            .sum();
        let moved = joined.saturating_add_signed(shift);
        let (new_paragraph, new_within) = locate_joined_offset(&new_lengths, moved)?;
        println!(
            "caret: paragraph {paragraph} + {within} -> paragraph {new_paragraph} + {new_within}"
        );
        Some(editor_offset(&new_lengths, new_paragraph, new_within))
    });
    println!("{} edit(s); caret target {target:?}", edits.len());
    if options().dry {
        println!("--dry given; composer not changed");
        return Ok(());
    }

    let started = Instant::now();
    report(
        "set AXValue",
        set_attr(
            &composer,
            "AXValue",
            &CFString::from_str(&corrected.replace('\n', "\u{2028}")),
        ),
    );
    let mut widest_selection = 0;
    let mut last_caret = caret;
    let settled = loop {
        let now = selected_range(&composer);
        if let Some((_, length)) = now {
            widest_selection = widest_selection.max(length);
        }
        if now != last_caret {
            println!("  caret {now:?} at {:.2?}", started.elapsed());
            last_caret = now;
        }
        if plain_paragraphs(&composer).is_ok_and(|shown| shown == wanted) {
            break Some(started.elapsed());
        }
        if started.elapsed() >= Duration::from_secs(1) {
            break None;
        }
        thread::sleep(Duration::from_millis(5));
    };
    println!(
        "tree shows the new paragraphs after {settled:?}; widest selection seen: {widest_selection}"
    );
    println!("paragraphs now: {:?}", plain_paragraphs(&composer));

    if let Some(location) = target {
        let restored = Instant::now();
        report("set caret", select_range(&composer, location, 0));
        for wait in [0, 100, 300, 1000] {
            thread::sleep(Duration::from_millis(wait).saturating_sub(restored.elapsed()));
            println!(
                "  caret {:?} at {:.2?}",
                selected_range(&composer),
                restored.elapsed()
            );
        }
    }
    Ok(())
}

/// Selects UTF-16 `start..end` of the text `addressing` reads. `table` is only used with marker
/// addressing.
fn select_span(
    composer: &AXUIElement,
    addressing: Addressing,
    table: Option<&Markers>,
    start: usize,
    end: usize,
) -> AXError {
    match addressing {
        Addressing::Range => select_range(composer, start, end.saturating_sub(start)),
        Addressing::Marker => match span_marker_range(composer, table, start, end) {
            Ok(range) => set_attr(composer, "AXSelectedTextMarkerRange", &range),
            Err(status) => status,
        },
    }
}

/// What `AXStringForTextMarkerRange` reads for UTF-16 `start..end`, without selecting anything.
fn marker_span_text(
    composer: &AXUIElement,
    table: Option<&Markers>,
    start: usize,
    end: usize,
) -> std::result::Result<String, AXError> {
    let range = span_marker_range(composer, table, start, end)?;
    copy_param(composer, "AXStringForTextMarkerRange", &range)?
        .downcast::<CFString>()
        .map(|text| text.to_string())
        .map_err(|_| AXError::NoValue)
}

/// Puts the user's selection back, through the saved marker range when there is one.
fn restore_selection(
    composer: &AXUIElement,
    range: Option<(usize, usize)>,
    marker_range: Option<&CFType>,
) {
    if let Some(marker_range) = marker_range {
        report(
            "restore AXSelectedTextMarkerRange",
            set_attr(composer, "AXSelectedTextMarkerRange", marker_range),
        );
    } else if let Some((location, length)) = range {
        report(
            "restore AXSelectedTextRange",
            select_range(composer, location, length),
        );
    }
}

/// The composer's text as the text-marker API sees it.
fn marker_text(composer: &AXUIElement) -> Option<String> {
    let whole = copy_param(composer, "AXTextMarkerRangeForUIElement", composer).ok()?;
    copy_param(composer, "AXStringForTextMarkerRange", &whole)
        .ok()?
        .downcast::<CFString>()
        .ok()
        .map(|text| text.to_string())
}

/// One text marker per UTF-16 offset of the composer's marker string.
type MarkerTable = Vec<Option<CFRetained<CFType>>>;

/// A borrowed `MarkerTable`.
type Markers = [Option<CFRetained<CFType>>];

/// How many times a marker table was built, and the nanoseconds that took.
static MARKER_WALKS: AtomicU32 = AtomicU32::new(0);
static MARKER_WALK_NANOS: AtomicU64 = AtomicU64::new(0);

/// One text marker per UTF-16 offset of the composer's marker string, found by walking from the
/// composer's own start marker with `AXNextTextMarkerForTextMarker`. `AXTextMarkerForIndex`
/// counts over the whole Slack window in a space that does not line up with the composer's
/// string, so indexes cannot be used. Offsets that no marker lands on are left as `None`.
fn marker_table(
    composer: &AXUIElement,
    length: usize,
) -> std::result::Result<MarkerTable, AXError> {
    let whole = copy_param(composer, "AXTextMarkerRangeForUIElement", composer)?
        .downcast::<AXTextMarkerRange>()
        .map_err(|_| AXError::NoValue)?;
    // SAFETY: `whole` is a live AXTextMarkerRange.
    let start = unsafe { whole.start_marker() };
    let start: CFRetained<CFType> = start.into();
    let mut table: MarkerTable = vec![None; length + 1];
    let mut current = start.clone();
    for _ in 0..=length * 2 + 8 {
        let pair = CFArray::<CFType>::from_objects(&[&*start, &*current]);
        let covered = copy_param(composer, "AXTextMarkerRangeForUnorderedTextMarkers", &pair)
            .and_then(|range| copy_param(composer, "AXStringForTextMarkerRange", &range))?
            .downcast::<CFString>()
            .map_err(|_| AXError::NoValue)?
            .to_string()
            .encode_utf16()
            .count();
        if covered > length {
            break;
        }
        if table[covered].is_none() {
            table[covered] = Some(current.clone());
        }
        if covered == length {
            break;
        }
        let Ok(next) = copy_param(composer, "AXNextTextMarkerForTextMarker", &current) else {
            break;
        };
        current = next;
    }
    Ok(table)
}

/// Reads the composer's marker string and builds its marker table, and adds the time it took to
/// the walk counters.
fn build_marker_table(composer: &AXUIElement) -> std::result::Result<MarkerTable, AXError> {
    let started = Instant::now();
    let table = marker_text(composer)
        .ok_or(AXError::NoValue)
        .and_then(|text| marker_table(composer, text.encode_utf16().count()));
    MARKER_WALKS.fetch_add(1, Ordering::Relaxed);
    let nanos = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
    MARKER_WALK_NANOS.fetch_add(nanos, Ordering::Relaxed);
    table
}

/// Prints the walk counters when `addressing` uses marker tables.
fn print_marker_walks(addressing: Addressing) {
    if addressing != Addressing::Marker {
        return;
    }
    println!(
        "marker table walks: {} taking {:.2?} in total",
        MARKER_WALKS.load(Ordering::Relaxed),
        Duration::from_nanos(MARKER_WALK_NANOS.load(Ordering::Relaxed))
    );
}

/// A text-marker range from UTF-16 `start` to `end` of the composer's marker string, from a
/// table built for this call.
fn marker_range(
    composer: &AXUIElement,
    start: usize,
    end: usize,
) -> std::result::Result<CFRetained<CFType>, AXError> {
    marker_range_in(composer, &build_marker_table(composer)?, start, end)
}

/// Like `marker_range`, from a table built earlier.
fn marker_range_in(
    composer: &AXUIElement,
    table: &Markers,
    start: usize,
    end: usize,
) -> std::result::Result<CFRetained<CFType>, AXError> {
    let marker = |offset: usize| {
        table
            .get(offset)
            .and_then(Option::as_ref)
            .ok_or(AXError::NoValue)
    };
    let (from, to) = (marker(start)?, marker(end)?);
    let pair = CFArray::<CFType>::from_objects(&[&**from, &**to]);
    copy_param(composer, "AXTextMarkerRangeForUnorderedTextMarkers", &pair)
}

/// One-unit protected ranges for U+FFFC, which Chromium uses for embedded objects such as emoji.
fn placeholder_ranges(text: &str) -> Vec<(usize, usize)> {
    text.encode_utf16()
        .enumerate()
        .filter(|&(_, unit)| unit == 0xFFFC)
        .map(|(index, _)| (index, index + 1))
        .collect()
}

fn first_difference(left: &[u16], right: &[u16]) -> Option<usize> {
    left.iter()
        .zip(right)
        .position(|(a, b)| a != b)
        .or_else(|| (left.len() != right.len()).then(|| left.len().min(right.len())))
}

fn utf16_slice(units: &[u16], start: usize, end: usize) -> String {
    units
        .get(start..end)
        .map(String::from_utf16_lossy)
        .unwrap_or_default()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

// ---------------------------------------------------------------------------------------------
// Rich text inspection
// ---------------------------------------------------------------------------------------------

const TREE_DEPTH: usize = 8;
const TREE_BUDGET: usize = 400;
/// Attribute keys of an attributed-string run that mark a mention, emoji or link.
const RICH_RUN_KEYS: [&str; 3] = ["AXLink", "AXAttachment", "AXImage"];
const CUSTOM_DATA_TYPE: &str = "org.chromium.web-custom-data";
const TEXTY_KEY: &str = "slack/texty";

fn dump_tree(element: &AXUIElement, depth: usize, budget: &mut usize) {
    if *budget == 0 || depth > TREE_DEPTH {
        return;
    }
    *budget -= 1;
    let fields: Vec<String> = [
        "AXRole",
        "AXSubrole",
        "AXValue",
        "AXDescription",
        "AXTitle",
        "AXURL",
        "AXBlockQuoteLevel",
        "AXDOMClassList",
        "AXDOMIdentifier",
    ]
    .iter()
    .filter_map(|name| {
        let value = copy_attr(element, name).ok()?;
        let text = value
            .downcast_ref::<CFString>()
            .map_or_else(|| format!("{value:?}"), ToString::to_string);
        Some(format!("{name}={}", truncate(&text, 60)))
    })
    .collect();
    println!("{}{}", "  ".repeat(depth), fields.join(" "));
    for child in children(element) {
        dump_tree(&child, depth + 1, budget);
    }
}

fn collect_subtree(
    element: &AXUIElement,
    depth: usize,
    budget: &mut usize,
    out: &mut Vec<(usize, CFRetained<AXUIElement>)>,
) {
    if *budget == 0 || depth > TREE_DEPTH {
        return;
    }
    *budget -= 1;
    out.push((depth, CFRetained::from(element)));
    for child in children(element) {
        collect_subtree(&child, depth + 1, budget, out);
    }
}

#[derive(Clone, Copy)]
enum NameList {
    Plain,
    Parameterized,
    Actions,
}

fn name_list(element: &AXUIElement, list: NameList) -> std::result::Result<Vec<String>, AXError> {
    let mut out: *const CFArray = ptr::null();
    let status = match list {
        // SAFETY: `out` is a valid out-pointer for the duration of the call.
        NameList::Plain => unsafe { element.copy_attribute_names(NonNull::from(&mut out)) },
        // SAFETY: `out` is a valid out-pointer for the duration of the call.
        NameList::Parameterized => unsafe {
            element.copy_parameterized_attribute_names(NonNull::from(&mut out))
        },
        // SAFETY: `out` is a valid out-pointer for the duration of the call.
        NameList::Actions => unsafe { element.copy_action_names(NonNull::from(&mut out)) },
    };
    let Some(raw) = NonNull::new(out.cast_mut()).filter(|_| status == AXError::Success) else {
        return Err(status);
    };
    // SAFETY: the Copy rule hands back a retained array of CFString that we now own.
    let array: CFRetained<CFArray<CFString>> = unsafe { CFRetained::from_raw(raw.cast()) };
    Ok((0..array.len())
        .filter_map(|index| array.get(index))
        .map(|name| name.to_string())
        .collect())
}

fn names(element: &AXUIElement, list: NameList) -> String {
    match name_list(element, list) {
        Ok(items) => items.join(", "),
        Err(err) => error_name(err),
    }
}

fn copy_param(
    element: &AXUIElement,
    name: &str,
    parameter: &CFType,
) -> std::result::Result<CFRetained<CFType>, AXError> {
    let attribute = CFString::from_str(name);
    let mut out: *const CFType = ptr::null();
    // SAFETY: `out` is a valid out-pointer and both references outlive the call.
    let status = unsafe {
        element.copy_parameterized_attribute_value(&attribute, parameter, NonNull::from(&mut out))
    };
    if status != AXError::Success {
        return Err(status);
    }
    let raw = NonNull::new(out.cast_mut()).ok_or(AXError::NoValue)?;
    // SAFETY: the Copy rule hands back a retained object that we now own.
    Ok(unsafe { CFRetained::from_raw(raw) })
}

fn range_value(location: usize, length: usize) -> Option<CFRetained<AXValue>> {
    let mut range = CFRange {
        location: isize::try_from(location).ok()?,
        length: isize::try_from(length).ok()?,
    };
    // SAFETY: `range` is a CFRange and outlives the call.
    unsafe { AXValue::new(AXValueType::CFRange, NonNull::from(&mut range).cast()) }
}

/// Prints a string or attributed string run by run, and returns the runs that look rich.
fn describe(value: &CFType) -> Vec<(usize, usize)> {
    if let Some(text) = value.downcast_ref::<CFString>() {
        println!("string: {:?}", text.to_string());
        return Vec::new();
    }
    let Some(attributed) = value.downcast_ref::<CFAttributedString>() else {
        println!("{value:?}");
        return Vec::new();
    };
    let text = attributed
        .string()
        .map(|s| s.to_string())
        .unwrap_or_default();
    let units: Vec<u16> = text.encode_utf16().collect();
    println!("attributed string: {text:?}");

    let mut rich = Vec::new();
    let length = attributed.length();
    let mut location = 0;
    while location < length {
        let mut run = CFRange {
            location: 0,
            length: 0,
        };
        // SAFETY: `location` is inside the string and `run` outlives the call.
        let run_attributes = unsafe { attributed.attributes(location, &raw mut run) };
        let (Ok(start), Ok(len)) = (usize::try_from(run.location), usize::try_from(run.length))
        else {
            break;
        };
        let pairs = run_attributes
            .as_deref()
            .map(dictionary_pairs)
            .unwrap_or_default();
        let slice = units
            .get(start..start + len)
            .map(String::from_utf16_lossy)
            .unwrap_or_default();
        let is_rich = pairs
            .iter()
            .any(|(key, _)| RICH_RUN_KEYS.contains(&key.as_str()));
        println!(
            "{}{start}..{} {slice:?}",
            if is_rich { "RICH " } else { "     " },
            start + len
        );
        for (key, value) in &pairs {
            println!("        {key} = {}", truncate(value, 100));
        }
        if is_rich {
            rich.push((start, start + len));
        }
        if run.length <= 0 {
            break;
        }
        location = run.location + run.length;
    }
    rich
}

fn dictionary_pairs(dictionary: &CFDictionary) -> Vec<(String, String)> {
    let count = usize::try_from(dictionary.count()).unwrap_or_default();
    let mut keys = vec![ptr::null::<c_void>(); count];
    let mut values = vec![ptr::null::<c_void>(); count];
    // SAFETY: both buffers hold `count` pointers, which is what the call writes.
    unsafe { dictionary.keys_and_values(keys.as_mut_ptr(), values.as_mut_ptr()) };
    keys.iter()
        .zip(&values)
        .filter_map(|(&key, &value)| {
            // SAFETY: CF dictionaries hold CF objects; the pointers are borrowed from `dictionary`.
            let key = unsafe { key.cast::<CFType>().as_ref() }?;
            // SAFETY: as above.
            let value = unsafe { value.cast::<CFType>().as_ref() }?;
            let key = key
                .downcast_ref::<CFString>()
                .map_or_else(|| format!("{key:?}"), ToString::to_string);
            let value = value
                .downcast_ref::<CFString>()
                .map_or_else(|| format!("{value:?}"), ToString::to_string);
            Some((key, value))
        })
        .collect()
}

fn truncate(text: &str, max: usize) -> String {
    let flat = text.replace('\n', "\\n");
    if flat.chars().count() <= max {
        flat
    } else {
        format!("{}…", flat.chars().take(max).collect::<String>())
    }
}

/// Word ranges in UTF-16 units, split on whitespace.
fn word_ranges(units: &[u16]) -> Vec<(usize, usize)> {
    let is_break = |unit: u16| {
        unit == 0xFFFC || char::from_u32(u32::from(unit)).is_some_and(char::is_whitespace)
    };
    let mut words = Vec::new();
    let mut start = None;
    for (index, &unit) in units.iter().enumerate() {
        match (start, is_break(unit)) {
            (None, false) => start = Some(index),
            (Some(from), true) => {
                words.push((from, index));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(from) = start {
        words.push((from, units.len()));
    }
    words
}

struct Edit {
    start: usize,
    end: usize,
    replacement: String,
}

/// Trims any common UTF-16 prefix and suffix between `orig_units[edit.start..edit.end]` and
/// `edit.replacement`, without splitting UTF-16 surrogate pairs. Returns `None` if identical.
fn build_edits(
    original: &str,
    corrected: &str,
    units: &[u16],
    protected: &[(usize, usize)],
    write: SpanWrite,
) -> Vec<Edit> {
    word_edits(original, corrected)
        .into_iter()
        .filter(|edit| {
            let blocked = if write == SpanWrite::CaretKeys {
                overlaps_any(edit.start, edit.end, protected)
            } else {
                touches(edit.start, edit.end, protected)
            };
            println!(
                "{} {}..{} {:?}",
                if blocked { "drop" } else { "keep" },
                edit.start,
                edit.end,
                edit.replacement
            );
            !blocked
        })
        .filter_map(|edit| {
            if write == SpanWrite::CaretKeys {
                let (old_start, old_end) = (edit.start, edit.end);
                let trimmed = trim_edit(units, &edit);
                if let Some(ref next) = trimmed {
                    let del = utf16_slice(units, next.start, next.end).chars().count();
                    println!(
                        "trim {old_start}..{old_end} -> {}..{} (del {del}, ins {:?})",
                        next.start, next.end, next.replacement
                    );
                }
                trimmed
            } else {
                Some(edit)
            }
        })
        .collect()
}

fn trim_edit(orig_units: &[u16], edit: &Edit) -> Option<Edit> {
    let orig = orig_units.get(edit.start..edit.end)?;
    let repl: Vec<u16> = edit.replacement.encode_utf16().collect();

    let mut prefix = 0;
    while prefix < orig.len() && prefix < repl.len() && orig[prefix] == repl[prefix] {
        prefix += 1;
    }
    if prefix > 0 && (0xD800..=0xDBFF).contains(&orig[prefix - 1]) {
        prefix -= 1;
    }

    let mut suffix = 0;
    while suffix < (orig.len() - prefix)
        && suffix < (repl.len() - prefix)
        && orig[orig.len() - 1 - suffix] == repl[repl.len() - 1 - suffix]
    {
        suffix += 1;
    }
    if suffix > 0 && (0xDC00..=0xDFFF).contains(&orig[orig.len() - suffix]) {
        suffix -= 1;
    }

    let start = edit.start + prefix;
    let end = edit.end - suffix;
    let replacement = String::from_utf16_lossy(&repl[prefix..repl.len() - suffix]);
    if start == end && replacement.is_empty() {
        None
    } else {
        Some(Edit {
            start,
            end,
            replacement,
        })
    }
}

/// Adjusts a pre-edit UTF-16 caret offset for `edits` (sorted ascending, non-overlapping)
/// as they are applied from last to first.
fn adjust_caret_offset(mut caret: usize, edits: &[Edit]) -> usize {
    for edit in edits.iter().rev() {
        let repl_len = edit.replacement.encode_utf16().count();
        if caret >= edit.end {
            caret = caret.saturating_sub(edit.end.saturating_sub(edit.start)) + repl_len;
        } else if caret > edit.start {
            caret = edit.start + repl_len;
        }
    }
    caret
}

/// Word-level edits that turn `original` into `corrected`, in UTF-16 offsets of `original`.
fn word_edits(original: &str, corrected: &str) -> Vec<Edit> {
    let orig_units: Vec<u16> = original.encode_utf16().collect();
    let corr_units: Vec<u16> = corrected.encode_utf16().collect();
    let orig_words = word_ranges(&orig_units);
    let corr_words = word_ranges(&corr_units);
    let orig_text: Vec<String> = orig_words
        .iter()
        .map(|&(start, end)| utf16_slice(&orig_units, start, end))
        .collect();
    let corr_text: Vec<String> = corr_words
        .iter()
        .map(|&(start, end)| utf16_slice(&corr_units, start, end))
        .collect();
    let mut matched = lcs_pairs(&orig_text, &corr_text);
    matched.push((orig_text.len(), corr_text.len()));

    let mut edits = Vec::new();
    let (mut orig_index, mut corr_index) = (0, 0);
    for (next_orig, next_corr) in matched {
        if orig_index != next_orig || corr_index != next_corr {
            let orig_count = next_orig - orig_index;
            let corr_count = next_corr - corr_index;
            // One span per word when the two sides line up, so a change in bold and a
            // change in italic stay in their own Delta runs instead of one span across both.
            if orig_count == corr_count && orig_count > 0 {
                for step in 0..orig_count {
                    let (start, end) = orig_words[orig_index + step];
                    let (repl_start, repl_end) = corr_words[corr_index + step];
                    edits.push(Edit {
                        start,
                        end,
                        replacement: utf16_slice(&corr_units, repl_start, repl_end),
                    });
                }
            } else {
                let start = orig_words
                    .get(orig_index)
                    .map_or(orig_units.len(), |&(at, _)| at);
                let end = if next_orig > orig_index {
                    orig_words[next_orig - 1].1
                } else {
                    start
                };
                let repl_start = corr_words
                    .get(corr_index)
                    .map_or(corr_units.len(), |&(at, _)| at);
                let repl_end = if next_corr > corr_index {
                    corr_words[next_corr - 1].1
                } else {
                    repl_start
                };
                edits.push(Edit {
                    start,
                    end,
                    replacement: utf16_slice(&corr_units, repl_start, repl_end),
                });
            }
        }
        orig_index = next_orig + 1;
        corr_index = next_corr + 1;
    }
    edits
}

fn lcs_pairs(left: &[String], right: &[String]) -> Vec<(usize, usize)> {
    let mut scores = vec![vec![0_u32; right.len() + 1]; left.len() + 1];
    for row in (0..left.len()).rev() {
        for column in (0..right.len()).rev() {
            scores[row][column] = if left[row] == right[column] {
                scores[row + 1][column + 1] + 1
            } else {
                scores[row + 1][column].max(scores[row][column + 1])
            };
        }
    }
    let mut pairs = Vec::new();
    let (mut row, mut column) = (0, 0);
    while row < left.len() && column < right.len() {
        if left[row] == right[column] {
            pairs.push((row, column));
            row += 1;
            column += 1;
        } else if scores[row + 1][column] >= scores[row][column + 1] {
            row += 1;
        } else {
            column += 1;
        }
    }
    pairs
}

/// A span overlaps a protected range, or shares an edge with one.
fn overlaps_any(start: usize, end: usize, protected: &[(usize, usize)]) -> bool {
    protected.iter().any(|&(from, to)| start < to && from < end)
}

fn touches(start: usize, end: usize, protected: &[(usize, usize)]) -> bool {
    protected.iter().any(|&(from, to)| {
        let overlaps = start < to && from < end;
        let adjacent = end == from || start == to;
        let insert_on_it = start == end && (start == from || (start > from && start < to));
        overlaps || adjacent || insert_on_it
    })
}

const PLACEHOLDER: char = '\u{FFFC}';

struct OpSpan {
    index: usize,
    start: usize,
    end: usize,
    protected: bool,
}

fn plain_with_placeholders(ops: &[Value]) -> String {
    ops.iter()
        .map(|op| match op.get("insert") {
            Some(Value::String(text)) => text.clone(),
            _ => PLACEHOLDER.to_string(),
        })
        .collect()
}

fn plain_for_pasteboard(ops: &[Value]) -> String {
    ops.iter()
        .map(|op| match op.get("insert") {
            Some(Value::String(text)) => text.clone(),
            Some(value) => value
                .get("slackemoji")
                .and_then(|emoji| emoji.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("\u{FFFC}")
                .to_string(),
            None => String::new(),
        })
        .collect()
}

fn op_spans(ops: &[Value]) -> Vec<OpSpan> {
    let mut spans = Vec::new();
    let mut cursor = 0;
    for (index, op) in ops.iter().enumerate() {
        let length = match op.get("insert") {
            Some(Value::String(text)) => text.encode_utf16().count(),
            _ => 1,
        };
        spans.push(OpSpan {
            index,
            start: cursor,
            end: cursor + length,
            protected: is_protected_op(op),
        });
        cursor += length;
    }
    spans
}

/// Applies edits that sit inside one plain op. Returns the edits that do not.
fn apply_plain_edits(ops: &mut [Value], edits: &[Edit]) -> Vec<Edit> {
    let spans = op_spans(ops);
    let mut dropped = Vec::new();
    let mut landed: Vec<(usize, usize, usize, String)> = Vec::new();
    for edit in edits {
        let owner = spans
            .iter()
            .find(|span| !span.protected && span.start <= edit.start && edit.end <= span.end);
        match owner {
            Some(span) => landed.push((
                span.index,
                edit.start - span.start,
                edit.end - span.start,
                edit.replacement.clone(),
            )),
            None => dropped.push(Edit {
                start: edit.start,
                end: edit.end,
                replacement: edit.replacement.clone(),
            }),
        }
    }
    landed.sort_by_key(|item| std::cmp::Reverse(item.1));
    for (index, start, end, replacement) in landed {
        let Some(text) = ops[index].get("insert").and_then(Value::as_str) else {
            continue;
        };
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut updated = units[..start.min(units.len())].to_vec();
        updated.extend(replacement.encode_utf16());
        updated.extend(&units[end.min(units.len())..]);
        if let (Ok(updated), Some(insert)) =
            (String::from_utf16(&updated), ops[index].get_mut("insert"))
        {
            *insert = Value::String(updated);
        }
    }
    dropped
}

fn pack_pickle(entries: &[(String, String)]) -> Vec<u8> {
    let mut body = Vec::new();
    push_u32(&mut body, u32::try_from(entries.len()).unwrap_or(u32::MAX));
    for (key, value) in entries {
        push_string16(&mut body, key);
        push_string16(&mut body, value);
    }
    let mut blob = Vec::new();
    push_u32(&mut blob, u32::try_from(body.len()).unwrap_or(u32::MAX));
    blob.extend(body);
    blob
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_le_bytes());
}

fn push_string16(out: &mut Vec<u8>, text: &str) {
    let units: Vec<u16> = text.encode_utf16().collect();
    push_u32(out, u32::try_from(units.len()).unwrap_or(u32::MAX));
    for unit in units {
        out.extend(unit.to_le_bytes());
    }
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// Lists the pasteboard after a copy, decodes the Chromium custom data and prints the Delta ops.
fn inspect_copy(pasteboard: &NSPasteboard) -> Result<()> {
    let items = pasteboard.pasteboardItems().ok_or("no pasteboard items")?;
    let mut custom_data = None;
    for (index, item) in items.iter().enumerate() {
        println!("-- item {index}");
        for kind in &item.types() {
            let data = item.dataForType(&kind).map(|data| data.to_vec());
            println!("{kind}: {} bytes", data.as_ref().map_or(0, Vec::len));
            if kind.to_string() == CUSTOM_DATA_TYPE {
                custom_data = data;
            }
        }
        if let Some(plain) = item.stringForType(&NSString::from_str("public.utf8-plain-text")) {
            println!("plain text: {:?}", plain.to_string());
        }
    }

    let bytes = custom_data.ok_or(format!("no {CUSTOM_DATA_TYPE} on the pasteboard"))?;
    let entries = parse_custom_data(&bytes)?;
    println!("-- {CUSTOM_DATA_TYPE}: {} entries", entries.len());
    for (key, value) in &entries {
        println!("{key}: {} chars", value.chars().count());
    }
    let texty = entries
        .iter()
        .find(|(key, _)| key == TEXTY_KEY)
        .map(|(_, value)| value)
        .ok_or(format!("no {TEXTY_KEY} entry"))?;
    println!("{TEXTY_KEY} raw: {}", truncate(texty, 400));

    let delta: Value = serde_json::from_str(texty).map_err(|err| format!("{TEXTY_KEY}: {err}"))?;
    let ops = delta
        .get("ops")
        .and_then(Value::as_array)
        .ok_or("no ops array")?;
    println!("-- {} ops", ops.len());
    for (index, op) in ops.iter().enumerate() {
        println!(
            "{}#{index} {}",
            if is_protected_op(op) {
                "PROTECTED "
            } else {
                "          "
            },
            truncate(&op.to_string(), 160)
        );
    }
    Ok(())
}

/// An op is protected when it is not plain text: a non-string insert or any `slack*` attribute.
fn is_protected_op(op: &Value) -> bool {
    let embedded = !op.get("insert").is_some_and(Value::is_string);
    let slack_attribute = op
        .get("attributes")
        .and_then(Value::as_object)
        .is_some_and(|attributes| attributes.keys().any(|key| key.starts_with("slack")));
    embedded || slack_attribute
}

/// Decodes a Chromium custom-data Pickle: u32 payload size, u32 entry count, then key and value
/// string16 pairs, each a u32 length in UTF-16 units followed by the units padded to 4 bytes.
fn parse_custom_data(bytes: &[u8]) -> Result<Vec<(String, String)>> {
    let mut reader = PickleReader { bytes, offset: 0 };
    let payload = reader.u32()?;
    println!("pickle payload {payload} bytes, blob {} bytes", bytes.len());
    let count = reader.u32()?;
    (0..count)
        .map(|_| Ok((reader.string16()?, reader.string16()?)))
        .collect()
}

struct PickleReader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl PickleReader<'_> {
    fn take(&mut self, len: usize) -> Result<&[u8]> {
        let end = self.offset + len;
        let chunk = self
            .bytes
            .get(self.offset..end)
            .ok_or_else(|| format!("pickle truncated at byte {}", self.offset))?;
        self.offset = end.next_multiple_of(4);
        Ok(chunk)
    }

    fn u32(&mut self) -> Result<u32> {
        let chunk = self.take(4)?;
        let array: [u8; 4] = chunk.try_into().map_err(|_| "short u32".to_string())?;
        Ok(u32::from_le_bytes(array))
    }

    fn string16(&mut self) -> Result<String> {
        let units = usize::try_from(self.u32()?).map_err(|err| err.to_string())?;
        let chunk = self.take(units * 2)?;
        let units: Vec<u16> = chunk
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        String::from_utf16(&units).map_err(|err| err.to_string())
    }
}

// ---------------------------------------------------------------------------------------------
// Synthesised keys and the pasteboard
// ---------------------------------------------------------------------------------------------

const KEY_A: CGKeyCode = 0;
const KEY_C: CGKeyCode = 8;
const KEY_V: CGKeyCode = 9;
const KEY_BACKSPACE: CGKeyCode = 0x33;
/// Tells clipboard managers to skip a short-lived pasteboard write.
const TRANSIENT_TYPE: &str = "org.nspasteboard.TransientType";
/// How many cmd-A presses `post_command_key` has posted.
static SELECT_ALL_PRESSES: AtomicU32 = AtomicU32::new(0);

const MODIFIER_WAIT: Duration = Duration::from_secs(2);
const PASTEBOARD_WAIT: Duration = Duration::from_secs(1);

fn require_post_access() -> Result<()> {
    let granted = CGPreflightPostEventAccess();
    println!("CGPreflightPostEventAccess: {granted}");
    if granted {
        return Ok(());
    }
    CGRequestPostEventAccess();
    Err("grant this app Accessibility (it covers posting events) in System Settings > Privacy & Security, then rerun".into())
}

/// Waits for control and option to be released, as they are while the hotkey is held.
fn wait_for_modifiers_released() -> Result<()> {
    let deadline = Instant::now() + MODIFIER_WAIT;
    loop {
        let flags = CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState);
        if !flags.intersects(CGEventFlags::MaskControl | CGEventFlags::MaskAlternate) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("control or option still held after 2s; not posting keys".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// Posts cmd+`key` through the HID tap, only while Slack is frontmost and control/option are up.
fn post_command_key(key: CGKeyCode) -> Result<()> {
    wait_for_modifiers_released()?;
    let frontmost = frontmost_bundle_id();
    if frontmost != target_bundle_id() {
        return Err(format!(
            "{frontmost} is frontmost, not Slack; not posting keys"
        ));
    }
    for key_down in [true, false] {
        let event = CGEvent::new_keyboard_event(None, key, key_down)
            .ok_or("CGEventCreateKeyboardEvent failed")?;
        CGEvent::set_flags(Some(&event), CGEventFlags::MaskCommand);
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }
    if key == KEY_A {
        SELECT_ALL_PRESSES.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}

/// Copies the whole composer (selecting it first) or the existing selection, then waits for Slack
/// to write the pasteboard.
fn copy_composer(pasteboard: &NSPasteboard, change_count: isize, scope: Scope) -> Result<()> {
    if scope == Scope::Composer {
        post_command_key(KEY_A)?;
        thread::sleep(Duration::from_millis(50));
    }
    post_command_key(KEY_C)?;
    let deadline = Instant::now() + PASTEBOARD_WAIT;
    while pasteboard.changeCount() == change_count {
        if Instant::now() >= deadline {
            return Err("cmd-C did not change the pasteboard within 1s".into());
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

/// Every item and type on the pasteboard, so it can be put back exactly.
struct SavedPasteboard {
    change_count: isize,
    items: Vec<Vec<(String, Vec<u8>)>>,
}

fn save_pasteboard(pasteboard: &NSPasteboard) -> SavedPasteboard {
    let items = pasteboard
        .pasteboardItems()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item.types()
                        .iter()
                        .filter_map(|kind| {
                            let data = item.dataForType(&kind)?;
                            Some((kind.to_string(), data.to_vec()))
                        })
                        .collect()
                })
                .collect()
        })
        .unwrap_or_default();
    SavedPasteboard {
        change_count: pasteboard.changeCount(),
        items,
    }
}

fn custom_data(pasteboard: &NSPasteboard) -> Result<Vec<u8>> {
    let items = pasteboard.pasteboardItems().ok_or("no pasteboard items")?;
    for item in &items {
        for kind in &item.types() {
            if kind.to_string() == CUSTOM_DATA_TYPE {
                return item
                    .dataForType(&kind)
                    .map(|data| data.to_vec())
                    .ok_or_else(|| format!("{CUSTOM_DATA_TYPE} has no bytes"));
            }
        }
    }
    Err(format!("no {CUSTOM_DATA_TYPE} on the pasteboard"))
}

/// Replaces the pasteboard with one plain-text item, marked transient.
fn write_text(pasteboard: &NSPasteboard, text: &str) -> bool {
    write_pasteboard(
        pasteboard,
        &[vec![
            (
                "public.utf8-plain-text".to_string(),
                text.as_bytes().to_vec(),
            ),
            (TRANSIENT_TYPE.to_string(), vec![1]),
        ]],
    )
}

/// Types `text` as Unicode key events. The caller has already selected what it replaces.
fn post_unicode(text: &str) -> Result<()> {
    wait_for_modifiers_released()?;
    let frontmost = frontmost_bundle_id();
    if frontmost != target_bundle_id() {
        return Err(format!("{frontmost} is frontmost, not Slack; not typing"));
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    for unit in units {
        for key_down in [true, false] {
            let event = CGEvent::new_keyboard_event(None, 0, key_down)
                .ok_or("CGEventCreateKeyboardEvent failed")?;
            // SAFETY: `unit` is one UTF-16 code unit and outlives the call.
            unsafe {
                CGEvent::keyboard_set_unicode_string(Some(&event), 1, ptr::from_ref(&unit));
            };
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        }
        thread::sleep(Duration::from_millis(12));
    }
    Ok(())
}

fn marker_offset(composer: &AXUIElement, doc_start: &CFType, marker: &CFType) -> Option<usize> {
    let pair = CFArray::<CFType>::from_objects(&[doc_start, marker]);
    let range = copy_param(composer, "AXTextMarkerRangeForUnorderedTextMarkers", &pair).ok()?;
    let text = copy_param(composer, "AXStringForTextMarkerRange", &range).ok()?;
    let string = text.downcast::<CFString>().ok()?;
    Some(string.to_string().encode_utf16().count())
}

fn doc_start_marker(
    composer: &AXUIElement,
    table: Option<&Markers>,
) -> std::result::Result<CFRetained<CFType>, AXError> {
    if let Some(start) = table.and_then(|t| t.first()).and_then(Option::as_ref) {
        return Ok(start.clone());
    }
    let whole = copy_param(composer, "AXTextMarkerRangeForUIElement", composer)?
        .downcast::<AXTextMarkerRange>()
        .map_err(|_| AXError::IllegalArgument)?;
    // SAFETY: `whole` is a live AXTextMarkerRange.
    let start = unsafe { whole.start_marker() };
    Ok(start.into())
}

fn current_marker_caret(composer: &AXUIElement, table: Option<&Markers>) -> Option<usize> {
    let doc_start = doc_start_marker(composer, table).ok()?;
    let current = copy_attr(composer, "AXSelectedTextMarkerRange")
        .ok()?
        .downcast::<AXTextMarkerRange>()
        .ok()?;
    // SAFETY: `current` is a live AXTextMarkerRange.
    let cur_start: CFRetained<CFType> = unsafe { current.start_marker() }.into();
    // SAFETY: `current` is a live AXTextMarkerRange.
    let cur_end: CFRetained<CFType> = unsafe { current.end_marker() }.into();
    let start_off = marker_offset(composer, &doc_start, &cur_start)?;
    let end_off = marker_offset(composer, &doc_start, &cur_end)?;
    (start_off == end_off).then_some(start_off)
}

/// Sets a collapsed (`pos..pos`) marker caret and waits up to 500 ms for
/// `AXSelectedTextMarkerRange` to settle at `pos..pos` in marker offsets.
fn set_collapsed_caret(
    composer: &AXUIElement,
    table: Option<&Markers>,
    pos: usize,
) -> Result<Duration> {
    let doc_start = doc_start_marker(composer, table)
        .map_err(|status| format!("AXTextMarkerRangeForUIElement: {}", error_name(status)))?;
    let target = span_marker_range(composer, table, pos, pos)
        .map_err(|status| format!("collapsed marker {pos}..{pos}: {}", error_name(status)))?;
    let started = Instant::now();
    let status = set_attr(composer, "AXSelectedTextMarkerRange", &target);
    report(&format!("set collapsed caret {pos}..{pos}"), status);
    if status != AXError::Success {
        return Err(format!("set collapsed caret: {}", error_name(status)));
    }
    let deadline = started + Duration::from_millis(500);
    while Instant::now() < deadline {
        if let Ok(current) = copy_attr(composer, "AXSelectedTextMarkerRange")
            && let Ok(range) = current.downcast::<AXTextMarkerRange>()
        {
            // SAFETY: `range` is a live AXTextMarkerRange.
            let cur_start: CFRetained<CFType> = unsafe { range.start_marker() }.into();
            // SAFETY: `range` is a live AXTextMarkerRange.
            let cur_end: CFRetained<CFType> = unsafe { range.end_marker() }.into();
            if marker_offset(composer, &doc_start, &cur_start) == Some(pos)
                && marker_offset(composer, &doc_start, &cur_end) == Some(pos)
            {
                return Ok(started.elapsed());
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    println!(
        "collapsed caret timeout: AXSelectedTextRange={:?}, AXSelectedText={:?}",
        selected_range(composer),
        text_attr(composer, "AXSelectedText")
    );
    Err("collapsed caret did not settle at expected marker".into())
}

/// Sends `delete_count` Backspaces followed by `text` in chunks of up to 20 UTF-16 units
/// via a Private `CGEventSource` on the HID event tap, with no modifiers.
fn post_backspaces_and_unicode(delete_count: usize, text: &str) -> Result<()> {
    wait_for_modifiers_released()?;
    let frontmost = frontmost_bundle_id();
    if frontmost != target_bundle_id() {
        return Err(format!("{frontmost} is frontmost, not Slack; not typing"));
    }
    let source = CGEventSource::new(CGEventSourceStateID::Private);
    for _ in 0..delete_count {
        for key_down in [true, false] {
            let event = CGEvent::new_keyboard_event(source.as_deref(), KEY_BACKSPACE, key_down)
                .ok_or("CGEventCreateKeyboardEvent failed for Backspace")?;
            CGEvent::set_flags(Some(&event), CGEventFlags::empty());
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        }
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut offset = 0;
    while offset < units.len() {
        let mut end = (offset + 20).min(units.len());
        if end < units.len() && (0xD800..=0xDBFF).contains(&units[end - 1]) {
            end -= 1;
        }
        let chunk = &units[offset..end];
        let len = u64::try_from(chunk.len()).map_err(|err| err.to_string())?;
        for key_down in [true, false] {
            let event = CGEvent::new_keyboard_event(source.as_deref(), 0, key_down)
                .ok_or("CGEventCreateKeyboardEvent failed for Unicode")?;
            CGEvent::set_flags(Some(&event), CGEventFlags::empty());
            // SAFETY: `chunk` holds `len` valid UTF-16 code units for the duration of the call.
            unsafe {
                CGEvent::keyboard_set_unicode_string(Some(&event), len, chunk.as_ptr());
            }
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        }
        offset = end;
    }
    Ok(())
}

fn write_pasteboard(pasteboard: &NSPasteboard, items: &[Vec<(String, Vec<u8>)>]) -> bool {
    pasteboard.clearContents();
    let objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = items
        .iter()
        .map(|types| {
            let item = NSPasteboardItem::new();
            for (kind, data) in types {
                item.setData_forType(&NSData::with_bytes(data), &NSString::from_str(kind));
            }
            ProtocolObject::from_retained(item)
        })
        .collect();
    pasteboard.writeObjects(&NSArray::from_retained_slice(&objects))
}

/// Puts the saved clipboard back, unless someone else wrote after `expected_change_count`.
fn restore_pasteboard(
    pasteboard: &NSPasteboard,
    saved: &SavedPasteboard,
    expected_change_count: isize,
) {
    if pasteboard.changeCount() != expected_change_count {
        println!("clipboard changed by someone else; not restoring it");
        return;
    }
    let restored = saved.items.is_empty() || write_pasteboard(pasteboard, &saved.items);
    println!("clipboard restored: {restored}");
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
        target_bundle_id(),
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
    activate_slack();
    println!(
        "AXManualAccessibility = true -> {}",
        set_manual_accessibility(&slack, "AXManualAccessibility")
    );

    for left in (1..=options().countdown_secs).rev() {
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

fn is_settable_bool(element: &AXUIElement, name: &str) -> std::result::Result<bool, AXError> {
    let attribute = CFString::from_str(name);
    let mut settable = 0;
    // SAFETY: `settable` outlives the call.
    let status = unsafe { element.is_attribute_settable(&attribute, NonNull::from(&mut settable)) };
    if status == AXError::Success {
        Ok(settable != 0)
    } else {
        Err(status)
    }
}

fn is_settable(element: &AXUIElement, name: &str) -> String {
    match is_settable_bool(element, name) {
        Ok(val) => val.to_string(),
        Err(status) => error_name(status),
    }
}

/// The selection as (location, length) in UTF-16 units.
fn selected_range(element: &AXUIElement) -> Option<(usize, usize)> {
    copy_attr(element, "AXSelectedTextRange")
        .ok()
        .and_then(cf_range)
}

/// The (location, length) of an `AXValue` that wraps a `CFRange`.
fn cf_range(value: CFRetained<CFType>) -> Option<(usize, usize)> {
    let value = value.downcast::<AXValue>().ok()?;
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

#[cfg(test)]
mod tests {
    use super::{
        CLAUDE_BUNDLE_ID, DEFAULT_COUNTDOWN_SECS, GROK_BUNDLE_ID, Options, PassOne, Pump,
        SLACK_BUNDLE_ID, apply_plain_edits, editor_offset, first_difference, joined_offset,
        locate_editor_offset, locate_joined_offset, pack_pickle, parse_custom_data, parse_options,
        placeholder_ranges, same_text, touches, word_edits,
    };
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn editor_offsets_follow_the_three_recorded_drafts() {
        // "Helo wrold", "teh doc": the caret read 17 at the end.
        let two = [10, 7];
        assert_eq!(editor_offset(&two, 1, 7), 17);
        assert_eq!(locate_editor_offset(&two, 17), Some((1, 7)));
        // "Helo wrold,", a blank line, "teh doc": the caret read 19 at the end.
        let three = [11, 0, 7];
        assert_eq!(editor_offset(&three, 2, 7), 19);
        assert_eq!(locate_editor_offset(&three, 19), Some((2, 7)));
        // The boundary between two paragraphs belongs to the earlier one.
        assert_eq!(locate_editor_offset(&three, 11), Some((0, 11)));
        assert_eq!(locate_editor_offset(&three, 20), None);
    }

    #[test]
    fn joined_offsets_count_one_newline_per_break() {
        let three = [11, 0, 7];
        assert_eq!(joined_offset(&three, 2, 7), 20);
        assert_eq!(locate_joined_offset(&three, 12), Some((1, 0)));
        assert_eq!(locate_joined_offset(&three, 20), Some((2, 7)));
    }

    #[test]
    fn word_edits_replace_only_the_words_that_differ() {
        let edits = word_edits("Helo @Name can you chek", "Hello @Name can you check");
        let shown: Vec<_> = edits
            .iter()
            .map(|edit| (edit.start, edit.end, edit.replacement.as_str()))
            .collect();
        assert_eq!(shown, vec![(0, 4, "Hello"), (19, 23, "check")]);
    }

    #[test]
    fn a_span_touching_a_protected_range_is_dropped() {
        let protected = [(5, 10)];
        assert!(!touches(0, 4, &protected));
        assert!(touches(5, 8, &protected));
        assert!(touches(10, 12, &protected));
        assert!(touches(8, 8, &protected));
    }

    #[test]
    fn adjacent_word_changes_stay_separate_spans() {
        let edits = word_edits("tpyo italc tpyo", "typo italic typo");
        let shown: Vec<_> = edits.iter().map(|edit| edit.replacement.as_str()).collect();
        assert_eq!(shown, vec!["typo", "italic", "typo"]);
    }

    #[test]
    fn plain_edits_skip_a_protected_mention() {
        let mut delta = json!({"ops": [
            {"insert": "Helo "},
            {"attributes": {"slackmention": {"id": "U1"}}, "insert": "@Name"},
            {"insert": " chek"}
        ]});
        let ops = delta.get_mut("ops").unwrap().as_array_mut().unwrap();
        let plain = "Helo @Name chek";
        let dropped = apply_plain_edits(ops, &word_edits(plain, "Hello @Name check"));
        assert!(dropped.is_empty());
        assert_eq!(ops[0]["insert"], "Hello ");
        assert_eq!(ops[1]["insert"], "@Name");
        assert_eq!(ops[2]["insert"], " check");
    }

    #[test]
    fn no_options_gives_the_defaults_and_the_whole_command() {
        let (options, command) = parse_options(&["patch", "Hello"]).unwrap();
        assert_eq!(options, Options::default());
        assert_eq!(options.bundle_id, SLACK_BUNDLE_ID);
        assert!(!options.dry && !options.marker_cache && !options.stay_front);
        assert_eq!(options.pass_one, PassOne::Select);
        assert_eq!(options.delay, Duration::ZERO);
        assert_eq!(options.paste_gap, Duration::ZERO);
        assert_eq!(options.countdown_secs, DEFAULT_COUNTDOWN_SECS);
        assert_eq!(options.hold_secs, 0);
        assert_eq!(options.pump, Pump::CfRunLoop);
        assert_eq!(command, ["patch", "Hello"]);
    }

    #[test]
    fn every_option_is_read() {
        let args = [
            "--app",
            "claude",
            "--dry",
            "--marker-cache",
            "--pass-one",
            "verify",
            "--delay-ms",
            "250",
            "--paste-gap-ms",
            "40",
            "--countdown",
            "0",
            "--stay-front",
            "--hold-secs",
            "3",
            "--pump",
            "carbon",
            "patch-markers",
            "Hello",
        ];
        let (options, command) = parse_options(&args).unwrap();
        let expected = Options {
            bundle_id: CLAUDE_BUNDLE_ID.to_owned(),
            dry: true,
            marker_cache: true,
            pass_one: PassOne::Verify,
            delay: Duration::from_millis(250),
            paste_gap: Duration::from_millis(40),
            countdown_secs: 0,
            stay_front: true,
            hold_secs: 3,
            pump: Pump::Carbon,
        };
        assert_eq!(options, expected);
        assert_eq!(command, ["patch-markers", "Hello"]);
    }

    #[test]
    fn app_names_and_bundle_ids_resolve() {
        let bundle = |app| parse_options(&["--app", app]).unwrap().0.bundle_id;
        assert_eq!(bundle("slack"), SLACK_BUNDLE_ID);
        assert_eq!(bundle("grok"), GROK_BUNDLE_ID);
        assert_eq!(bundle("com.example.app"), "com.example.app");
    }

    #[test]
    fn an_unknown_option_is_an_error_that_names_it() {
        let err = parse_options(&["--dry", "--wat", "read"]).unwrap_err();
        assert!(err.contains("--wat"), "{err}");
    }

    #[test]
    fn a_missing_value_is_an_error_that_names_the_option() {
        for flag in [
            "--app",
            "--pass-one",
            "--delay-ms",
            "--paste-gap-ms",
            "--countdown",
            "--hold-secs",
            "--pump",
        ] {
            let err = parse_options(&[flag]).unwrap_err();
            assert!(err.contains(flag), "{flag}: {err}");
        }
    }

    #[test]
    fn a_non_numeric_number_is_an_error_that_names_the_option() {
        for flag in ["--delay-ms", "--paste-gap-ms", "--countdown", "--hold-secs"] {
            let err = parse_options(&[flag, "soon", "read"]).unwrap_err();
            assert!(err.contains(flag), "{flag}: {err}");
        }
        assert!(parse_options(&["--countdown", "-1"]).is_err());
    }

    #[test]
    fn a_bad_pass_one_or_pump_value_is_an_error() {
        let err = parse_options(&["--pass-one", "both"]).unwrap_err();
        assert!(err.contains("--pass-one"), "{err}");
        let err = parse_options(&["--pump", "gcd"]).unwrap_err();
        assert!(err.contains("--pump"), "{err}");
    }

    #[test]
    fn the_command_and_its_arguments_are_returned_untouched() {
        let args = ["--dry", "patch", "--not-a-flag", "--dry", "-x"];
        let (options, command) = parse_options(&args).unwrap();
        assert!(options.dry);
        assert_eq!(command, ["patch", "--not-a-flag", "--dry", "-x"]);

        let (options, command) = parse_options(&["write", "splice", "--dash"]).unwrap();
        assert_eq!(options, Options::default());
        assert_eq!(command, ["write", "splice", "--dash"]);
    }

    #[test]
    fn a_dropped_byte_order_mark_still_counts_as_the_same_text() {
        assert!(same_text("Helo the doc\u{FEFF}", "Helo the doc"));
        assert!(!same_text("Helo teh doc", "Helo the doc"));
    }

    #[test]
    fn object_replacement_characters_are_protected() {
        assert_eq!(placeholder_ranges("teh\u{FFFC} wrold"), vec![(3, 4)]);
        let edits = word_edits("teh\u{FFFC} wrold", "the\u{FFFC} world");
        let blocked: Vec<_> = edits
            .iter()
            .map(|edit| {
                touches(
                    edit.start,
                    edit.end,
                    &placeholder_ranges("teh\u{FFFC} wrold"),
                )
            })
            .collect();
        assert_eq!(blocked, vec![true, false]);
    }

    #[test]
    fn first_difference_reports_a_length_mismatch() {
        let left: Vec<u16> = "ab\nc".encode_utf16().collect();
        let right: Vec<u16> = "ab\nc\n".encode_utf16().collect();
        assert_eq!(first_difference(&left, &left), None);
        assert_eq!(first_difference(&left, &right), Some(4));
    }

    #[test]
    fn pickle_round_trip_keeps_the_texty_entry() {
        let entries = vec![
            ("public.utf8-plain-text".to_string(), "Helo".to_string()),
            ("slack/texty".to_string(), "{\"ops\":[]}".to_string()),
        ];
        let parsed = parse_custom_data(&pack_pickle(&entries)).unwrap();
        assert_eq!(parsed, entries);
    }

    #[test]
    fn trim_edit_shrinks_insertions_transpositions_and_deletions() {
        let trim = |orig: &str, repl: &str| {
            let units: Vec<u16> = orig.encode_utf16().collect();
            super::trim_edit(
                &units,
                &super::Edit {
                    start: 0,
                    end: units.len(),
                    replacement: repl.into(),
                },
            )
            .map(|e| (e.start, e.end, e.replacement))
        };

        assert_eq!(
            trim("acommodation", "accommodation"),
            Some((2, 2, "c".into()))
        );
        assert_eq!(trim("enviroment", "environment"), Some((6, 6, "n".into())));
        assert_eq!(trim("wrold", "world"), Some((1, 3, "or".into())));
        assert_eq!(trim("teh", "the"), Some((1, 3, "he".into())));
        assert_eq!(trim("helllo", "hello"), Some((4, 5, String::new())));
        assert_eq!(trim("same", "same"), None);
    }

    #[test]
    fn adjust_caret_offset_tracks_multi_span_edits() {
        // Two edits: 2..2 insert "c" (+1) and 10..13 replace "rob" -> "orld" (+1).
        let edits = vec![
            super::Edit {
                start: 2,
                end: 2,
                replacement: "c".into(),
            },
            super::Edit {
                start: 10,
                end: 13,
                replacement: "orld".into(),
            },
        ];
        assert_eq!(super::adjust_caret_offset(0, &edits), 0);
        assert_eq!(super::adjust_caret_offset(6, &edits), 7);
        assert_eq!(super::adjust_caret_offset(11, &edits), 15);
        assert_eq!(super::adjust_caret_offset(20, &edits), 22);
    }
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
