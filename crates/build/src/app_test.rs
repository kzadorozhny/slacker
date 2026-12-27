//! Tier 3 live AppKit/AX host smoke verification against `dist/Slacker.app` (`slacker-b87`).
//!
//! Pure parsing, coordinate conversion, command-builder, and invariant-assertion helpers
//! are unit-tested inside this module with zero GUI dependencies so `mise run check` stays
//! fast and deterministic.

use std::env;
use std::ffi::OsString;
use std::fs::{self, DirBuilder};
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use duct::cmd as duct_cmd;
use serde_json::{Value as JsonValue, json};

use crate::bundle::bundle;
use crate::cmd;
use crate::paths::{BuildProfile, EXEC_NAME};
use crate::run::open_args;
use crate::signing::SigningMode;

const APP_TEST_DIR_ENV: &str = "SLACKER_APP_TEST_DIR";
const COMMAND_FILE_NAME: &str = "command.json";
const COMMAND_TMP_FILE_NAME: &str = "command.json.tmp";
const STATE_FILE_NAME: &str = "state.json";
const TEST_SUGGESTED_TEXT: &str = "The quick brown fox jumps cleanly.";
const INITIAL_FIELD_TEXT: &str = "teh quick brown fox";
const INITIAL_SEL_LOCATION: i64 = 4;
const INITIAL_SEL_LENGTH: i64 = 5;

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(15);
const STATE_TIMEOUT: Duration = Duration::from_secs(8);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const SETTLE_DELAY: Duration = Duration::from_millis(350);
const QUIT_TIMEOUT: Duration = Duration::from_secs(2);

const EXPECTED_MENU_ITEMS: &[&str] = &["Apps", "Open Editor", "Settings…", "Quit Slacker"];

const SWIFT_PREFLIGHT: &str = r#"
import ApplicationServices
import CoreGraphics
import Foundation

let payload: [String: Bool] = [
    "ax_trusted": AXIsProcessTrusted(),
    "screen_recording": CGPreflightScreenCaptureAccess(),
]
let data = try JSONSerialization.data(withJSONObject: payload)
print(String(decoding: data, as: UTF8.self))
"#;

const SWIFT_PROBE: &str = r#"
import ApplicationServices
import CoreGraphics
import Foundation

enum ProbeError: Error, CustomStringConvertible {
    case message(String)
    var description: String {
        switch self {
        case .message(let msg): return msg
        }
    }
}

func emit(_ object: [String: Any]) throws {
    let data = try JSONSerialization.data(withJSONObject: object)
    print(String(decoding: data, as: UTF8.self))
    fflush(stdout)
}

func axString(_ element: AXUIElement, _ attr: String) -> String? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, attr as CFString, &value) == .success else {
        return nil
    }
    return value as? String
}

func axElement(_ element: AXUIElement, _ attr: String) -> AXUIElement? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, attr as CFString, &value) == .success,
          let raw = value,
          CFGetTypeID(raw) == AXUIElementGetTypeID()
    else {
        return nil
    }
    return (raw as! AXUIElement)
}

func axElements(_ element: AXUIElement, _ attr: String) -> [AXUIElement] {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, attr as CFString, &value) == .success,
          let array = value as? [AXUIElement]
    else {
        return []
    }
    return array
}

func axRect(_ element: AXUIElement) -> CGRect? {
    var posValue: CFTypeRef?
    var sizeValue: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, kAXPositionAttribute as CFString, &posValue) == .success,
          AXUIElementCopyAttributeValue(element, kAXSizeAttribute as CFString, &sizeValue) == .success,
          let posRaw = posValue,
          let sizeRaw = sizeValue,
          CFGetTypeID(posRaw) == AXValueGetTypeID(),
          CFGetTypeID(sizeRaw) == AXValueGetTypeID()
    else {
        return nil
    }
    var origin = CGPoint.zero
    var size = CGSize.zero
    guard AXValueGetValue(posRaw as! AXValue, .cgPoint, &origin),
          AXValueGetValue(sizeRaw as! AXValue, .cgSize, &size)
    else {
        return nil
    }
    return CGRect(origin: origin, size: size)
}

func runWindowInfo(args: [String]) throws {
    guard args.count == 2,
          let pid = Int32(args[0]),
          let windowID = Int(args[1])
    else {
        throw ProbeError.message("usage: window-info <pid> <windowID>")
    }
    let options: CGWindowListOption = [.optionAll]
    guard let list = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]] else {
        throw ProbeError.message("CGWindowListCopyWindowInfo returned nil")
    }
    for entry in list {
        guard let ownerPID = entry[kCGWindowOwnerPID as String] as? Int,
              let number = entry[kCGWindowNumber as String] as? Int,
              ownerPID == Int(pid),
              number == windowID
        else {
            continue
        }
        let layer = entry[kCGWindowLayer as String] as? Int ?? -1
        let alpha = entry[kCGWindowAlpha as String] as? Double ?? 0.0
        let onscreen = entry[kCGWindowIsOnscreen as String] as? Bool ?? false
        var out: [String: Any] = [
            "found": true,
            "owner_pid": ownerPID,
            "window_id": number,
            "layer": layer,
            "alpha": alpha,
            "is_onscreen": onscreen,
        ]
        if let bounds = entry[kCGWindowBounds as String] as? [String: Any] {
            out["bounds"] = bounds
        }
        try emit(out)
        return
    }
    try emit(["found": false, "owner_pid": pid, "window_id": windowID])
}

func runClick(args: [String]) throws {
    guard args.count == 2,
          let x = Double(args[0]),
          let y = Double(args[1])
    else {
        throw ProbeError.message("usage: click <cg_x> <cg_y>")
    }
    let point = CGPoint(x: x, y: y)
    guard let down = CGEvent(
        mouseEventSource: nil,
        mouseType: .leftMouseDown,
        mouseCursorPosition: point,
        mouseButton: .left
    ),
    let up = CGEvent(
        mouseEventSource: nil,
        mouseType: .leftMouseUp,
        mouseCursorPosition: point,
        mouseButton: .left
    ) else {
        throw ProbeError.message("failed to create CGEvent mouse click")
    }
    down.post(tap: .cghidEventTap)
    usleep(30_000)
    up.post(tap: .cghidEventTap)
    try emit(["clicked": true, "x": x, "y": y])
}

func axActionNames(_ element: AXUIElement) -> [String] {
    var names: CFArray?
    guard AXUIElementCopyActionNames(element, &names) == .success,
          let array = names as? [String]
    else {
        return []
    }
    return array
}

func readMenuTitles(_ item: AXUIElement) -> [String] {
    var titles: [String] = []
    for child in axElements(item, kAXChildrenAttribute as String) {
        let role = axString(child, kAXRoleAttribute as String) ?? ""
        if role == kAXMenuRole as String {
            for entry in axElements(child, kAXChildrenAttribute as String) {
                if let title = axString(entry, kAXTitleAttribute as String), !title.isEmpty {
                    titles.append(title)
                }
            }
        }
    }
    return titles
}

func pressEscape() {
    if let escDown = CGEvent(keyboardEventSource: nil, virtualKey: 53, keyDown: true),
       let escUp = CGEvent(keyboardEventSource: nil, virtualKey: 53, keyDown: false) {
        escDown.post(tap: .cghidEventTap)
        usleep(15_000)
        escUp.post(tap: .cghidEventTap)
    }
}

