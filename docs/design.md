# Slacker Design

Slacker is a native macOS writing assistant with two modes: live, non-intrusive checking inside opted-in apps (instant offline underlines, live background AI rewrite underlines when an AI backend is enabled, pointer- or keyboard-driven non-activating suggestion popups, and hotkey-triggered inline AI selection rewrites, without a floating field badge), and a standalone editor window opened from the menu bar ([0009](decisions/0009-editor-hotkey-and-live-active-editor.md), [0015](decisions/0015-hotkey-keyboard-correction-workflow.md), [0018](decisions/0018-cgeventtap-shift-cmd-semicolon-hotkey.md), [0019](decisions/0019-live-ai-rewrite-underlines-alongside-harper.md)).

## Invariants & Trust Boundaries

- **Opt-in active checking & keyboard workflow:** Slacker checks external apps only when explicitly opted in (off by default) via debounced Accessibility observation of the focused field — never permanent global keystroke monitoring. Inside opted-in active text fields, the `⇧⌘;` global hotkey (`CGEventTap`) requests inline AI rewrites for selected text or steps through all active live underlines (Harper lints and AI rewrites), doing nothing when no selection or underlines remain, and passes through untouched outside opted-in apps, under Secure Input, or when Accessibility trust is missing; the standalone editor opens from the menu bar ([0009](decisions/0009-editor-hotkey-and-live-active-editor.md), [0015](decisions/0015-hotkey-keyboard-correction-workflow.md), [0018](decisions/0018-cgeventtap-shift-cmd-semicolon-hotkey.md), [0019](decisions/0019-live-ai-rewrite-underlines-alongside-harper.md)).
- **Minimal permissions:** Relies on macOS Accessibility (verified live) and a session-level `CGEventTap` hotkey that passes events through untouched when disabled and swallows them only in opted-in apps ([0018](decisions/0018-cgeventtap-shift-cmd-semicolon-hotkey.md)); never requires Input Monitoring.
- **Safe target filtering:** Refuses non-editable, non-prose, sensitive, or placeholder-only fields per [active-editor-overlay.md](specs/ui/active-editor-overlay.md) — including secure/password inputs, search bars, toolbars, and disabled or read-only controls.
- **Clipboard purity:** Never reads from or silently overwrites the system clipboard. Copying a proposed fix is always an explicit user action.
- **No-flash, non-disruptive UX:** Reading drafts and replacing plain text avoid visible text selection ([0001](decisions/0001-plain-draft-write-only.md)). Active-editor overlays are limited to click-through underlines and non-activating suggestion popups — no floating field button or badge, and no focus theft ([0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md), [0009](decisions/0009-editor-hotkey-and-live-active-editor.md)).
- **Freshness and conservative edits:** Before writing back, Slacker re-verifies that focus and draft content have not changed, drops empty, unchanged, or truncated model output, and refuses to silently apply large rewrites.
- **Graceful degradation:** Whenever direct write-back is unsafe or blocked — stale mid-flight draft, large rewrite, or protected rich-text spans — the proposed fix is offered for explicit copy or dismiss in the non-activating popup instead of being forced or discarded ([0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)).
- **Credential & data hygiene:** Cloud inference reuses the user's existing Claude Code credentials with ephemeral sessions and no separate secret storage ([0003](decisions/0003-nsurlsession-gateway.md)); on-device inference keeps draft text local ([0008](decisions/0008-model-backend-abstraction.md)).

## Components & Responsibilities

### UI Surfaces

UI surfaces stay decoupled from Accessibility and model-backend internals, interacting with them through narrow state and command boundaries ([0004](decisions/0004-rust-and-nsh-for-further-ui.md)), with per-surface visual treatments and interaction contracts maintained in `docs/specs/ui/` ([0014](decisions/0014-ui-spec-contract-and-workflow.md)). Pure NSH views share a single proportional typography scale (`16pt` base, [0013](decisions/0013-storybook-and-tier3-app-test-hook.md)) and build icon-only buttons through the shared `IconButton` helper (`crates/ui/src/icon_button.rs`) so every icon button exposes a non-focus-stealing hover tooltip.

