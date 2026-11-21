//! Spike: can Slacker read and write the Slack composer through the Accessibility API, and does a
//! Carbon hotkey register and fire? The second half probes the rich text editor: what the AX tree
//! exposes about mentions, emoji and links, and what Slack puts on the pasteboard.
//!
//! ```text
//! cargo run --example ax_spike -- probe
//! cargo run --example ax_spike -- inspect
//! cargo run --example ax_spike -- read
//! cargo run --example ax_spike -- write <ax-value|selection|select-all|splice> <text>
//! cargo run --example ax_spike -- hotkey [ctrl-opt-g|cmd-space] [seconds]
//! cargo run --example ax_spike -- structure
//! cargo run --example ax_spike -- delta
//! cargo run --example ax_spike -- offsets
//! cargo run --example ax_spike -- patch <corrected text>
//! cargo run --example ax_spike -- patch-keys <corrected text>
//! cargo run --example ax_spike -- delta-edit <corrected plain text>
//! cargo run --example ax_spike -- menu [paste]
//! ```
//!
//! The terminal that runs this needs the Accessibility permission. Every command that touches the
//! composer prints a countdown so there is time to click into it first. `delta` posts cmd-A and
//! cmd-C to Slack and replaces the clipboard for a moment, then restores it.

use std::env;
use std::ffi::c_void;
use std::process::ExitCode;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSApplicationActivationOptions, NSPasteboard, NSPasteboardItem, NSPasteboardWriting,
    NSRunningApplication, NSWorkspace,
};
use objc2_application_services::{
    AXError, AXIsProcessTrustedWithOptions, AXUIElement, AXValue, AXValueType,
    kAXTrustedCheckOptionPrompt,
};
use objc2_core_foundation::{
    CFArray, CFAttributedString, CFBoolean, CFDictionary, CFRange, CFRetained, CFRunLoop, CFString,
    CFType, Type, kCFRunLoopDefaultMode,
};
use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation, CGKeyCode,
    CGPreflightPostEventAccess, CGRequestPostEventAccess,
};
use objc2_foundation::{NSArray, NSData, NSString};
use serde_json::Value;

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
        ["structure"] => structure(),
        ["delta"] => delta(),
        ["offsets"] => offsets(),
        ["patch", corrected] => patch(corrected, SpanWrite::Paste),
        ["patch-keys", corrected] => patch(corrected, SpanWrite::Keys),
        ["delta-edit", corrected] => delta_edit(corrected),
        ["menu"] => menu(MenuRun::Inspect),
        ["menu", "paste"] => menu(MenuRun::PressPaste),
        _ => Err("usage: probe | inspect | read | write <ax-value|selection|select-all|splice> <text> | hotkey [combo] [seconds] | structure | delta | offsets | patch <corrected> | patch-keys <corrected> | delta-edit <corrected> | menu [paste]".into()),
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