func runMenuBarItems(args: [String]) throws {
    guard args.count == 1, let pid = Int32(args[0]) else {
        throw ProbeError.message("usage: menu-bar-items <pid>")
    }
    let app = AXUIElementCreateApplication(pid)
    var extras: [AXUIElement] = []
    for _ in 0..<20 {
        if let bar = axElement(app, kAXExtrasMenuBarAttribute as String) {
            extras = axElements(bar, kAXChildrenAttribute as String)
        }
        if extras.isEmpty, let bar = axElement(app, kAXMenuBarAttribute as String) {
            extras = axElements(bar, kAXChildrenAttribute as String)
        }
        if !extras.isEmpty {
            break
        }
        usleep(100_000)
    }
    if extras.isEmpty {
        try emit(["status_item_count": 0, "descriptions": [], "menu_items": []])
        return
    }
    let descriptions = extras.compactMap {
        axString($0, kAXDescriptionAttribute as String) ?? axString($0, kAXTitleAttribute as String)
    }
    let item = extras[0]
    let actions = axActionNames(item)
    var titles: [String] = []
    var openMethod = "none"
    var lastError = ""

    // Wait briefly and retry AXPress / AXShowMenu / CGEvent click as ControlCenter registers the item.
    for _ in 0..<6 {
        let pressErr = AXUIElementPerformAction(item, kAXPressAction as CFString)
        if pressErr == .success {
            openMethod = "AXPress"
            usleep(250_000)
            titles = readMenuTitles(item)
            if !titles.isEmpty { break }
        } else {
            lastError = "AXPress=\(pressErr.rawValue)"
        }
        let showMenuErr = AXUIElementPerformAction(item, kAXShowMenuAction as CFString)
        if showMenuErr == .success {
            openMethod = "AXShowMenu"
            usleep(250_000)
            titles = readMenuTitles(item)
            if !titles.isEmpty { break }
        } else {
            lastError += " AXShowMenu=\(showMenuErr.rawValue)"
        }
        usleep(150_000)
    }
    if titles.isEmpty, let rect = axRect(item), rect.width > 0, rect.height > 0 {
        let center = CGPoint(x: rect.midX, y: rect.midY)
        if let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: center, mouseButton: .left),
           let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: center, mouseButton: .left) {
            down.post(tap: .cghidEventTap)
            usleep(30_000)
            up.post(tap: .cghidEventTap)
            openMethod = "CGEvent"
            usleep(250_000)
            titles = readMenuTitles(item)
        }
    }
    for menu in axElements(item, kAXChildrenAttribute as String) {
        _ = AXUIElementPerformAction(menu, kAXCancelAction as CFString)
    }
    _ = AXUIElementPerformAction(item, kAXCancelAction as CFString)
    pressEscape()
    usleep(150_000)
    try emit([
        "status_item_count": extras.count,
        "descriptions": descriptions,
        "menu_items": titles,
        "actions": actions,
        "open_method": openMethod,
        "last_error": lastError,
    ])
}

func runFindButton(args: [String]) throws {
    guard args.count >= 2, let pid = Int32(args[0]) else {
        throw ProbeError.message("usage: find-button <pid> <label> [label...]")
    }
    let wanted = Set(args.dropFirst().map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() })
    let app = AXUIElementCreateApplication(pid)
    var queue: [(AXUIElement, Int)] = []
    for window in axElements(app, kAXWindowsAttribute as String) {
        queue.append((window, 0))
    }
    var visited = 0
    var seenButtons: [String] = []
    while !queue.isEmpty && visited < 400 {
        let (node, depth) = queue.removeFirst()
        visited += 1
        let role = axString(node, kAXRoleAttribute as String) ?? ""
        let title = axString(node, kAXTitleAttribute as String) ?? ""
        let desc = axString(node, kAXDescriptionAttribute as String) ?? ""
        if role == kAXButtonRole as String {
            seenButtons.append("title=\(title)|desc=\(desc)")
            let titleMatch = wanted.contains(title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
            let descMatch = wanted.contains(desc.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
            if titleMatch || descMatch {
                if let rect = axRect(node) {
                    try emit([
                        "found": true,
                        "title": title,
                        "description": desc,
                        "x": rect.origin.x,
                        "y": rect.origin.y,
                        "width": rect.size.width,
                        "height": rect.size.height,
                        "cg_center_x": rect.midX,
                        "cg_center_y": rect.midY,
                    ])
                    return
                }
            }
        }
        if depth < 12 {
            for child in axElements(node, kAXChildrenAttribute as String) {
                queue.append((child, depth + 1))
            }
        }
    }
    try emit([
        "found": false,
        "visited": visited,
        "window_count": axElements(app, kAXWindowsAttribute as String).count,
        "seen_buttons": seenButtons,
    ])
}

do {
    let args = Array(CommandLine.arguments.dropFirst())
    guard let cmd = args.first else {
        throw ProbeError.message("missing subcommand")
    }
    let rest = Array(args.dropFirst())
    switch cmd {
    case "window-info":
        try runWindowInfo(args: rest)
    case "click":
        try runClick(args: rest)
    case "menu-bar-items":
        try runMenuBarItems(args: rest)
    case "find-button":
        try runFindButton(args: rest)
    default:
        throw ProbeError.message("unknown subcommand: \(cmd)")
    }
} catch {
    fputs("\(error)\n", stderr)
    exit(1)
}
"#;

const SWIFT_TARGET_FIXTURE: &str = r#"
import AppKit
import Foundation

final class FixtureController: NSObject, NSApplicationDelegate {
    private let window: NSWindow
    private let field: NSTextField
    private var mouseDownCount = 0
    private var lastMouseDownX: Double?
    private var lastMouseDownY: Double?
    private var monitor: Any?

    override init() {
        let frame = NSRect(x: 240, y: 260, width: 460, height: 180)
        window = NSWindow(
            contentRect: frame,
            styleMask: [.titled, .closable, .miniaturizable],
            backing: .buffered,
            defer: false
        )
        window.title = "Slacker App Test Target"
        field = NSTextField(string: "teh quick brown fox")
        field.isEditable = true
        field.isSelectable = true
        field.isBezeled = true
        field.frame = NSRect(x: 24, y: 74, width: 412, height: 32)
        super.init()
        if let content = window.contentView {
            content.addSubview(field)
        }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        window.makeFirstResponder(field)
        if let editor = field.currentEditor() {
            editor.selectedRange = NSRange(location: 4, length: 5)
        }

        monitor = NSEvent.addLocalMonitorForEvents(matching: .leftMouseDown) { [weak self] event in
            guard let self, event.window === self.window else {
                return event
            }
            let local = self.field.convert(event.locationInWindow, from: nil)
            if self.field.bounds.contains(local) {
                self.mouseDownCount += 1
                let screenPoint = self.window.convertPoint(toScreen: event.locationInWindow)
                self.lastMouseDownX = screenPoint.x
                self.lastMouseDownY = screenPoint.y
            }
            return event
        }

        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) { [weak self] in
            self?.emitSnapshot(event: "ready")
        }

        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            while let line = readLine() {
                let cmd = line.trimmingCharacters(in: .whitespacesAndNewlines)
                DispatchQueue.main.async {
                    guard let self else { return }
                    switch cmd {
                    case "snapshot":
                        self.emitSnapshot(event: "snapshot")
                    case "reset_clicks":
                        self.mouseDownCount = 0
                        self.lastMouseDownX = nil
                        self.lastMouseDownY = nil
                        self.emitSnapshot(event: "snapshot")
                    case "quit":
                        if let monitor = self.monitor {
                            NSEvent.removeMonitor(monitor)
                            self.monitor = nil
                        }
                        NSApp.terminate(nil)
                    default:
                        self.emitSnapshot(event: "error")
                    }
                }
                if cmd == "quit" {
                    break
                }
            }
            DispatchQueue.main.async {
                NSApp.terminate(nil)
            }
        }
    }

    private func emitSnapshot(event: String) {
        let fieldRectInWindow = field.convert(field.bounds, to: nil)
        let fieldRectOnScreen = window.convertToScreen(fieldRectInWindow)
        let winFrame = window.frame
        let range = field.currentEditor()?.selectedRange ?? NSRange(location: -1, length: 0)
        let primaryHeight = NSScreen.screens.first?.frame.height ?? 900.0
        let frontmostPID = NSWorkspace.shared.frontmostApplication?.processIdentifier ?? -1
        var payload: [String: Any] = [
            "event": event,
            "pid": ProcessInfo.processInfo.processIdentifier,
            "window_id": window.windowNumber,
            "frontmost_pid": frontmostPID,
            "primary_screen_height": primaryHeight,
            "is_active": NSApp.isActive,
            "is_key_window": window.isKeyWindow,
            "field_text": field.stringValue,
            "selected_range": [
                "location": range.location,
                "length": range.length,
            ],
            "window_frame": rectDict(winFrame),
            "field_frame": rectDict(fieldRectOnScreen),
            "mouse_down_count": mouseDownCount,
        ]
        if let x = lastMouseDownX, let y = lastMouseDownY {
            payload["last_mouse_down_screen"] = ["x": x, "y": y]
        }
        if let data = try? JSONSerialization.data(withJSONObject: payload) {
            print(String(decoding: data, as: UTF8.self))
            fflush(stdout)
        }
    }

    private func rectDict(_ rect: NSRect) -> [String: Double] {
        [
            "x": rect.origin.x,
            "y": rect.origin.y,
            "width": rect.size.width,
            "height": rect.size.height,
        ]
    }
}

