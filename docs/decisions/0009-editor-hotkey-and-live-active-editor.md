# 0009: Open the editor window via global hotkey and use live active-editor integration

- **Date:** 2026-12-26
- **Amends:** [0002](0002-carbon-hotkey.md): global hotkey opens the editor window instead of triggering an in-place check; [0004](0004-rust-and-nsh-for-further-ui.md): commits to the editor window and live active-editor overlays; [0006](0006-rich-draft-caret-keys-and-fix-panel.md): expands overlay surface from fallback-only review to live underlines and per-issue suggestion popups
- **Amended by:** [0015](0015-hotkey-keyboard-correction-workflow.md): global hotkey drives keyboard active-editor corrections and inline AI rewrites instead of opening the standalone editor window
- **Related:** [0001](0001-plain-draft-write-only.md), [0008](0008-model-backend-abstraction.md), [0010](0010-three-tier-visual-testing-and-ui-crate.md), [0012](0012-three-state-ai-backend-selection.md), [0014](0014-ui-spec-contract-and-workflow.md), [0015](0015-hotkey-keyboard-correction-workflow.md), [0016](0016-omit-ai-disabled-status-indicator.md), [0017](0017-harper-live-underlines-and-optional-ai-rewrites.md), [0018](0018-cgeventtap-shift-cmd-semicolon-hotkey.md), [0019](0019-live-ai-rewrite-underlines-alongside-harper.md), [design.md](../design.md), [slack-composer.md](../findings/slack-composer.md), [fix-panel.md](../specs/ui/fix-panel.md), [active-editor-overlay.md](../specs/ui/active-editor-overlay.md), [menu-bar.md](../specs/ui/menu-bar.md), [settings.md](../specs/ui/settings.md)

## Context

Slacker originally triggered a whole-draft external-app check via global hotkey ([0002](0002-carbon-hotkey.md)) with a menu-only UI ([0004](0004-rust-and-nsh-for-further-ui.md)) and a fallback-only floating review panel ([0006](0006-rich-draft-caret-keys-and-fix-panel.md)). Now that NSH windows (`slacker-vdk`, `slacker-27c`) and a Harper Desktop-style editor (`slacker-4eo`) are part of the product, users want two clean workflows:

- A global hotkey that immediately summons the built-in editor window from anywhere.
- Live, non-intrusive active-editor integration in opted-in apps (modeled on Harper Desktop) with underlines and suggestion popups, without adding a floating field button or badge.

Alternatives considered:

- Keep hotkey-only whole-draft checks: misses live feedback while typing and leaves the editor window without a fast global entry point.
- Add a floating field button or issue-count badge: adds visual clutter inside external composers such as Slack.
- Global keystroke monitoring (Input Monitoring permission): unnecessary permission and privacy surface when Accessibility observation of the focused field suffices.

## Decision

- Reassign the Carbon global hotkey ([0002](0002-carbon-hotkey.md)) to open and focus the standalone editor window; Carbon `RegisterEventHotKey` (requiring no Input Monitoring permission) remains the hotkey mechanism.
- Adopt live, debounced active-editor integration in opted-in apps (off by default): read the focused text field via Accessibility without altering selection or the clipboard, draw transparent click-through underlines over detected issues, and show non-activating suggestion popups on interaction to apply or dismiss individual fixes.
- Omit any floating field button or issue-count badge over external text fields.
- Preserve [0001](0001-plain-draft-write-only.md) and [0006](0006-rich-draft-caret-keys-and-fix-panel.md) write-back invariants: flash-free, clipboard-free edits (whole-field replacement for plain drafts; localized `caret-keys` edits with mention and `U+FFFC` guards for rich drafts), falling back to explicit copy and dismiss in the non-activating popup whenever direct write-back is blocked, stale, or an oversized rewrite.
- Keep UI surfaces decoupled from Accessibility and backend layers per [0004](0004-rust-and-nsh-for-further-ui.md), and keep checking behind the shared async backend abstraction ([0008](0008-model-backend-abstraction.md)).

## Consequences

- Users get immediate access to the standalone editor from anywhere via the global hotkey, and passive inline feedback in opted-in apps without field-corner chrome.
- Active-editor integration requires debounced Accessibility reads, screen-bounds mapping for underlines, and graceful handling of apps that do not report character bounds.
- Existing hotkey-flow Beads tasks (`slacker-y9x`, `slacker-540`) will need their scope aligned with live overlays and editor-opening hotkey behavior.
