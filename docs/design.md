# Slacker Design

Slacker is a native macOS writing assistant with two modes: live, non-intrusive checking inside opted-in apps (underlines and non-activating suggestion popups, without a floating field badge), and a standalone editor window summoned on demand by a global hotkey ([0002](decisions/0002-carbon-hotkey.md), [0009](decisions/0009-editor-hotkey-and-live-active-editor.md)).

## Invariants & Trust Boundaries

- **Opt-in active checking & on-demand editor:** Slacker checks external apps only when explicitly opted in (off by default) via debounced Accessibility observation of the focused field — never global keystroke monitoring. The standalone editor opens on demand via a global hotkey ([0002](decisions/0002-carbon-hotkey.md), [0009](decisions/0009-editor-hotkey-and-live-active-editor.md)).
- **Minimal permissions:** Relies on macOS Accessibility (verified live) and a global hotkey that does not leak keypresses into the target app ([0002](decisions/0002-carbon-hotkey.md)); never requires Input Monitoring.
- **Safe target filtering:** Refuses non-editable or sensitive fields — including secure/password inputs, search bars, toolbars, and disabled or read-only controls.
- **Clipboard purity:** Never reads from or silently overwrites the system clipboard. Copying a proposed fix is always an explicit user action.
- **No-flash, non-disruptive UX:** Reading drafts and replacing plain text avoid visible text selection ([0001](decisions/0001-plain-draft-write-only.md)). Active-editor overlays are limited to click-through underlines and non-activating suggestion popups — no floating field button or badge, and no focus theft ([0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md), [0009](decisions/0009-editor-hotkey-and-live-active-editor.md)).
- **Freshness and conservative edits:** Before writing back, Slacker re-verifies that focus and draft content have not changed, drops empty, unchanged, or truncated model output, and refuses to silently apply large rewrites.
- **Graceful degradation:** Whenever direct write-back is unsafe or blocked — stale mid-flight draft, large rewrite, or protected rich-text spans — the proposed fix is offered for explicit copy or dismiss in the non-activating popup instead of being forced or discarded ([0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)).
- **Credential & data hygiene:** Cloud inference reuses the user's existing Claude Code credentials with ephemeral sessions and no separate secret storage ([0003](decisions/0003-nsurlsession-gateway.md)); on-device inference keeps draft text local ([0008](decisions/0008-model-backend-abstraction.md)).

## Components & Responsibilities

### UI Surfaces

UI surfaces stay decoupled from Accessibility and model-backend internals, interacting with them through narrow state and command boundaries ([0004](decisions/0004-rust-and-nsh-for-further-ui.md)). Pure NSH views share a single proportional typography scale (`16pt` base) so sizing stays consistent across windows and popups ([0013](decisions/0013-storybook-and-tier3-app-test-hook.md)). Every icon-like (icon-only or symbol-only) button across all views must expose a popup hint (tooltip) explaining its action: views construct icon buttons through the shared `IconButton` helper (`crates/ui/src/icon_button.rs`, backed by `nsh_base::tooltip()`, which renders in a click-through non-activating floating overlay on macOS so hints never steal focus or clip inside compact popups), and Tier 1 headless checks (`crates/test/src/lint.rs`) verify that every icon-only button reveals a non-empty tooltip on hover.

- **Menu bar:** Background menu bar presence showing current state and last failure reason, per-app opt-in toggles, live Accessibility trust status, and access to the editor window, settings, and quit.
- **Editor window:** Standalone writing and review window opened via the global hotkey or menu bar ([0009](decisions/0009-editor-hotkey-and-live-active-editor.md)).
- **Active-editor overlays:** Transparent click-through underlines ([active-editor-overlay.md](specs/ui/active-editor-overlay.md)) over issues in opted-in external fields, paired with non-activating suggestion popups ([fix-panel.md](specs/ui/fix-panel.md)) to apply, copy, or dismiss fixes — explicitly no floating field button or badge ([0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md), [0009](decisions/0009-editor-hotkey-and-live-active-editor.md)).
- **Settings window:** Single-instance preferences window for general behavior, model backend selection, and per-app opt-in / permission status ([0004](decisions/0004-rust-and-nsh-for-further-ui.md)).

### Active-Editor Flow

1. **Observe & opt-in:** Tracks focus in the frontmost app and activates only when that app is enabled, resolving an editable text target while rejecting excluded field types and enabling accessibility exposure once per running Electron app instance when needed ([slack-composer.md](findings/slack-composer.md)).
2. **Debounced read & classify:** Reads the draft through Accessibility after editing pauses, without altering selection or the clipboard, and classifies drafts as plain or rich.
3. **Async check:** Dispatches the draft to the active backend off the main thread under a bounded time budget ([0007](decisions/0007-tokio-async-gateway.md), [0008](decisions/0008-model-backend-abstraction.md)).
4. **Underline & suggest:** Draws click-through underlines for located issues and opens a non-activating popup when the user interacts with an underline ([0009](decisions/0009-editor-hotkey-and-live-active-editor.md)).
5. **Verify & apply or fall back:** When applying a fix, re-verifies focus and freshness on the main thread, filters invalid or oversized rewrites, and either writes back or offers copy/dismiss in the popup:
   - **Plain drafts** ([0001](decisions/0001-plain-draft-write-only.md)): Whole-field replacement with caret restoration and no visible selection flash.
   - **Rich drafts** ([0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)): Minimal localized edits applied at the caret while preserving formatting, mentions, and embedded objects; edits touching protected spans fall back to the popup.