let app = NSApplication.shared
let controller = FixtureController()
app.delegate = controller
app.run()
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureMode {
    Disabled,
    Enabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShadowMode {
    Include,
    Omit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TccStatus {
    ax_trusted: bool,
    screen_recording: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct RectF {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RangeInfo {
    location: i64,
    length: i64,
}

#[derive(Debug, Clone, PartialEq)]
struct TargetSnapshot {
    pid: u32,
    frontmost_pid: i64,
    primary_screen_height: f64,
    is_active: bool,
    is_key_window: bool,
    field_text: String,
    selected_range: RangeInfo,
    field_frame: RectF,
    mouse_down_count: u64,
}

#[derive(Debug, Clone, PartialEq)]
struct PanelSnapshot {
    window_id: i64,
    level: i64,
    expected_level: i64,
    visible: bool,
    can_become_key: bool,
    can_become_main: bool,
    frame: RectF,
}

#[derive(Debug, Clone, PartialEq)]
struct OverlaySnapshot {
    window_id: i64,
    level: i64,
    expected_level: i64,
    visible: bool,
    ignores_mouse_events: bool,
    frame: Option<RectF>,
}

#[derive(Debug, Clone, PartialEq)]
struct AppStateSnapshot {
    pid: u32,
    last_seq: u64,
    accessibility_trusted: bool,
    fix_panel: PanelSnapshot,
    overlay: Option<OverlaySnapshot>,
    dismiss_count: u64,
}

#[derive(Debug, Clone, PartialEq)]
struct WindowListEntry {
    owner_pid: u32,
    window_id: i64,
    layer: i64,
    is_onscreen: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct ButtonHit {
    title: String,
    cg_center_x: f64,
    cg_center_y: f64,
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn create(prefix: &str) -> Result<Self, String> {
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |dur| dur.as_nanos());
        let path = env::temp_dir().join(format!("{prefix}-{pid}-{nanos}"));
        DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|err| format!("failed to create temp dir {}: {err}", path.display()))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct SlackerGuard {
    pid: Option<u32>,
    control_dir: PathBuf,
    next_seq: u64,
    exited: bool,
}

impl SlackerGuard {
    fn new(control_dir: PathBuf) -> Self {
        Self {
            pid: None,
            control_dir,
            next_seq: 0,
            exited: false,
        }
    }

    fn set_pid(&mut self, pid: u32) {
        self.pid = Some(pid);
    }

    fn send_command(&mut self, mut payload: JsonValue) -> Result<u64, String> {
        self.next_seq = self.next_seq.saturating_add(1);
        let seq = self.next_seq;
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("seq".to_owned(), JsonValue::from(seq));
        }
        let bytes = serde_json::to_vec(&payload)
            .map_err(|err| format!("failed to serialize app-test command: {err}"))?;
        let tmp = self.control_dir.join(COMMAND_TMP_FILE_NAME);
        let final_path = self.control_dir.join(COMMAND_FILE_NAME);
        fs::write(&tmp, bytes)
            .map_err(|err| format!("failed to write {}: {err}", tmp.display()))?;
        fs::rename(&tmp, &final_path).map_err(|err| {
            format!(
                "failed to rename {} to {}: {err}",
                tmp.display(),
                final_path.display()
            )
        })?;
        Ok(seq)
    }

    fn wait_for_state(&self, min_seq: u64, timeout: Duration) -> Result<AppStateSnapshot, String> {
        let state_path = self.control_dir.join(STATE_FILE_NAME);
        let deadline = Instant::now() + timeout;
        let mut last_err = String::from("state file not written yet");
        while Instant::now() < deadline {
            if let Ok(raw) = fs::read_to_string(&state_path) {
                match parse_app_state(&raw) {
                    Ok(snapshot) if snapshot.last_seq >= min_seq => return Ok(snapshot),
                    Ok(snapshot) => {
                        last_err =
                            format!("waiting for seq >= {min_seq}, saw {}", snapshot.last_seq);
                    }
                    Err(err) => last_err = err,
                }
            }
            thread::sleep(POLL_INTERVAL);
        }
        Err(format!(
            "timed out waiting for Slacker app-test state ({last_err})"
        ))
    }

    fn shutdown(&mut self) {
        if self.exited {
            return;
        }
        let Some(pid) = self.pid else {
            self.exited = true;
            return;
        };
        if is_process_alive(pid) {
            let _ = self.send_command(json!({"action": "quit"}));
            if wait_for_pid_exit(pid, Duration::from_millis(800)) {
                self.exited = true;
                return;
            }
            let _ = duct_cmd!("/bin/kill", "-TERM", pid.to_string())
                .stdout_null()
                .stderr_null()
                .unchecked()
                .run();
            if wait_for_pid_exit(pid, QUIT_TIMEOUT) {
                self.exited = true;
                return;
            }
            let _ = duct_cmd!("/bin/kill", "-KILL", pid.to_string())
                .stdout_null()
                .stderr_null()
                .unchecked()
                .run();
            let _ = wait_for_pid_exit(pid, Duration::from_secs(1));
        }
        self.exited = true;
    }
}

impl Drop for SlackerGuard {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct TargetFixture {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl TargetFixture {
    fn spawn(script_path: &Path) -> Result<(Self, TargetSnapshot), String> {
        let mut child = Command::new("/usr/bin/swift")
            .arg(script_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|err| format!("failed to spawn target fixture via /usr/bin/swift: {err}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "failed to capture fixture stdin".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "failed to capture fixture stdout".to_owned())?;
        let mut fixture = Self {
            child,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
        };
        let ready = fixture.read_snapshot()?;
        Ok((fixture, ready))
    }

    fn command(&mut self, cmd: &str) -> Result<TargetSnapshot, String> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "fixture stdin already closed".to_owned())?;
        writeln!(stdin, "{cmd}")
            .map_err(|err| format!("failed to write to fixture stdin: {err}"))?;
        stdin
            .flush()
            .map_err(|err| format!("failed to flush fixture stdin: {err}"))?;
        self.read_snapshot()
    }

    fn read_snapshot(&mut self) -> Result<TargetSnapshot, String> {
        let mut line = String::new();
        let bytes = self
            .stdout
            .read_line(&mut line)
            .map_err(|err| format!("failed to read from fixture stdout: {err}"))?;
        if bytes == 0 {
            return Err("target fixture exited before emitting snapshot".to_owned());
        }
        parse_target_snapshot(&line)
    }
}

impl Drop for TargetFixture {
    fn drop(&mut self) {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = writeln!(stdin, "quit");
            let _ = stdin.flush();
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct PasteboardGuard {
    original: Option<String>,
}

impl PasteboardGuard {
    fn capture() -> Self {
        let original = duct_cmd!("/usr/bin/pbpaste")
            .stdout_capture()
            .stderr_null()
            .unchecked()
            .run()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok());
        Self { original }
    }
}

impl Drop for PasteboardGuard {
    fn drop(&mut self) {
        if let Some(text) = &self.original {
            let _ = duct_cmd!("/usr/bin/pbcopy")
                .stdin_bytes(text.as_bytes().to_vec())
                .stdout_null()
                .stderr_null()
                .unchecked()
                .run();
        }
    }
}

/// Runs Tier 3 live AppKit/AX host smoke verification against `dist/Slacker.app`.
pub(crate) fn run(
    profile: BuildProfile,
    signing: &SigningMode,
    capture_dir: Option<&Path>,
) -> Result<(), String> {
    let capture_mode = if capture_dir.is_some() {
        CaptureMode::Enabled
    } else {
        CaptureMode::Disabled
    };
    let tcc = check_tcc_permissions()?;
    validate_tcc_permissions(tcc, capture_mode)?;
    ensure_no_running_slacker()?;

    let app_dir = bundle(profile, signing)?;
    if let Some(dir) = capture_dir {
        fs::create_dir_all(dir)
            .map_err(|err| format!("failed to create capture dir {}: {err}", dir.display()))?;
    }

    let tmp = TempDir::create("slacker-app-test")?;
    let probe_script = tmp.path().join("probe.swift");
    let fixture_script = tmp.path().join("fixture.swift");
    fs::write(&probe_script, SWIFT_PROBE)
        .map_err(|err| format!("failed to write probe script: {err}"))?;
    fs::write(&fixture_script, SWIFT_TARGET_FIXTURE)
        .map_err(|err| format!("failed to write fixture script: {err}"))?;

    let mut slacker = SlackerGuard::new(tmp.path().to_path_buf());
    let env_vars = vec![(
        APP_TEST_DIR_ENV.to_owned(),
        tmp.path().display().to_string(),
    )];
    let open = open_args(&app_dir, &env_vars);
    cmd::run_passthrough(&duct::cmd("open", open), "open Slacker.app (app-test)")?;

    let initial_state = slacker.wait_for_state(0, LAUNCH_TIMEOUT)?;
    slacker.set_pid(initial_state.pid);
    println!(
        "Launched {} (pid {}, app_ax_trusted={}).",
        app_dir.display(),
        initial_state.pid,
        initial_state.accessibility_trusted
    );
    if !initial_state.accessibility_trusted {
        println!(
            "Note: dist/Slacker.app is not AX-trusted in System Settings -> Privacy & Security -> Accessibility (smoke hook drives panels directly)."
        );
    }

    verify_status_item_step(&probe_script, initial_state.pid)?;

    let (mut target, before_show) = TargetFixture::spawn(&fixture_script)?;
    verify_target_initial_state(&before_show)?;

    verify_fix_panel_step(
        &mut slacker,
        &mut target,
        &probe_script,
        &before_show,
        capture_dir,
    )?;
    verify_overlay_step(&mut slacker, &mut target, &probe_script, capture_dir)?;

    let hide_seq = slacker.send_command(json!({"action": "hide_overlay"}))?;
    let _ = slacker.wait_for_state(hide_seq, STATE_TIMEOUT)?;
    slacker.shutdown();
    println!("All Tier 3 live AppKit/AX checks passed.");
    Ok(())
}

fn ensure_no_running_slacker() -> Result<(), String> {
    let existing = running_slacker_pids()?;
    if existing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "Slacker is already running (pid {}); quit it before running `app-test`",
        existing
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

fn verify_status_item_step(probe_script: &Path, pid: u32) -> Result<(), String> {
    println!("[1/4] Verifying NSStatusItem presence and AX menu items...");
    let menu_out = run_swift_probe(probe_script, &["menu-bar-items", &pid.to_string()])
        .map_err(|err| format_ax_error(&err))?;
    let (status_count, menu_items) = parse_menu_bar_probe(&menu_out)?;
    verify_menu_bar_items(status_count, &menu_items)
        .map_err(|err| format!("{err} (probe output: {})", menu_out.trim()))?;
    println!("  OK: status_item_count={status_count}, items={menu_items:?}");
    Ok(())
}

fn verify_fix_panel_step(
    slacker: &mut SlackerGuard,
    target: &mut TargetFixture,
    probe_script: &Path,
    before_show: &TargetSnapshot,
    capture_dir: Option<&Path>,
) -> Result<(), String> {
    println!("[2/4] Verifying FixPanel window level and focus/selection preservation...");
    let show_cmd = json!({
        "action": "show_fix_panel",
        "anchor": {
            "x": before_show.field_frame.x,
            "y": before_show.field_frame.y,
            "width": before_show.field_frame.width,
            "height": before_show.field_frame.height,
        },
        "suggested_text": TEST_SUGGESTED_TEXT,
        "detail": "Tier 3 live smoke check",
    });
    let show_seq = slacker.send_command(show_cmd.clone())?;
    let shown_state = slacker.wait_for_state(show_seq, STATE_TIMEOUT)?;
    thread::sleep(SETTLE_DELAY);

    let cg_fix_raw = run_swift_probe(
        probe_script,
        &[
            "window-info",
            &shown_state.pid.to_string(),
            &shown_state.fix_panel.window_id.to_string(),
        ],
    )?;
    let cg_fix = parse_window_list_entry(&cg_fix_raw)?;
    let after_show = target.command("snapshot")?;
    verify_fix_panel_invariants(&shown_state.fix_panel, &cg_fix, before_show, &after_show)?;
    println!(
        "  OK: window_id={}, level={} (cg_layer={}), can_become_key={}, can_become_main={}, selection=({}, {})",
        shown_state.fix_panel.window_id,
        shown_state.fix_panel.level,
        cg_fix.layer,
        shown_state.fix_panel.can_become_key,
        shown_state.fix_panel.can_become_main,
        after_show.selected_range.location,
        after_show.selected_range.length
    );

    if let Some(dir) = capture_dir {
        let out_path = dir.join("fix-panel.png");
        capture_window(
            shown_state.fix_panel.window_id,
            &out_path,
            ShadowMode::Include,
        )?;
        println!("  Captured {}", out_path.display());
    }

    verify_copy_action_step(slacker, target, probe_script, before_show, shown_state.pid)?;
    verify_dismiss_action_step(slacker, target, probe_script, before_show, &show_cmd)?;
    Ok(())
}

fn verify_copy_action_step(
    slacker: &mut SlackerGuard,
    target: &mut TargetFixture,
    probe_script: &Path,
    before_show: &TargetSnapshot,
    pid: u32,
) -> Result<(), String> {
    let copy_btn = find_ax_button(probe_script, pid, &["Copy", "Copy suggested fix"])?;
    let pb_guard = PasteboardGuard::capture();
    click_point(probe_script, copy_btn.cg_center_x, copy_btn.cg_center_y)?;
    thread::sleep(SETTLE_DELAY);
    let snap_seq = slacker.send_command(json!({"action": "snapshot"}))?;
    let after_copy_state = slacker.wait_for_state(snap_seq, STATE_TIMEOUT)?;
    let after_copy_target = target.command("snapshot")?;
    let copied = read_pasteboard_text()?;
    verify_copy_preserved_focus(
        &after_copy_state.fix_panel,
        before_show,
        &after_copy_target,
        &copied,
    )?;
    drop(pb_guard);
    println!(
        "  OK: Copy button ({:?}) wrote pasteboard, hid panel, preserved focus & selection ({}, {})",
        copy_btn.title,
        after_copy_target.selected_range.location,
        after_copy_target.selected_range.length
    );
    Ok(())
}

fn verify_dismiss_action_step(
    slacker: &mut SlackerGuard,
    target: &mut TargetFixture,
    probe_script: &Path,
    before_show: &TargetSnapshot,
    show_cmd: &JsonValue,
) -> Result<(), String> {
    let dismiss_show_seq = slacker.send_command(show_cmd.clone())?;
    let dismiss_before = slacker.wait_for_state(dismiss_show_seq, STATE_TIMEOUT)?;
    thread::sleep(SETTLE_DELAY);
    let dismiss_btn = find_ax_button(probe_script, dismiss_before.pid, &["Dismiss"])?;
    click_point(
        probe_script,
        dismiss_btn.cg_center_x,
        dismiss_btn.cg_center_y,
    )?;
    thread::sleep(SETTLE_DELAY);
    let snap_seq = slacker.send_command(json!({"action": "snapshot"}))?;
    let after_dismiss_state = slacker.wait_for_state(snap_seq, STATE_TIMEOUT)?;
    let after_dismiss_target = target.command("snapshot")?;
    verify_dismiss_preserved_focus(
        &dismiss_before,
        &after_dismiss_state,
        before_show,
        &after_dismiss_target,
    )?;
    println!(
        "  OK: Dismiss button hid panel (dismiss_count {} -> {}), preserved focus & selection",
        dismiss_before.dismiss_count, after_dismiss_state.dismiss_count
    );
    Ok(())
}

fn click_point(probe_script: &Path, cg_x: f64, cg_y: f64) -> Result<(), String> {
    let _ = run_swift_probe(
        probe_script,
        &["click", &format!("{cg_x:.1}"), &format!("{cg_y:.1}")],
    )?;
    Ok(())
}

fn verify_overlay_step(
    slacker: &mut SlackerGuard,
    target: &mut TargetFixture,
    probe_script: &Path,
    capture_dir: Option<&Path>,
) -> Result<(), String> {
    println!("[3/4] Verifying UnderlineOverlay click-through behavior...");
    let overlay_before = target.command("reset_clicks")?;
    let overlay_seq = slacker.send_command(json!({
        "action": "show_overlay",
        "rect": {
            "x": overlay_before.field_frame.x,
            "y": overlay_before.field_frame.y,
            "width": overlay_before.field_frame.width,
            "height": overlay_before.field_frame.height,
        },
    }))?;
    let overlay_state = slacker.wait_for_state(overlay_seq, STATE_TIMEOUT)?;
    let overlay = overlay_state
        .overlay
        .as_ref()
        .ok_or_else(|| "Slacker coordinator/overlay unavailable in app-test state".to_owned())?;
    let overlay_frame = overlay.frame.ok_or_else(|| {
        "UnderlineOverlay reported no visible frame after show_overlay".to_owned()
    })?;
    thread::sleep(SETTLE_DELAY);

    let cg_overlay_raw = run_swift_probe(
        probe_script,
        &[
            "window-info",
            &overlay_state.pid.to_string(),
            &overlay.window_id.to_string(),
        ],
    )?;
    let cg_overlay = parse_window_list_entry(&cg_overlay_raw)?;

    let click_appkit_x = overlay_frame.x + overlay_frame.width * 0.5;
    let click_appkit_y = overlay_frame.y + overlay_frame.height * 0.5;
    let (click_cg_x, click_cg_y) = appkit_to_cg_point(
        click_appkit_x,
        click_appkit_y,
        overlay_before.primary_screen_height,
    );
    click_point(probe_script, click_cg_x, click_cg_y)?;
    thread::sleep(SETTLE_DELAY);
    let overlay_after = target.command("snapshot")?;
    verify_overlay_invariants(overlay, &cg_overlay, &overlay_before, &overlay_after)?;
    println!(
        "  OK: window_id={}, ignores_mouse_events={}, level={} (cg_layer={}), field mouse_down_count {} -> {}",
        overlay.window_id,
        overlay.ignores_mouse_events,
        overlay.level,
        cg_overlay.layer,
        overlay_before.mouse_down_count,
        overlay_after.mouse_down_count
    );

    if let Some(dir) = capture_dir {
        let out_path = dir.join("underline-overlay.png");
        capture_window(overlay.window_id, &out_path, ShadowMode::Omit)?;
        println!("  Captured {}", out_path.display());
        println!(
            "[4/4] Verified live NSPanel screencaptures in {}.",
            dir.display()
        );
    } else {
        println!("[4/4] Screencapture skipped (pass --capture <dir> to capture live NSPanels).");
    }
    Ok(())
}

fn check_tcc_permissions() -> Result<TccStatus, String> {
    let stdout = cmd::capture_stdout(
        &duct_cmd!("/usr/bin/swift", "-e", SWIFT_PREFLIGHT),
        "swift TCC preflight",
    )?;
    parse_tcc_status(&stdout)
}

fn run_swift_probe(script_path: &Path, args: &[&str]) -> Result<String, String> {
    let mut full_args = Vec::with_capacity(args.len() + 1);
    full_args.push(script_path.as_os_str().to_owned());
    for arg in args {
        full_args.push(OsString::from(arg));
    }
    cmd::capture_stdout(
        &duct::cmd("/usr/bin/swift", full_args),
        &format!("swift probe {}", args.first().copied().unwrap_or("")),
    )
}

fn find_ax_button(script_path: &Path, pid: u32, labels: &[&str]) -> Result<ButtonHit, String> {
    let pid_str = pid.to_string();
    let mut args = vec!["find-button", pid_str.as_str()];
    args.extend_from_slice(labels);
    let raw = run_swift_probe(script_path, &args).map_err(|err| format_ax_error(&err))?;
    parse_button_hit(&raw, labels)
}

fn capture_window(window_id: i64, output_path: &Path, shadow: ShadowMode) -> Result<(), String> {
    let args = screencapture_args(window_id, output_path, shadow);
    cmd::run_checked(&duct::cmd("/usr/sbin/screencapture", args), "screencapture")
        .map_err(|err| format_screen_capture_error(&err))?;
    let meta = fs::metadata(output_path)
        .map_err(|err| format!("captured file missing at {}: {err}", output_path.display()))?;
    if meta.len() == 0 {
        return Err(format!(
            "captured screenshot at {} is empty",
            output_path.display()
        ));
    }
    Ok(())
}

fn read_pasteboard_text() -> Result<String, String> {
    cmd::capture_stdout(&duct_cmd!("/usr/bin/pbpaste"), "pbpaste")
}

fn running_slacker_pids() -> Result<Vec<u32>, String> {
    let output = duct_cmd!("pgrep", "-x", EXEC_NAME)
        .stdout_capture()
        .unchecked()
        .run()
        .map_err(|err| format!("pgrep: failed to run: {err}"))?;
    if output.status.code() == Some(1) {
        return Ok(Vec::new());
    }
    if !output.status.success() {
        return Err(format!("pgrep exited with {}", output.status));
    }
    Ok(parse_pids(&String::from_utf8_lossy(&output.stdout)))
}

fn is_process_alive(pid: u32) -> bool {
    duct_cmd!("/bin/kill", "-0", pid.to_string())
        .stdout_null()
        .stderr_null()
        .unchecked()
        .run()
        .is_ok_and(|out| out.status.success())
}

fn wait_for_pid_exit(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !is_process_alive(pid) {
            return true;
        }
        thread::sleep(Duration::from_millis(25));
    }
    !is_process_alive(pid)
}

fn parse_pids(stdout: &str) -> Vec<u32> {
    stdout
        .lines()
        .filter_map(|line| line.trim().parse::<u32>().ok())
        .collect()
}

fn parse_tcc_status(raw: &str) -> Result<TccStatus, String> {
    let value: JsonValue =
        serde_json::from_str(raw.trim()).map_err(|err| format!("invalid TCC JSON: {err}"))?;
    let ax_trusted = value
        .get("ax_trusted")
        .and_then(JsonValue::as_bool)
        .ok_or_else(|| "TCC JSON missing bool ax_trusted".to_owned())?;
    let screen_recording = value
        .get("screen_recording")
        .and_then(JsonValue::as_bool)
        .ok_or_else(|| "TCC JSON missing bool screen_recording".to_owned())?;
    Ok(TccStatus {
        ax_trusted,
        screen_recording,
    })
}

fn validate_tcc_permissions(status: TccStatus, capture: CaptureMode) -> Result<(), String> {
    if !status.ax_trusted {
        return Err(
            "Missing macOS Accessibility permission for this terminal/runner process.\n\
             Grant access in: System Settings -> Privacy & Security -> Accessibility\n\
             Then re-run `mise run app-test`."
                .to_owned(),
        );
    }
    if capture == CaptureMode::Enabled && !status.screen_recording {
        return Err(
            "Missing macOS Screen Recording permission required for `--capture`.\n\
             Grant access in: System Settings -> Privacy & Security -> Screen Recording\n\
             Then re-run `mise run app-test --capture <dir>`."
                .to_owned(),
        );
    }
    Ok(())
}

fn format_ax_error(err: &str) -> String {
    let lower = err.to_lowercase();
    if lower.contains("-1719")
        || lower.contains("-25211")
        || lower.contains("assistive")
        || lower.contains("axerror -25211")
    {
        return format!(
            "{err}\n\
             Hint: grant macOS Accessibility permission in System Settings -> Privacy & Security -> Accessibility."
        );
    }
    err.to_owned()
}

fn format_screen_capture_error(err: &str) -> String {
    format!(
        "{err}\n\
         Hint: grant macOS Screen Recording permission in System Settings -> Privacy & Security -> Screen Recording."
    )
}

fn parse_rect(value: &JsonValue, label: &str) -> Result<RectF, String> {
    let x = value
        .get("x")
        .and_then(JsonValue::as_f64)
        .ok_or_else(|| format!("{label} missing x"))?;
    let y = value
        .get("y")
        .and_then(JsonValue::as_f64)
        .ok_or_else(|| format!("{label} missing y"))?;
    let width = value
        .get("width")
        .and_then(JsonValue::as_f64)
        .ok_or_else(|| format!("{label} missing width"))?;
    let height = value
        .get("height")
        .and_then(JsonValue::as_f64)
        .ok_or_else(|| format!("{label} missing height"))?;
    Ok(RectF {
        x,
        y,
        width,
        height,
    })
}

fn parse_menu_bar_probe(raw: &str) -> Result<(u64, Vec<String>), String> {
    let value: JsonValue = serde_json::from_str(raw.trim())
        .map_err(|err| format!("invalid menu probe JSON: {err}"))?;
    let count = value
        .get("status_item_count")
        .and_then(JsonValue::as_u64)
        .ok_or_else(|| "menu probe JSON missing status_item_count".to_owned())?;
    let items = value
        .get("menu_items")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| "menu probe JSON missing menu_items".to_owned())?
        .iter()
        .filter_map(JsonValue::as_str)
        .map(ToOwned::to_owned)
        .collect();
    Ok((count, items))
}

fn verify_menu_bar_items(status_item_count: u64, items: &[String]) -> Result<(), String> {
    if status_item_count == 0 {
        return Err("NSStatusItem not found in Slacker's menu bar extra AX tree".to_owned());
    }
    if items.is_empty() {
        return Err("NSStatusItem menu opened with no AX menu items".to_owned());
    }
    let missing: Vec<&str> = EXPECTED_MENU_ITEMS
        .iter()
        .copied()
        .filter(|expected| !items.iter().any(|item| item == expected))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "NSStatusItem menu missing expected items {missing:?}; found {items:?}"
        ));
    }
    Ok(())
}

fn parse_app_state(raw: &str) -> Result<AppStateSnapshot, String> {
    let value: JsonValue =
        serde_json::from_str(raw.trim()).map_err(|err| format!("invalid app state JSON: {err}"))?;
    let pid_u64 = value
        .get("pid")
        .and_then(JsonValue::as_u64)
        .ok_or_else(|| "state JSON missing pid".to_owned())?;
    let pid = u32::try_from(pid_u64).map_err(|_| format!("invalid pid {pid_u64}"))?;
    let last_seq = value
        .get("last_seq")
        .and_then(JsonValue::as_u64)
        .ok_or_else(|| "state JSON missing last_seq".to_owned())?;
    let accessibility_trusted = value
        .get("accessibility_trusted")
        .and_then(JsonValue::as_bool)
        .ok_or_else(|| "state JSON missing accessibility_trusted".to_owned())?;
    let dismiss_count = value
        .get("dismiss_count")
        .and_then(JsonValue::as_u64)
        .ok_or_else(|| "state JSON missing dismiss_count".to_owned())?;
    let fp = value
        .get("fix_panel")
        .ok_or_else(|| "state JSON missing fix_panel".to_owned())?;
    let fix_panel = PanelSnapshot {
        window_id: fp
            .get("window_id")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| "fix_panel missing window_id".to_owned())?,
        level: fp
            .get("level")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| "fix_panel missing level".to_owned())?,
        expected_level: fp
            .get("expected_level")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| "fix_panel missing expected_level".to_owned())?,
        visible: fp
            .get("visible")
            .and_then(JsonValue::as_bool)
            .ok_or_else(|| "fix_panel missing visible".to_owned())?,
        can_become_key: fp
            .get("can_become_key")
            .and_then(JsonValue::as_bool)
            .ok_or_else(|| "fix_panel missing can_become_key".to_owned())?,
        can_become_main: fp
            .get("can_become_main")
            .and_then(JsonValue::as_bool)
            .ok_or_else(|| "fix_panel missing can_become_main".to_owned())?,
        frame: parse_rect(
            fp.get("frame")
                .ok_or_else(|| "fix_panel missing frame".to_owned())?,
            "fix_panel.frame",
        )?,
    };
    let overlay = match value.get("overlay") {
        Some(ov) if !ov.is_null() => Some(OverlaySnapshot {
            window_id: ov
                .get("window_id")
                .and_then(JsonValue::as_i64)
                .ok_or_else(|| "overlay missing window_id".to_owned())?,
            level: ov
                .get("level")
                .and_then(JsonValue::as_i64)
                .ok_or_else(|| "overlay missing level".to_owned())?,
            expected_level: ov
                .get("expected_level")
                .and_then(JsonValue::as_i64)
                .ok_or_else(|| "overlay missing expected_level".to_owned())?,
            visible: ov
                .get("visible")
                .and_then(JsonValue::as_bool)
                .ok_or_else(|| "overlay missing visible".to_owned())?,
            ignores_mouse_events: ov
                .get("ignores_mouse_events")
                .and_then(JsonValue::as_bool)
                .ok_or_else(|| "overlay missing ignores_mouse_events".to_owned())?,
            frame: match ov.get("frame") {
                Some(rect) if !rect.is_null() => Some(parse_rect(rect, "overlay.frame")?),
                _ => None,
            },
        }),
        _ => None,
    };
    Ok(AppStateSnapshot {
        pid,
        last_seq,
        accessibility_trusted,
        fix_panel,
        overlay,
        dismiss_count,
    })
}

