# 0015: Use the global hotkey for keyboard-driven active-editor corrections and inline AI rewrites

- **Date:** 2026-12-29
- **Amends:** [0009](0009-editor-hotkey-and-live-active-editor.md): global hotkey drives keyboard active-editor corrections and inline AI rewrites instead of opening the standalone editor window
- **Amended by:** [0018](0018-cgeventtap-shift-cmd-semicolon-hotkey.md): global hotkey mechanism and default chord (`CGEventTap` `⇧⌘;` with per-app passthrough); [0019](0019-live-ai-rewrite-underlines-alongside-harper.md): global hotkey no-ops when no selection or underlines remain instead of triggering a full-field/paragraph AI rewrite
- **Depends on:** [0002](0002-carbon-hotkey.md)
- **Related:** [0001](0001-plain-draft-write-only.md), [0006](0006-rich-draft-caret-keys-and-fix-panel.md), [0008](0008-model-backend-abstraction.md), [0012](0012-three-state-ai-backend-selection.md), [0016](0016-omit-ai-disabled-status-indicator.md), [0017](0017-harper-live-underlines-and-optional-ai-rewrites.md), [design.md](../design.md), [active-editor-overlay.md](../specs/ui/active-editor-overlay.md), [fix-panel.md](../specs/ui/fix-panel.md), [menu-bar.md](../specs/ui/menu-bar.md), [settings.md](../specs/ui/settings.md)

## Context

[0009](0009-editor-hotkey-and-live-active-editor.md) reassigned the Carbon global hotkey ([0002](0002-carbon-hotkey.md)) to open and focus the standalone editor window while leaving active-editor suggestions pointer-driven (mouse-over or right-click).

What changed since [0009](0009-editor-hotkey-and-live-active-editor.md): users typing in opted-in external apps want a keyboard-first correction loop—stepping through active underlines, picking variants, accepting or ignoring fixes, and requesting inline AI rewrites without reaching for the pointer or switching windows—while opening the standalone editor window strictly from the menu bar suffices. Unlike the hotkey-only whole-draft flow rejected in [0009](0009-editor-hotkey-and-live-active-editor.md), live active-editor underlines remain in place; the global hotkey layers keyboard navigation and targeted inline AI rewrites on top of them.

Alternatives considered:

- Keep the global hotkey opening the standalone editor window ([0009](0009-editor-hotkey-and-live-active-editor.md)): forces pointer interaction for active-editor suggestions and breaks keyboard-first flow.
- Context-aware hotkey (active-editor corrections inside a field, standalone editor otherwise): makes a single shortcut behave inconsistently across contexts; keeping the standalone editor menu-bar-only keeps hotkey behavior predictable.
- Open the standalone editor window instead of the floating fix panel for selection or field AI rewrites: pulls focus out of the target app and adds window-switching friction for inline edits.

## Decision

Keep Carbon `RegisterEventHotKey` ([0002](0002-carbon-hotkey.md)) and live active-editor underlines ([0009](0009-editor-hotkey-and-live-active-editor.md)), and amend only `0009`'s global hotkey behavior:

- **Active-editor-only scope:** The global hotkey acts only when focus is inside an eligible opted-in external text field; outside opted-in active text fields it does nothing. The standalone editor window opens from the menu bar only.
- **Keyboard-driven underline mode:** When active underlines exist and no text is selected, pressing the global hotkey opens the floating `FixPanel` on the first active underline in hotkey-activated mode:
  - `Esc` closes the panel without ignoring.
  - `Up` / `Down` select variants (dictionary choices or rewrite variants).
  - `Left` / `Right` move to the previous / next active underline.
  - `Enter` accepts the active suggestion and advances to the next active underline (closing when none remain).
  - `Del` soft-ignores the active suggestion and advances to the next active underline (closing when none remain).
- **Inline AI rewrite fallback:** When the editor has a non-empty text selection—or when no active suggestions remain—pressing the global hotkey opens the floating `FixPanel` with an inline AI rewrite (when an AI backend is enabled per [0012](0012-three-state-ai-backend-selection.md)) targeting the selection, or else the entire editor field, or (when the field exceeds the backend length limit) the last paragraph up to that limit ending at the current cursor position.
- **Write-back and focus invariants:** All applies and blocked or oversized rewrites continue to honor [0001](0001-plain-draft-write-only.md) and [0006](0006-rich-draft-caret-keys-and-fix-panel.md) (no visible selection flash, no silent clipboard overwrite, and explicit Copy fallback when blocked).

## Consequences

- Keyboard-first users can resolve every active underline or invoke an inline AI rewrite without touching the pointer or leaving the active app.
- Hotkey-activated mode intercepts `Esc`, `Up`, `Down`, `Left`, `Right`, `Enter`, and `Del` while the panel is open without leaking keypresses into the target editor or requiring permanent global keystroke monitoring.
- The standalone editor window opens from the menu bar only; host hotkey wiring and Settings/Editor tracking issues (`slacker-mbu`, `slacker-g4n`, `slacker-4eo`) align with the active-editor hotkey workflow.
- When the AI backend is `None` ([0012](0012-three-state-ai-backend-selection.md)), pressing the hotkey with a selection or zero active suggestions dispatches no AI inference.
