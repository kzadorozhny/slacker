# 0006: Edit rich drafts with AX caret-keys, and show fallbacks in an NSH floating panel

- **Date:** 2026-12-25
- **Amends:** [0001](0001-plain-draft-write-only.md): rich-draft editing and fallback presentation
- **Amended by:** [0009](0009-editor-hotkey-and-live-active-editor.md): expands overlay surface from fallback-only review to live underlines and per-issue suggestion popups
- **Depends on:** [0004](0004-rust-and-nsh-for-further-ui.md)
- **Related:** [0007](0007-tokio-async-gateway.md), [0008](0008-model-backend-abstraction.md), [0010](0010-three-tier-visual-testing-and-ui-crate.md), [0014](0014-ui-spec-contract-and-workflow.md), [0015](0015-hotkey-keyboard-correction-workflow.md), [0018](0018-cgeventtap-shift-cmd-semicolon-hotkey.md), [design.md](../design.md), [slack-composer.md](../findings/slack-composer.md), [fix-panel.md](../specs/ui/fix-panel.md), [active-editor-overlay.md](../specs/ui/active-editor-overlay.md), [menu-bar.md](../specs/ui/menu-bar.md)

## Context

[0001](0001-plain-draft-write-only.md) left rich-draft behavior open (`slacker-0h5`) because the write methods tested in the original spikes (`AXValue`, `delta-edit`, and `patch-markers-paste`) either flattened rich content or flashed visible text selections on screen.

Two later implementations in `Automattic/harper` changed the options available:

- `Automattic/harper#5308` (`CaretKeysTextHandler`) demonstrated a flash-free, clipboard-free rich-editor edit path on macOS Slack using walked AX text markers, a length-0 collapsed caret (`AXSelectedTextMarkerRange`), and `CGEvent` backspaces plus Unicode text typing, guarded against mention nodes and embedded objects (`U+FFFC`).
- `Automattic/harper#5309` demonstrated a non-activating `NSPanel` overlay that handles hover, tooltips, and clicks without stealing focus from the target editor.

Alternatives considered:

- Panel-only for all rich drafts (no in-place editing): safe and flash-free, but adds manual copy/paste friction even for trivial typos in formatted drafts.
- `delta-edit` or `patch-markers-paste`: preserves rich content, but violates [0001](0001-plain-draft-write-only.md)'s no-visible-selection-flash requirement.
- Skip rich drafts with a warning: stays menu-only, but leaves common Slack drafts with mentions, emoji, or links unfixable.
- Plain AppKit panel without piloting NSH: avoids raising macOS and Rust minimums immediately, but defers testing [0004](0004-rust-and-nsh-for-further-ui.md)'s preferred UI path on the first real popup.
- Pasteboard-only fallback for `large_rewrite` or stale text: silently overwrites the user's clipboard and gives no inline preview.

## Decision

This decision settles `slacker-0h5`, unblocking `slacker-540` and `slacker-y9x`.

- Keep plain drafts on whole-`AXValue` writes per [0001](0001-plain-draft-write-only.md).
- Edit rich drafts in Slack and other marker-capable Chromium/Electron editors in place using `caret-keys` (`slacker-y3p`): align `AXValue` / tree text to the AX text-marker string, diff into minimal localized trimmed hunks, verify snapshot freshness, refuse any hunk overlapping mention nodes or embedded objects (`U+FFFC`), walk markers to each hunk's end, place a collapsed caret (`AXSelectedTextMarkerRange` of length 0), wait for the caret to settle, send `CGEvent` backspaces and Unicode text, and restore the prior caret.
- Route **all** fallback and review cases — rich-draft edits blocked by mention, `U+FFFC`, or structural guards or marker/focus failure, `large_rewrite` (>30% word-level edit distance), and stale text changed mid-flight — to a non-activating floating fix panel (Copy / Dismiss, closes on outside click or Escape, never steals editor focus).
- Pilot NSH (`AppView` written in Rust, not TSX) inside a Slacker-owned borderless non-activating `NSPanel` for this panel (`slacker-540`, `slacker-vdk`), subject to [0004](0004-rust-and-nsh-for-further-ui.md)'s four verification checks; fall back to plain AppKit if NSH fails any check.

## Consequences

- Rich drafts with mentions, emoji, links, and formatting get flash-free, clipboard-free in-place fixes whenever edits do not overlap protected nodes.
- Users get a consistent, non-disruptive floating panel for all fallback and review cases without silently clobbering their clipboard.
- Multi-hunk LLM diffs via `caret-keys` require live verification in Slack (`slacker-ufn`) for undo coalescing, timing across long drafts, and paragraph-boundary edits.
- Piloting NSH raises minimums to macOS 14 and Rust 1.97 per [0004](0004-rust-and-nsh-for-further-ui.md).