fn parse_target_snapshot(raw: &str) -> Result<TargetSnapshot, String> {
    let value: JsonValue =
        serde_json::from_str(raw.trim()).map_err(|err| format!("invalid target JSON: {err}"))?;
    let pid_u64 = value
        .get("pid")
        .and_then(JsonValue::as_u64)
        .ok_or_else(|| "target JSON missing pid".to_owned())?;
    let pid = u32::try_from(pid_u64).map_err(|_| format!("invalid target pid {pid_u64}"))?;
    let sel = value
        .get("selected_range")
        .ok_or_else(|| "target JSON missing selected_range".to_owned())?;
    Ok(TargetSnapshot {
        pid,
        frontmost_pid: value
            .get("frontmost_pid")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| "target JSON missing frontmost_pid".to_owned())?,
        primary_screen_height: value
            .get("primary_screen_height")
            .and_then(JsonValue::as_f64)
            .ok_or_else(|| "target JSON missing primary_screen_height".to_owned())?,
        is_active: value
            .get("is_active")
            .and_then(JsonValue::as_bool)
            .ok_or_else(|| "target JSON missing is_active".to_owned())?,
        is_key_window: value
            .get("is_key_window")
            .and_then(JsonValue::as_bool)
            .ok_or_else(|| "target JSON missing is_key_window".to_owned())?,
        field_text: value
            .get("field_text")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| "target JSON missing field_text".to_owned())?
            .to_owned(),
        selected_range: RangeInfo {
            location: sel
                .get("location")
                .and_then(JsonValue::as_i64)
                .ok_or_else(|| "selected_range missing location".to_owned())?,
            length: sel
                .get("length")
                .and_then(JsonValue::as_i64)
                .ok_or_else(|| "selected_range missing length".to_owned())?,
        },
        field_frame: parse_rect(
            value
                .get("field_frame")
                .ok_or_else(|| "target JSON missing field_frame".to_owned())?,
            "field_frame",
        )?,
        mouse_down_count: value
            .get("mouse_down_count")
            .and_then(JsonValue::as_u64)
            .ok_or_else(|| "target JSON missing mouse_down_count".to_owned())?,
    })
}

