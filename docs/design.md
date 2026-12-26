# Slacker Design

Slacker is a native macOS menu bar utility that fixes typos and grammar in text you are actively writing in other apps, primarily Slack. Triggered on demand by a global hotkey, it inspects the focused text field, runs an asynchronous copy-editing check, and either applies the fix in place or offers it in a non-activating review panel.

## Invariants & Trust Boundaries

- **On-demand and opt-in:** Slacker never runs ambiently or monitors keystrokes in the background. It acts only when triggered by the user and only in apps explicitly opted in (off by default).
- **Minimal permissions:** Relies on macOS Accessibility (verified live) and a global hotkey that does not leak keypresses into the target app ([0002](decisions/0002-carbon-hotkey.md)); never requires Input Monitoring.
- **Safe target filtering:** Refuses non-editable or sensitive fields — including secure/password inputs, search bars, toolbars, and disabled or read-only controls.
- **Clipboard purity:** Never reads from or silently overwrites the system clipboard. Copying a proposed fix is always an explicit user action.
- **No-flash, non-disruptive UX:** Reading drafts and replacing plain text avoid visible text selection ([0001](decisions/0001-plain-draft-write-only.md)), and review UI never steals focus from the target app ([0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)).
- **Freshness and conservative edits:** Only one check runs at a time (overlapping triggers are ignored). Before writing back, Slacker re-verifies that focus and draft content have not changed, drops empty, unchanged, or truncated model output, and refuses to silently apply large rewrites.
- **Graceful degradation:** Whenever direct write-back is unsafe or blocked — stale mid-flight draft, large rewrite, or protected rich-text spans — the proposed fix is routed to the review panel instead of being forced or discarded ([0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)).
- **Credential & data hygiene:** Cloud inference reuses the user's existing Claude Code credentials with ephemeral sessions and no separate secret storage ([0003](decisions/0003-nsurlsession-gateway.md)); on-device inference keeps draft text local ([0008](decisions/0008-model-backend-abstraction.md)).

## Components & Responsibilities

### UI Surfaces

UI surfaces stay decoupled from Accessibility and model-backend internals, interacting with them through narrow state and command boundaries ([0004](decisions/0004-rust-and-nsh-for-further-ui.md)).

- **Menu bar:** Background menu bar presence showing current state and last failure reason, per-app opt-in toggles, live Accessibility trust status, and access to settings and quit.
- **Floating review panel:** Non-activating overlay shown when direct write-back is skipped or blocked, offering explicit copy and dismiss actions ([0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)).
- **Settings window:** Single-instance preferences window for general behavior, model backend selection, and per-app opt-in / permission status ([0004](decisions/0004-rust-and-nsh-for-further-ui.md)).

### Check Flow

1. **Trigger & opt-in:** A global hotkey ([0002](decisions/0002-carbon-hotkey.md)) checks the frontmost app and ignores apps that are not enabled.
2. **Field discovery:** Resolves the focused element to an editable text target, rejecting excluded field types and enabling accessibility exposure once per running Electron app instance when needed ([slack-composer.md](findings/slack-composer.md)).
3. **Read & classify:** Reads the draft through Accessibility without altering selection or the clipboard, classifying drafts as plain or rich.
4. **Async model check:** Dispatches the draft to the active backend off the main thread under a bounded time budget ([0007](decisions/0007-tokio-async-gateway.md), [0008](decisions/0008-model-backend-abstraction.md)).
5. **Verify & apply or fall back:** Re-verifies focus and freshness on the main thread, filters invalid or oversized rewrites, and either writes back or opens the review panel:
   - **Plain drafts** ([0001](decisions/0001-plain-draft-write-only.md)): Whole-field replacement with caret restoration and no visible selection flash.
   - **Rich drafts** ([0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)): Minimal localized edits applied at the caret while preserving formatting, mentions, and embedded objects; edits touching protected spans fall back to the review panel.

### Model Backends

All providers sit behind a single backend abstraction that shares copy-editing rules, structured correction results (including rewrite-size signaling), and user-facing error reporting ([0008](decisions/0008-model-backend-abstraction.md)):

- **Cloud gateway (default):** Reuses user-level Claude Code configuration and credentials over ephemeral async requests with bounded input size and retries ([0003](decisions/0003-nsurlsession-gateway.md), [0007](decisions/0007-tokio-async-gateway.md)).
- **On-device Apple Intelligence (optional):** Local inference on supported macOS versions with live availability checks, chunking for long drafts, and best-effort prewarming ([0008](decisions/0008-model-backend-abstraction.md)).

### Platform & Tooling

Slacker is built as a native Rust/macOS application with native UI bindings ([0004](decisions/0004-rust-and-nsh-for-further-ui.md)), orchestrated via declarative Cargo and `mise` tasks rather than ad-hoc shell scripts ([0005](decisions/0005-mise-and-cargo-build-tooling.md)).

## Open Questions

- **Partial selections:** How plain-draft whole-field replacement should behave when the user has a partial text selection remains open.
- **System hotkey conflicts:** macOS does not reliably report registration errors when a chosen global hotkey collides with a system-assigned shortcut, so conflict detection only catches hard registration failures.

## Related

- [0001: Write only to plain drafts, with no visible selection](decisions/0001-plain-draft-write-only.md)
- [0002: Use Carbon RegisterEventHotKey for the global hotkey](decisions/0002-carbon-hotkey.md)
- [0003: Use NSURLSession and Claude Code's user-level credentials](decisions/0003-nsurlsession-gateway.md)
- [0004: Stay with Rust, and prefer NSH when more UI is needed](decisions/0004-rust-and-nsh-for-further-ui.md)
- [0005: Avoid shell scripts; use mise and Cargo for build tooling](decisions/0005-mise-and-cargo-build-tooling.md)
- [0006: Edit rich drafts with AX caret-keys, and show fallbacks in an NSH floating panel](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)
- [0007: Run the NSURLSession gateway on Tokio instead of a blocking worker thread](decisions/0007-tokio-async-gateway.md)
- [0008: Abstract model backends behind a shared FixBackend enum](decisions/0008-model-backend-abstraction.md)
- [slack-composer.md](findings/slack-composer.md)