### Model Backends

All providers sit behind a single backend abstraction that shares copy-editing rules, structured correction results (including rewrite-size signaling), and user-facing error reporting ([0008](decisions/0008-model-backend-abstraction.md)). Selection is a 3-state preference defaulting to `None` (AI disabled) so inference runs only after the user explicitly chooses a provider in Settings ([0012](decisions/0012-three-state-ai-backend-selection.md)):

- **None (AI disabled, default target):** Disables AI checking across active-editor and editor flows, skips prewarming, and clears active suggestions.
- **Claude:** Reuses user-level Claude Code configuration and credentials over ephemeral async requests with bounded input size and retries ([0003](decisions/0003-nsurlsession-gateway.md), [0007](decisions/0007-tokio-async-gateway.md), [0012](decisions/0012-three-state-ai-backend-selection.md)).
- **On-device Apple Intelligence (optional):** Local inference on supported macOS versions with live availability checks, chunking for long drafts, and best-effort prewarming ([0008](decisions/0008-model-backend-abstraction.md)).

### Platform & Tooling

Slacker is built as a native Rust/macOS application with native UI bindings ([0004](decisions/0004-rust-and-nsh-for-further-ui.md)), orchestrated via declarative Cargo and `mise` tasks rather than ad-hoc shell scripts ([0005](decisions/0005-mise-and-cargo-build-tooling.md)). Workspace crates live under short, unprefixed folders in `crates/` with `slacker-`-prefixed package names (except `crates/app` as `slacker`) and explicit `[workspace].members` registration ([0011](decisions/0011-workspace-crate-naming.md)).

### Testing & Verification

Pure UI components are isolated from macOS host, Accessibility, and model-backend layers so views can be verified independently ([0004](decisions/0004-rust-and-nsh-for-further-ui.md), [0010](decisions/0010-three-tier-visual-testing-and-ui-crate.md)). Each UI view is governed by a two-part spec under `docs/specs/ui/` separating human intent from its CNL contract, with approved views marked `final` and treated as read-only during refactors ([0014](decisions/0014-ui-spec-contract-and-workflow.md)). Verification is layered into three tiers plus an interactive Storybook walkthrough (`mise run storybook`) sharing a single fixture catalog across all UI surfaces ([0010](decisions/0010-three-tier-visual-testing-and-ui-crate.md), [0013](decisions/0013-storybook-and-tier3-app-test-hook.md)): fast headless layout, theme-contrast, accessibility-tree, icon-button tooltip, and render-work invariants on every check; off-screen native macOS visual rendering and screenshot capture; and live app smoke checks (`mise run app-test`) driven by an opt-in hook that stays inert on normal launches ([0013](decisions/0013-storybook-and-tier3-app-test-hook.md)).

## Open Questions

- **Partial selections:** How plain-draft whole-field replacement should behave when the user has a partial text selection remains open.
- **System hotkey conflicts:** macOS does not reliably report registration errors when a chosen global hotkey collides with a system-assigned shortcut, so conflict detection only catches hard registration failures.
- **Missing character bounds:** How to surface active-editor suggestions in apps that do not expose screen bounds for underlines (without reintroducing a floating field badge).

## Related

- [0001: Write only to plain drafts, with no visible selection](decisions/0001-plain-draft-write-only.md)
- [0002: Use Carbon RegisterEventHotKey for the global hotkey](decisions/0002-carbon-hotkey.md)
- [0003: Use NSURLSession and Claude Code's user-level credentials](decisions/0003-nsurlsession-gateway.md)
- [0004: Stay with Rust, and prefer NSH when more UI is needed](decisions/0004-rust-and-nsh-for-further-ui.md)
- [0005: Avoid shell scripts; use mise and Cargo for build tooling](decisions/0005-mise-and-cargo-build-tooling.md)
- [0006: Edit rich drafts with AX caret-keys, and show fallbacks in an NSH floating panel](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)
- [0007: Run the NSURLSession gateway on Tokio instead of a blocking worker thread](decisions/0007-tokio-async-gateway.md)
- [0008: Abstract model backends behind a shared FixBackend enum](decisions/0008-model-backend-abstraction.md)
- [0009: Open the editor window via global hotkey and use live active-editor integration](decisions/0009-editor-hotkey-and-live-active-editor.md)
- [0010: Verify UI with a three-tier visual testing strategy and dedicated UI/testing crates](decisions/0010-three-tier-visual-testing-and-ui-crate.md)
- [0011: Use short crate folder names with slacker-prefixed Cargo package names](decisions/0011-workspace-crate-naming.md)
- [0012: Default to 3-state AI backend selection and standardize on claude terminology](decisions/0012-three-state-ai-backend-selection.md)
- [0013: Add interactive Storybook, split crates/test layout, and gate Tier 3 app-test on an opt-in hook](decisions/0013-storybook-and-tier3-app-test-hook.md)
- [0014: Track per-view UI contracts in two-part specs with read-only final status](decisions/0014-ui-spec-contract-and-workflow.md)
- [active-editor-overlay.md](specs/ui/active-editor-overlay.md)
- [fix-panel.md](specs/ui/fix-panel.md)
- [slack-composer.md](findings/slack-composer.md)