fn parse_window_list_entry(raw: &str) -> Result<WindowListEntry, String> {
    let value: JsonValue = serde_json::from_str(raw.trim())
        .map_err(|err| format!("invalid window info JSON: {err}"))?;
    if !value
        .get("found")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false)
    {
        return Err(format!(
            "window not found in CGWindowListCopyWindowInfo: {value}"
        ));
    }
    let owner_u64 = value
        .get("owner_pid")
        .and_then(JsonValue::as_u64)
        .ok_or_else(|| "window info missing owner_pid".to_owned())?;
    let owner_pid =
        u32::try_from(owner_u64).map_err(|_| format!("invalid owner_pid {owner_u64}"))?;
    Ok(WindowListEntry {
        owner_pid,
        window_id: value
            .get("window_id")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| "window info missing window_id".to_owned())?,
        layer: value
            .get("layer")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| "window info missing layer".to_owned())?,
        is_onscreen: value
            .get("is_onscreen")
            .and_then(JsonValue::as_bool)
            .ok_or_else(|| "window info missing is_onscreen".to_owned())?,
    })
}

fn parse_button_hit(raw: &str, labels: &[&str]) -> Result<ButtonHit, String> {
    let value: JsonValue = serde_json::from_str(raw.trim())
        .map_err(|err| format!("invalid button probe JSON: {err}"))?;
    if !value
        .get("found")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false)
    {
        return Err(format!(
            "AX button matching {labels:?} not found in FixPanel AX tree: {value}"
        ));
    }
    let title = value
        .get("title")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            value
                .get("description")
                .and_then(JsonValue::as_str)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_default()
        .to_owned();
    Ok(ButtonHit {
        title,
        cg_center_x: value
            .get("cg_center_x")
            .and_then(JsonValue::as_f64)
            .ok_or_else(|| "button hit missing cg_center_x".to_owned())?,
        cg_center_y: value
            .get("cg_center_y")
            .and_then(JsonValue::as_f64)
            .ok_or_else(|| "button hit missing cg_center_y".to_owned())?,
    })
}

