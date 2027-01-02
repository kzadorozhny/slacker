# 0002: Use Carbon `RegisterEventHotKey` for the global hotkey

- **Date:** 2026-10-31
- **Superseded by:** [0018](0018-cgeventtap-shift-cmd-semicolon-hotkey.md)
- **Amended by:** [0009](0009-editor-hotkey-and-live-active-editor.md): global hotkey opens the editor window instead of triggering an in-place check
- **Required by:** [0015](0015-hotkey-keyboard-correction-workflow.md)
- **Related:** [design.md](../design.md), [2026-10-31-ax-spike.md](../history/2026-10-31-ax-spike.md), [menu-bar.md](../specs/ui/menu-bar.md), [settings.md](../specs/ui/settings.md)

## Context

Slacker needs a global hotkey (`⌃⌥G`) that triggers a check while another app (such as Slack) is frontmost, without leaking the keypress into the target app and without requiring Input Monitoring permission.

Alternatives considered:

- `NSEvent` global monitor: requires Input Monitoring and cannot consume the keypress.
- `CGEventTap`: requires Input Monitoring.
- `global-hotkey` crate: adds a dependency whose event-loop requirements are opaque.

## Decision

Declare Carbon's `RegisterEventHotKey`, `InstallEventHandler`, and `GetApplicationEventTarget` directly with `extern "C"` and link the Carbon framework. Run hotkey delivery under the `NSApplication` / Carbon event loop (a plain `CFRunLoop` pump receives no hotkey events).

## Consequences

- No Input Monitoring permission is needed; only Accessibility permission is required for reading/writing text fields.
- A few `unsafe` FFI declarations are maintained directly, each with a `// SAFETY:` comment.
- `RegisterEventHotKey` returns status `0` even for system-assigned shortcuts (observed with `⌘Space`), so registration status alone cannot detect OS-level shortcut conflicts.