- **Menu bar:** Background menu bar presence ([menu-bar.md](specs/ui/menu-bar.md)) showing current state, unavailable-highlights/failure notices, frontmost-app and active browser-host toggles, live Accessibility trust status, and direct access to `Apps & Permissions`, settings, and quit.
- **Editor window:** Standalone writing and review window opened from the menu bar ([0009](decisions/0009-editor-hotkey-and-live-active-editor.md), [0015](decisions/0015-hotkey-keyboard-correction-workflow.md)).
- **Active-editor overlays:** Transparent click-through underlines ([active-editor-overlay.md](specs/ui/active-editor-overlay.md)) over issues in opted-in external fields, paired with non-activating suggestion popups ([fix-panel.md](specs/ui/fix-panel.md)) driven by pointer or global-hotkey keyboard navigation — explicitly no floating field button or badge ([0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md), [0009](decisions/0009-editor-hotkey-and-live-active-editor.md), [0015](decisions/0015-hotkey-keyboard-correction-workflow.md)).
- **Settings window:** Single-instance preferences window ([settings.md](specs/ui/settings.md)) for general behavior, model backend selection, per-app opt-in, excluded browser hosts, and permission status ([0004](decisions/0004-rust-and-nsh-for-further-ui.md)).

### Active-Editor Flow

1. **Observe & opt-in:** Tracks focus in the frontmost app and activates only when that app is enabled, resolving an editable text target while rejecting excluded field types and enabling accessibility exposure once per running Electron app instance when needed ([slack-composer.md](findings/slack-composer.md)).
2. **Debounced read & classify:** Reads the draft through Accessibility after editing pauses, without altering selection or the clipboard, and classifies drafts as plain or rich.
3. **Async check:** Always runs the debounced live check off the main thread via the local offline `harper-core` checker for instant underlines and multi-choice spelling fixes ([0017](decisions/0017-harper-live-underlines-and-optional-ai-rewrites.md)). When an AI backend (`Claude` or `Apple Intelligence`) is enabled, runs it asynchronously in parallel under a bounded time budget ([0007](decisions/0007-tokio-async-gateway.md), [0008](decisions/0008-model-backend-abstraction.md)), merging non-overlapping AI rewrite underlines live as soon as ready (keeping Harper on overlapping spans and silently dropping stale results or background `LargeRewrite` responses exceeding `30%`) ([0019](decisions/0019-live-ai-rewrite-underlines-alongside-harper.md)).
4. **Underline & suggest:** Draws click-through underlines for located Harper lints and non-overlapping AI rewrites, and opens a non-activating popup when the user interacts with an underline or presses the global hotkey for keyboard-driven navigation across all live underlines or an inline AI rewrite of selected text ([0009](decisions/0009-editor-hotkey-and-live-active-editor.md), [0015](decisions/0015-hotkey-keyboard-correction-workflow.md), [0019](decisions/0019-live-ai-rewrite-underlines-alongside-harper.md)).
5. **Verify & apply or fall back:** When applying a fix, re-verifies focus and freshness on the main thread, filters invalid or oversized rewrites, and either writes back or offers copy/dismiss in the popup:
   - **Plain drafts** ([0001](decisions/0001-plain-draft-write-only.md)): Whole-field replacement with caret restoration and no visible selection flash.
   - **Rich drafts** ([0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)): Minimal localized edits applied at the caret while preserving formatting, mentions, and embedded objects; edits touching protected spans fall back to the popup.

### Model Backends

All AI rewrite providers sit behind a single backend abstraction that shares copy-editing rules, structured correction results (including rewrite-size signaling), and user-facing error reporting ([0008](decisions/0008-model-backend-abstraction.md)). Live active-editor underlines always run locally through `harper-core` ([0017](decisions/0017-harper-live-underlines-and-optional-ai-rewrites.md)); the 3-state `aiBackend` preference (defaulting to `None`) enables parallel background AI rewrite underlines and hotkey selection rewrites alongside it ([0012](decisions/0012-three-state-ai-backend-selection.md), [0019](decisions/0019-live-ai-rewrite-underlines-alongside-harper.md)):