fn verify_target_initial_state(target: &TargetSnapshot) -> Result<(), String> {
    if !target.is_active || !target.is_key_window {
        return Err(format!(
            "target fixture failed to become active/key (is_active={}, is_key_window={})",
            target.is_active, target.is_key_window
        ));
    }
    if target.field_text != INITIAL_FIELD_TEXT {
        return Err(format!(
            "unexpected initial fixture text: {:?}",
            target.field_text
        ));
    }
    if target.selected_range.location != INITIAL_SEL_LOCATION
        || target.selected_range.length != INITIAL_SEL_LENGTH
    {
        return Err(format!(
            "unexpected initial selection {:?}; expected ({INITIAL_SEL_LOCATION}, {INITIAL_SEL_LENGTH})",
            target.selected_range
        ));
    }
    Ok(())
}

fn verify_fix_panel_invariants(
    panel: &PanelSnapshot,
    cg: &WindowListEntry,
    before: &TargetSnapshot,
    after: &TargetSnapshot,
) -> Result<(), String> {
    if !panel.visible {
        return Err("FixPanel is not visible after show_fix_panel".to_owned());
    }
    if panel.can_become_key || panel.can_become_main {
        return Err(format!(
            "NonActivatingPanel must not become key or main (key={}, main={})",
            panel.can_become_key, panel.can_become_main
        ));
    }
    if panel.level != panel.expected_level || cg.layer != panel.expected_level {
        return Err(format!(
            "FixPanel level mismatch: appkit={}, cg_layer={}, expected={}",
            panel.level, cg.layer, panel.expected_level
        ));
    }
    if !cg.is_onscreen {
        return Err(format!(
            "FixPanel window {} is not onscreen in CGWindowListCopyWindowInfo",
            cg.window_id
        ));
    }
    verify_focus_and_selection_preserved("showing FixPanel", before, after)
}