/// Read-only: copies the whole composer with cmd-A, cmd-C, lists every pasteboard type, decodes
/// the Chromium custom data and prints the `slack/texty` ops. Restores the clipboard and selection.
fn delta() -> Result<()> {
    require_post_access()?;
    let composer = open_composer()?;
    let selection = selected_range(&composer);
    let pasteboard = NSPasteboard::generalPasteboard();
    let saved = save_pasteboard(&pasteboard);
    println!(
        "saved clipboard: {} item(s), changeCount {}",
        saved.items.len(),
        saved.change_count
    );

    let started = Instant::now();
    let outcome = copy_composer(&pasteboard, saved.change_count).and_then(|()| {
        println!("cmd-A, cmd-C landed after {:.2?}", started.elapsed());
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

#[derive(Clone, Copy)]
enum SpanWrite {
    Paste,
    Keys,
}

#[derive(Clone, Copy)]
enum MenuRun {
    Inspect,
    PressPaste,
}

/// Replaces the words that differ between the live `AXValue` and `corrected`. Pass one only
/// selects. Pass two pastes, or types, and only if every selected span matched.
fn patch(corrected: &str, write: SpanWrite) -> Result<()> {
    require_post_access()?;
    let composer = open_composer()?;
    let original = text_attr(&composer, "AXValue").ok_or("AXValue is unreadable")?;
    let selection = selected_range(&composer);
    println!("original-hex: {}", hex(original.as_bytes()));

    let protected = mention_ranges(&composer, &original);
    println!(
        "{} protected mention range(s); {} emoji image(s) have no AXValue range",
        protected.len(),
        count_role(&composer, "AXImage", TREE_DEPTH)
    );
    let edits: Vec<Edit> = word_edits(&original, corrected)
        .into_iter()
        .filter(|edit| {
            let blocked = touches(edit.start, edit.end, &protected);
            println!(
                "{} {}..{} {:?}",
                if blocked { "drop" } else { "keep" },
                edit.start,
                edit.end,
                edit.replacement
            );
            !blocked
        })
        .collect();

    let units: Vec<u16> = original.encode_utf16().collect();
    let mut pass_one_ok = true;
    for edit in edits.iter().rev() {
        let status = select_range(&composer, edit.start, edit.end.saturating_sub(edit.start));
        thread::sleep(Duration::from_millis(30));
        let expected = utf16_slice(&units, edit.start, edit.end);
        let actual = text_attr(&composer, "AXSelectedText").unwrap_or_default();
        let agrees = status == AXError::Success && actual == expected;
        pass_one_ok &= agrees;
        println!(
            "{} pass1 {}..{} expected {expected:?} got {actual:?}",
            if agrees { "ok " } else { "BAD" },
            edit.start,
            edit.end
        );
    }
    if let Some((location, length)) = selection {
        report(
            "restore selection after pass 1",
            select_range(&composer, location, length),
        );
    }
    if !pass_one_ok {
        println!("pass one failed; composer not changed");
        return Ok(());
    }
    if edits.is_empty() {
        println!("nothing to write");
        return Ok(());
    }
    if env::var("SPIKE_DRY").is_ok() {
        println!("SPIKE_DRY set; composer not changed");
        return Ok(());
    }

    write_spans(&composer, &edits, &units, write)
}

fn write_spans(
    composer: &AXUIElement,
    edits: &[Edit],
    units: &[u16],
    write: SpanWrite,
) -> Result<()> {
    let pasteboard = NSPasteboard::generalPasteboard();
    let saved = save_pasteboard(&pasteboard);
    let mut expected_units = units.to_vec();
    let mut applied = 0;
    for edit in edits.iter().rev() {
        let front = frontmost_bundle_id();
        let live = text_attr(composer, "AXValue").unwrap_or_default();
        let expected_now = String::from_utf16_lossy(&expected_units);
        if front != SLACK_BUNDLE_ID || live != expected_now {
            println!("stop: focus is {front} or the text changed before this span");
            break;
        }
        let count_before = pasteboard.changeCount();
        let started = Instant::now();
        report(
            "select span",
            select_range(composer, edit.start, edit.end.saturating_sub(edit.start)),
        );
        match write {
            SpanWrite::Keys => post_unicode(&edit.replacement)?,
            SpanWrite::Paste => {
                let placed = write_text(pasteboard.as_ref(), &edit.replacement);
                println!(
                    "pasteboard write: {placed} (took {:.2?})",
                    started.elapsed()
                );
                if pasteboard.changeCount() == count_before {
                    println!("stop: pasteboard did not change");
                    break;
                }
                let posted = Instant::now();
                post_command_key(KEY_V)?;
                println!("cmd-V posted after {:.2?}", posted.elapsed());
            }
        }
        let replacement: Vec<u16> = edit.replacement.encode_utf16().collect();
        let end = edit.end.min(expected_units.len());
        let start = edit.start.min(end);
        expected_units.splice(start..end, replacement);
        let expected_after = String::from_utf16_lossy(&expected_units);
        let arrived = poll_value(composer, &expected_after, PASTEBOARD_WAIT);
        println!(
            "{} span {}..{} -> {:?} ({:.2?})",
            if arrived { "ok " } else { "BAD" },
            edit.start,
            edit.end,
            edit.replacement,
            started.elapsed()
        );
        if !arrived {
            println!("stop: the composer does not match after {applied} span(s)");
            break;
        }
        applied += 1;
    }
    let restore_started = Instant::now();
    restore_pasteboard(&pasteboard, &saved, pasteboard.changeCount());
    println!("clipboard restore took {:.2?}", restore_started.elapsed());
    println!("applied {applied} of {} span(s)", edits.len());
    println!("after: {:?}", text_attr(composer, "AXValue"));
    Ok(())
}

/// Edits the plain runs of the `slack/texty` Delta and pastes the whole composer back.
fn delta_edit(corrected: &str) -> Result<()> {
    require_post_access()?;
    let composer = open_composer()?;
    let selection = selected_range(&composer);
    let pasteboard = NSPasteboard::generalPasteboard();
    let saved = save_pasteboard(&pasteboard);
    let outcome = (|| {
        copy_composer(pasteboard.as_ref(), saved.change_count)?;
        let bytes = custom_data(pasteboard.as_ref())?;
        let entries = parse_custom_data(&bytes)?;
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
            return Ok(());
        }
        if env::var("SPIKE_DRY").is_ok() {
            println!("SPIKE_DRY set; composer not changed");
            return Ok(());
        }
        let plain_text = plain_for_pasteboard(ops);
        let rewritten = serde_json::to_string(&delta).map_err(|err| err.to_string())?;
        let mut packed_entries = entries;
        for (key, value) in &mut packed_entries {
            if key == TEXTY_KEY {
                value.clone_from(&rewritten);
            }
        }
        let blob = pack_pickle(&packed_entries);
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
        println!(
            "write {wrote}, read-back matches {}, {:.2?}",
            read_back == blob,
            started.elapsed()
        );
        if read_back != blob {
            println!("not pasting: the pasteboard did not return the blob");
            return Ok(());
        }
        let pasted = Instant::now();
        post_command_key(KEY_A)?;
        thread::sleep(Duration::from_millis(50));
        post_command_key(KEY_V)?;
        thread::sleep(Duration::from_millis(300));
        println!("select-all and paste took {:.2?}", pasted.elapsed());
        println!("after: {:?}", text_attr(&composer, "AXValue"));
        Ok(())
    })();
    let restore_started = Instant::now();
    restore_pasteboard(&pasteboard, &saved, pasteboard.changeCount());
    println!("clipboard restore took {:.2?}", restore_started.elapsed());
    if let Some((location, length)) = selection {
        if outcome.is_err() || env::var("SPIKE_DRY").is_ok() {
            report(
                "restore selection",
                select_range(&composer, location, length),
            );
        }
    }
    outcome
}

/// Prints Slack's Edit menu items. `paste` presses Paste over the first word.
fn menu(run: MenuRun) -> Result<()> {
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

fn activate_slack() {
    let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(
        SLACK_BUNDLE_ID,
    ));
    if let Some(app) = apps.firstObject() {
        let ok = app.activateWithOptions(NSApplicationActivationOptions::empty());
        println!("activate Slack: {ok}");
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

fn poll_value(element: &AXUIElement, expected: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if text_attr(element, "AXValue").as_deref() == Some(expected) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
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

#[derive(Clone, Copy)]
enum NameList {
    Plain,
    Parameterized,
}

fn names(element: &AXUIElement, list: NameList) -> String {
    let mut out: *const CFArray = ptr::null();
    let status = match list {
        // SAFETY: `out` is a valid out-pointer for the duration of the call.
        NameList::Plain => unsafe { element.copy_attribute_names(NonNull::from(&mut out)) },
        // SAFETY: `out` is a valid out-pointer for the duration of the call.
        NameList::Parameterized => unsafe {
            element.copy_parameterized_attribute_names(NonNull::from(&mut out))
        },
    };
    let Some(raw) = NonNull::new(out.cast_mut()).filter(|_| status == AXError::Success) else {
        return error_name(status);
    };
    // SAFETY: the Copy rule hands back a retained array of CFString that we now own.
    let array: CFRetained<CFArray<CFString>> = unsafe { CFRetained::from_raw(raw.cast()) };
    (0..array.len())
        .filter_map(|index| array.get(index))
        .map(|name| name.to_string())
        .collect::<Vec<_>>()
        .join(", ")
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
    let is_space = |unit: u16| char::from_u32(u32::from(unit)).is_some_and(char::is_whitespace);
    let mut words = Vec::new();
    let mut start = None;
    for (index, &unit) in units.iter().enumerate() {
        match (start, is_space(unit)) {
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
    while out.len() % 4 != 0 {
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
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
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
/// Tells clipboard managers to skip a short-lived pasteboard write.
const TRANSIENT_TYPE: &str = "org.nspasteboard.TransientType";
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
    if frontmost != SLACK_BUNDLE_ID {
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
    Ok(())
}

/// Selects the whole composer and copies it, then waits for Slack to write the pasteboard.
fn copy_composer(pasteboard: &NSPasteboard, change_count: isize) -> Result<()> {
    post_command_key(KEY_A)?;
    thread::sleep(Duration::from_millis(50));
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
    if frontmost != SLACK_BUNDLE_ID {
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
    activate_slack();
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

#[cfg(test)]
mod tests {
    use super::{apply_plain_edits, pack_pickle, parse_custom_data, touches, word_edits};
    use serde_json::json;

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
    fn pickle_round_trip_keeps_the_texty_entry() {
        let entries = vec![
            ("public.utf8-plain-text".to_string(), "Helo".to_string()),
            ("slack/texty".to_string(), "{\"ops\":[]}".to_string()),
        ];
        let parsed = parse_custom_data(&pack_pickle(&entries)).unwrap();
        assert_eq!(parsed, entries);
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