- **None (AI disabled / unset, default target):** Gracefully degrades AI rewrites only (unavailable and not shown, with zero cloud or on-device backend requests and no prewarming) while live `harper-core` underlines, Fix Panel suggestions/choices, hotkey underline navigation, and write-back work normally with no AI-disabled or backend-issue indicator in the menu bar or Settings ([0012](decisions/0012-three-state-ai-backend-selection.md), [0016](decisions/0016-omit-ai-disabled-status-indicator.md), [0017](decisions/0017-harper-live-underlines-and-optional-ai-rewrites.md)).
- **Claude:** Reuses user-level Claude Code configuration and credentials over ephemeral async requests with bounded input size and retries ([0003](decisions/0003-nsurlsession-gateway.md), [0007](decisions/0007-tokio-async-gateway.md), [0012](decisions/0012-three-state-ai-backend-selection.md)).
- **On-device Apple Intelligence (optional):** Local inference on supported macOS versions with live availability checks, chunking for long drafts, and best-effort prewarming ([0008](decisions/0008-model-backend-abstraction.md)).

### Platform & Tooling

Slacker is built as a native Rust/macOS application with native UI bindings ([0004](decisions/0004-rust-and-nsh-for-further-ui.md)), orchestrated via declarative Cargo and `mise` tasks rather than ad-hoc shell scripts ([0005](decisions/0005-mise-and-cargo-build-tooling.md)). Workspace crates live under short, unprefixed folders in `crates/` with `slacker-`-prefixed package names (except `crates/app` as `slacker`) and explicit `[workspace].members` registration ([0011](decisions/0011-workspace-crate-naming.md)).

### Testing & Verification

Pure UI components are isolated from macOS host, Accessibility, and model-backend layers so views can be verified independently ([0004](decisions/0004-rust-and-nsh-for-further-ui.md), [0010](decisions/0010-three-tier-visual-testing-and-ui-crate.md)). Each UI view is governed by a two-part spec under `docs/specs/ui/` separating human intent from its CNL contract, with approved views marked `final` and treated as read-only during refactors ([0014](decisions/0014-ui-spec-contract-and-workflow.md)). Verification is layered into three tiers plus an interactive Storybook walkthrough (`mise run storybook`) sharing a single fixture catalog across all UI surfaces ([0010](decisions/0010-three-tier-visual-testing-and-ui-crate.md), [0013](decisions/0013-storybook-and-tier3-app-test-hook.md)): fast headless layout, theme-contrast, accessibility-tree, icon-button tooltip, and render-work invariants on every check; off-screen native macOS visual rendering and screenshot capture; and live app smoke checks (`mise run app-test`) driven by an opt-in hook that stays inert on normal launches ([0013](decisions/0013-storybook-and-tier3-app-test-hook.md)).

## Open Questions

- **Partial selections:** How plain-draft whole-field replacement should behave when the user has a partial text selection remains open.
- **Spelling panel & app-specific hotkey interaction:** Verify live how `⇧⌘;` interacts with macOS's Spelling & Grammar panel (`⇧⌘:`, open and closed) and keymap handling across Slack, Zed, Brave, Discord, and Signal ([0018](decisions/0018-cgeventtap-shift-cmd-semicolon-hotkey.md)).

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
- [0015: Use the global hotkey for keyboard-driven active-editor corrections and inline AI rewrites](decisions/0015-hotkey-keyboard-correction-workflow.md)
- [0016: Omit AI-disabled status indicators in the menu bar and Settings](decisions/0016-omit-ai-disabled-status-indicator.md)
- [0017: Always use harper-core for live underlines and keep AI backends for on-demand rewrites](decisions/0017-harper-live-underlines-and-optional-ai-rewrites.md)
- [0018: Use CGEventTap with Shift+Cmd+; and per-app passthrough for the global hotkey](decisions/0018-cgeventtap-shift-cmd-semicolon-hotkey.md)
- [0019: Show live AI rewrite underlines alongside harper-core lints](decisions/0019-live-ai-rewrite-underlines-alongside-harper.md)
- [active-editor-overlay.md](specs/ui/active-editor-overlay.md)
- [fix-panel.md](specs/ui/fix-panel.md)
- [menu-bar.md](specs/ui/menu-bar.md)
- [settings.md](specs/ui/settings.md)
- [slack-composer.md](findings/slack-composer.md)