fn verify_copy_preserved_focus(
    panel: &PanelSnapshot,
    before: &TargetSnapshot,
    after: &TargetSnapshot,
    pasteboard_text: &str,
) -> Result<(), String> {
    if panel.visible {
        return Err("FixPanel remained visible after clicking Copy".to_owned());
    }
    if pasteboard_text != TEST_SUGGESTED_TEXT {
        return Err(format!(
            "pasteboard mismatch after Copy: expected {TEST_SUGGESTED_TEXT:?}, got {pasteboard_text:?}"
        ));
    }
    verify_focus_and_selection_preserved("clicking Copy", before, after)
}

fn verify_dismiss_preserved_focus(
    before_state: &AppStateSnapshot,
    after_state: &AppStateSnapshot,
    before_target: &TargetSnapshot,
    after_target: &TargetSnapshot,
) -> Result<(), String> {
    if after_state.fix_panel.visible {
        return Err("FixPanel remained visible after clicking Dismiss".to_owned());
    }
    if after_state.dismiss_count <= before_state.dismiss_count {
        return Err(format!(
            "dismiss_count did not increment after clicking Dismiss ({} -> {})",
            before_state.dismiss_count, after_state.dismiss_count
        ));
    }
    verify_focus_and_selection_preserved("clicking Dismiss", before_target, after_target)
}

fn verify_overlay_invariants(
    overlay: &OverlaySnapshot,
    cg: &WindowListEntry,
    before: &TargetSnapshot,
    after: &TargetSnapshot,
) -> Result<(), String> {
    if !overlay.visible {
        return Err("UnderlineOverlay is not visible after show_overlay".to_owned());
    }
    if !overlay.ignores_mouse_events {
        return Err("UnderlineOverlay must have ignoresMouseEvents=true".to_owned());
    }
    if overlay.level != overlay.expected_level || cg.layer != overlay.expected_level {
        return Err(format!(
            "UnderlineOverlay level mismatch: appkit={}, cg_layer={}, expected={}",
            overlay.level, cg.layer, overlay.expected_level
        ));
    }
    if after.mouse_down_count <= before.mouse_down_count {
        return Err(format!(
            "click through UnderlineOverlay did not reach underlying field (mouse_down_count {} -> {})",
            before.mouse_down_count, after.mouse_down_count
        ));
    }
    if !after.is_active || !after.is_key_window || after.frontmost_pid != i64::from(before.pid) {
        return Err(format!(
            "click through UnderlineOverlay disrupted target focus (is_active={}, is_key={}, frontmost_pid={}, expected_pid={})",
            after.is_active, after.is_key_window, after.frontmost_pid, before.pid
        ));
    }
    Ok(())
}

fn verify_focus_and_selection_preserved(
    phase: &str,
    before: &TargetSnapshot,
    after: &TargetSnapshot,
) -> Result<(), String> {
    if !after.is_active || !after.is_key_window || after.frontmost_pid != i64::from(before.pid) {
        return Err(format!(
            "target app lost focus after {phase} (is_active={}, is_key_window={}, frontmost_pid={}, expected_pid={})",
            after.is_active, after.is_key_window, after.frontmost_pid, before.pid
        ));
    }
    if after.selected_range != before.selected_range {
        return Err(format!(
            "target selection changed after {phase}: {:?} -> {:?}",
            before.selected_range, after.selected_range
        ));
    }
    Ok(())
}

fn appkit_to_cg_point(x: f64, y: f64, primary_screen_height: f64) -> (f64, f64) {
    (x, primary_screen_height - y)
}

