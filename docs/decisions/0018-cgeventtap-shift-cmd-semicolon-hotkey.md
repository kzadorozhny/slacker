# 0018: Use `CGEventTap` with `⇧⌘;` and per-app passthrough for the global hotkey

- **Date:** 2027-01-01
- **Supersedes:** [0002](0002-carbon-hotkey.md)
- **Amends:** [0015](0015-hotkey-keyboard-correction-workflow.md): global hotkey mechanism and default chord (`CGEventTap` `⇧⌘;` with per-app passthrough instead of Carbon `RegisterEventHotKey`)
- **Related:** [0006](0006-rich-draft-caret-keys-and-fix-panel.md), [0009](0009-editor-hotkey-and-live-active-editor.md), [0019](0019-live-ai-rewrite-underlines-alongside-harper.md), [design.md](../design.md), [menu-bar.md](../specs/ui/menu-bar.md), [settings.md](../specs/ui/settings.md)

## Context

[0002](0002-carbon-hotkey.md) chose Carbon `RegisterEventHotKey` with `⌃⌥G` and rejected `CGEventTap` on the grounds that `CGEventTap` required Input Monitoring permission.

Two things changed since [0002](0002-carbon-hotkey.md):

1. Slacker already requires macOS Accessibility permission to read and write text fields, and uses active `CGEvent::tap_create(SessionEventTap, HeadInsertEventTap, Default, ...)` taps (`HotkeyKeyTap` and the right-click underline trigger) under Accessibility trust without requesting Input Monitoring.
2. Users want `⇧⌘;` (`Shift+Cmd+;`) as the default shortcut, which collides with macOS's standard Spelling & Grammar panel shortcut (`⇧⌘:`) and app bindings in editors and browsers. Carbon `RegisterEventHotKey` consumes a registered chord globally with no way to let disabled apps handle it normally.

Alternatives considered:

- Keep Carbon `RegisterEventHotKey` with `⌃⌥G` ([0002](0002-carbon-hotkey.md)): cannot selectively pass the shortcut through to disabled apps and leaves users on the harder-to-reach `⌃⌥G` chord.
- Re-inject disabled chords via synthesized `CGEvent`s: risks re-injection loops, drops original event metadata, and behaves inconsistently across Chromium/Electron apps.
- `NSEvent` global monitor: passive only, cannot swallow `⇧⌘;` inside opted-in apps.

## Decision

For `slacker-9g0`, replace Carbon `RegisterEventHotKey` in `crates/app/src/hotkey.rs` with a session-level `CGEventTap` intercepting `⇧⌘;` (`kVK_ANSI_Semicolon`, `0x29`, `MaskShift | MaskCommand`):

- **Per-app passthrough:** Match `KeyDown` with significant modifiers (`Shift | Control | Option | Command`, ignoring Caps Lock, numpad, `fn`, and device bits). When Slacker is enabled for the frontmost app, return `NULL` to swallow the event and dispatch `ActiveEditorCoordinator::on_global_hotkey` asynchronously on the main queue. When disabled, return the original `CGEvent` untouched.
- **Fail-open gating:** Fail open (passthrough) whenever macOS Secure Event Input (`IsSecureEventInputEnabled()`) is active, Accessibility trust is missing, the frontmost bundle ID is unknown or blank, the tap registry cannot be borrowed, or the app is not opted in.
- **Auto-repeat and `KeyUp` pairing:** Swallow auto-repeats of a previously swallowed `KeyDown` without re-triggering, and swallow the matching `KeyUp` by keycode (even if Shift or Command were released first) to avoid stuck key state in Electron/Chromium apps.
- **Re-injection loop guard:** Pass disabled events through untouched rather than re-synthesizing them, and tag Slacker-synthesized keyboard events (such as `caret_keys` backspaces and Unicode input) with `SYNTHETIC_EVENT_TAG` (`0x534C_4B52`) in `CGEventField::EventSourceUserData` so the tap immediately passes them through.
- **Lifecycle and modifier wait:** Retry installing the global hotkey tap automatically when Accessibility trust transitions to `Trusted`, re-enable the tap on `TapDisabledByTimeout` / `TapDisabledByUserInput`, and wait for all four hotkey modifiers (`Shift | Control | Option | Command`) to be released in `crates/app/src/ax/caret_keys.rs` before posting edits.
- **Keep [0015](0015-hotkey-keyboard-correction-workflow.md) workflow unchanged:** Active-editor-only scope, keyboard underline navigation, inline AI rewrite fallback, and write-back/focus invariants remain in force.

## Consequences

- Disabled apps, unknown apps, password fields (Secure Input), and untrusted states receive `⇧⌘;` completely untouched.
- Opted-in apps require live Accessibility trust for the tap to install; if launched untrusted, Slacker reports `"Hotkey unavailable"` and automatically registers the tap once trust is granted.
- `⇧⌘;` overlaps with macOS's Spelling & Grammar shortcut (`⇧⌘:`); live verification must confirm behavior with the Spelling panel both closed and open across Slack, Zed, Brave, Discord, and Signal.
- A single narrow Carbon `extern "C"` declaration (`IsSecureEventInputEnabled`) remains in `crates/app/src/hotkey.rs`; all hotkey registration/handler Carbon FFI is removed.