fn screencapture_args(window_id: i64, output_path: &Path, shadow: ShadowMode) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("-l"),
        OsString::from(window_id.to_string()),
        OsString::from("-x"),
    ];
    if shadow == ShadowMode::Omit {
        args.push(OsString::from("-o"));
    }
    args.push(output_path.as_os_str().to_owned());
    args
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;

    use super::{
        AppStateSnapshot, CaptureMode, OverlaySnapshot, PanelSnapshot, RangeInfo, RectF,
        ShadowMode, TargetSnapshot, TccStatus, WindowListEntry, appkit_to_cg_point,
        format_ax_error, parse_app_state, parse_button_hit, parse_menu_bar_probe, parse_pids,
        parse_target_snapshot, parse_tcc_status, parse_window_list_entry, screencapture_args,
        validate_tcc_permissions, verify_copy_preserved_focus, verify_dismiss_preserved_focus,
        verify_fix_panel_invariants, verify_menu_bar_items, verify_overlay_invariants,
    };

    fn sample_target(mouse_down_count: u64) -> TargetSnapshot {
        TargetSnapshot {
            pid: 700,
            frontmost_pid: 700,
            primary_screen_height: 982.0,
            is_active: true,
            is_key_window: true,
            field_text: "teh quick brown fox".to_owned(),
            selected_range: RangeInfo {
                location: 4,
                length: 5,
            },
            field_frame: RectF {
                x: 100.0,
                y: 200.0,
                width: 300.0,
                height: 30.0,
            },
            mouse_down_count,
        }
    }

    fn sample_panel() -> PanelSnapshot {
        PanelSnapshot {
            window_id: 42,
            level: 101,
            expected_level: 101,
            visible: true,
            can_become_key: false,
            can_become_main: false,
            frame: RectF {
                x: 100.0,
                y: 12.0,
                width: 420.0,
                height: 180.0,
            },
        }
    }

    fn sample_overlay() -> OverlaySnapshot {
        OverlaySnapshot {
            window_id: 99,
            level: 100,
            expected_level: 100,
            visible: true,
            ignores_mouse_events: true,
            frame: Some(RectF {
                x: 100.0,
                y: 200.0,
                width: 300.0,
                height: 3.0,
            }),
        }
    }

    #[test]
    fn validates_tcc_permissions_with_actionable_diagnostics() {
        let ok = TccStatus {
            ax_trusted: true,
            screen_recording: false,
        };
        assert!(
            validate_tcc_permissions(ok, CaptureMode::Disabled).is_ok(),
            "missing screen recording should not block non-capture runs"
        );
        let screen_err = validate_tcc_permissions(ok, CaptureMode::Enabled)
            .expect_err("capture run should require screen recording");
        assert!(
            screen_err.contains("Screen Recording"),
            "error should mention Screen Recording: {screen_err}"
        );

        let no_ax = TccStatus {
            ax_trusted: false,
            screen_recording: true,
        };
        let ax_err = validate_tcc_permissions(no_ax, CaptureMode::Disabled)
            .expect_err("AX should be required");
        assert!(
            ax_err.contains("Privacy & Security -> Accessibility"),
            "error should give System Settings path: {ax_err}"
        );

        assert!(
            format_ax_error("error -25211").contains("Accessibility"),
            "format_ax_error should add Accessibility hint for -25211"
        );
    }

    #[test]
    fn parses_tcc_pids_and_menu_probe() {
        let tcc = parse_tcc_status(r#"{"ax_trusted":true,"screen_recording":false}"#)
            .expect("TCC JSON should parse");
        assert_eq!(
            tcc,
            TccStatus {
                ax_trusted: true,
                screen_recording: false,
            },
            "parsed TCC status mismatch"
        );
        assert_eq!(
            parse_pids(" 123 \nbad\n456\n"),
            vec![123, 456],
            "PID parse mismatch"
        );

        let (count, items) = parse_menu_bar_probe(
            r#"{"status_item_count":1,"menu_items":["Ready","Apps","Open Editor","Settings…","Quit Slacker"]}"#,
        )
        .expect("menu probe JSON should parse");
        assert!(
            verify_menu_bar_items(count, &items).is_ok(),
            "valid menu bar items should pass"
        );
        assert!(
            verify_menu_bar_items(0, &items).is_err(),
            "zero status items should fail"
        );
        assert!(
            verify_menu_bar_items(1, &["Ready".to_owned()]).is_err(),
            "missing required items should fail"
        );
    }

    #[test]
    fn parses_app_state_target_and_window_list_json() {
        let state = parse_app_state(
            r#"{"pid":1234,"last_seq":5,"accessibility_trusted":true,"fix_panel":{"window_id":42,"level":101,"expected_level":101,"visible":true,"can_become_key":false,"can_become_main":false,"frame":{"x":1,"y":2,"width":420,"height":188}},"overlay":{"window_id":99,"level":100,"expected_level":100,"visible":true,"ignores_mouse_events":true,"frame":{"x":10,"y":20,"width":200,"height":3}},"dismiss_count":1}"#,
        )
        .expect("app state JSON should parse");
        assert_eq!(state.pid, 1234, "pid mismatch");
        assert_eq!(state.last_seq, 5, "last_seq mismatch");
        assert!(state.overlay.is_some(), "overlay should be present");

        let target = parse_target_snapshot(
            r#"{"pid":700,"frontmost_pid":700,"primary_screen_height":982,"is_active":true,"is_key_window":true,"field_text":"teh quick brown fox","selected_range":{"location":4,"length":5},"field_frame":{"x":100,"y":200,"width":300,"height":30},"mouse_down_count":2}"#,
        )
        .expect("target JSON should parse");
        assert_eq!(target.mouse_down_count, 2, "mouse_down_count mismatch");

        let cg = parse_window_list_entry(
            r#"{"found":true,"owner_pid":1234,"window_id":42,"layer":101,"is_onscreen":true}"#,
        )
        .expect("window list JSON should parse");
        assert_eq!(cg.layer, 101, "layer mismatch");

        let btn = parse_button_hit(
            r#"{"found":true,"title":"","description":"Copy suggested fix","cg_center_x":12.5,"cg_center_y":34.0}"#,
            &["Copy"],
        )
        .expect("button hit JSON should parse");
        assert_eq!(
            btn.title, "Copy suggested fix",
            "expected AXDescription fallback when AXTitle is empty"
        );
    }

    #[test]
    fn verifies_fix_panel_copy_dismiss_and_overlay_invariants() {
        let before = sample_target(0);
        let after = sample_target(0);
        let cg_fix = WindowListEntry {
            owner_pid: 1234,
            window_id: 42,
            layer: 101,
            is_onscreen: true,
        };
        let visible_panel = sample_panel();
        let wrong_level_panel = PanelSnapshot {
            level: 0,
            ..sample_panel()
        };
        let hidden_panel = PanelSnapshot {
            visible: false,
            ..sample_panel()
        };
        assert!(
            verify_fix_panel_invariants(&visible_panel, &cg_fix, &before, &after).is_ok(),
            "valid FixPanel invariants should pass"
        );
        assert!(
            verify_fix_panel_invariants(&wrong_level_panel, &cg_fix, &before, &after).is_err(),
            "wrong FixPanel level should fail"
        );

        let mut lost_sel = after.clone();
        lost_sel.selected_range.length = 0;
        assert!(
            verify_fix_panel_invariants(&visible_panel, &cg_fix, &before, &lost_sel).is_err(),
            "lost selection should fail"
        );

        assert!(
            verify_copy_preserved_focus(&hidden_panel, &before, &after, super::TEST_SUGGESTED_TEXT)
                .is_ok(),
            "valid Copy result should pass"
        );
        assert!(
            verify_copy_preserved_focus(&hidden_panel, &before, &after, "wrong").is_err(),
            "wrong pasteboard text should fail"
        );

        let state_before = AppStateSnapshot {
            pid: 1234,
            last_seq: 1,
            accessibility_trusted: true,
            fix_panel: visible_panel,
            overlay: Some(sample_overlay()),
            dismiss_count: 0,
        };
        let state_after = AppStateSnapshot {
            fix_panel: hidden_panel,
            dismiss_count: 1,
            ..state_before.clone()
        };
        assert!(
            verify_dismiss_preserved_focus(&state_before, &state_after, &before, &after).is_ok(),
            "valid Dismiss result should pass"
        );

        let cg_overlay = WindowListEntry {
            owner_pid: 1234,
            window_id: 99,
            layer: 100,
            is_onscreen: true,
        };
        let clicked = sample_target(1);
        let interactive_overlay = OverlaySnapshot {
            ignores_mouse_events: false,
            ..sample_overlay()
        };
        assert!(
            verify_overlay_invariants(&sample_overlay(), &cg_overlay, &before, &clicked).is_ok(),
            "valid click-through overlay should pass"
        );
        assert!(
            verify_overlay_invariants(&interactive_overlay, &cg_overlay, &before, &clicked)
                .is_err(),
            "overlay ignoring mouse=false should fail"
        );
        assert!(
            verify_overlay_invariants(&sample_overlay(), &cg_overlay, &before, &before).is_err(),
            "click not reaching field should fail"
        );
    }

    #[test]
    fn converts_appkit_coordinates_and_builds_screencapture_args() {
        let (x, y) = appkit_to_cg_point(150.0, 200.0, 982.0);
        assert!((x - 150.0).abs() < f64::EPSILON, "x should stay unchanged");
        assert!(
            (y - 782.0).abs() < f64::EPSILON,
            "y should flip from bottom-left"
        );

        assert_eq!(
            screencapture_args(42, Path::new("/tmp/fix.png"), ShadowMode::Include),
            vec![
                OsString::from("-l"),
                OsString::from("42"),
                OsString::from("-x"),
                OsString::from("/tmp/fix.png"),
            ],
            "shadowed capture args mismatch"
        );
        assert_eq!(
            screencapture_args(99, Path::new("/tmp/ov.png"), ShadowMode::Omit),
            vec![
                OsString::from("-l"),
                OsString::from("99"),
                OsString::from("-x"),
                OsString::from("-o"),
                OsString::from("/tmp/ov.png"),
            ],
            "shadowless capture args mismatch"
        );
    }
}
