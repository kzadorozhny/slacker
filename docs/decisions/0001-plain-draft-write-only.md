# 0001: Write only to plain drafts, with no visible selection

- **Date:** 2026-12-19
- **Amended by:** [0006](0006-rich-draft-caret-keys-and-fix-panel.md): rich-draft editing and fallback presentation
- **Related:** [0004](0004-rust-and-nsh-for-further-ui.md), [0009](0009-editor-hotkey-and-live-active-editor.md), [0015](0015-hotkey-keyboard-correction-workflow.md), [design.md](../design.md), [slack-composer.md](../findings/slack-composer.md), [2026-10-31-ax-spike.md](../history/2026-10-31-ax-spike.md), [2026-11-21-rich-text-spike.md](../history/2026-11-21-rich-text-spike.md)

## Context

Slack's composer is a Quill rich-text editor inside Electron. Two spikes tested how to write corrected text back:

- `AXSelectedText` writes return `Success` and are ignored by Slack.
- `AXReplaceRangeWithText` returns `NoValue` (`-25212`).
- Whole-`AXValue` writes work cleanly with one `⌘Z` and no visible selection, but flatten mentions, emoji, links, and formatting.
- `delta-edit` (copying/editing `slack/texty` via `⌘A`/`⌘C`/`⌘V`) and `patch-markers-paste` (selecting each typo span via `AXSelectedTextMarkerRange` and pasting) both preserve rich content, but both flash visible selections on screen.

A hard UX requirement was set: **no visible selection flash while writing.**

## Decision

- Write directly to the composer **only on plain drafts**, using a whole-`AXValue` write behind an AX-tree plain-draft check, joining paragraphs with `U+2028`, waiting for the tree to settle, and restoring the caret in editor offsets.
- Do **not** run `delta-edit` or `patch-markers-paste` automatically, because both violate the no-flash requirement.
- Never write a rich draft through `AXValue`. How to present fixes for rich drafts (e.g. showing the fix in Slacker's UI) is tracked as a separate P0 decision.

## Consequences

- Plain drafts get a fast, flash-free, clipboard-free fix with single-step `⌘Z` undo.
- Rich drafts cannot be silently edited in place until either a flash-free write path exists or an explicit UX trade-off is chosen.
- The plain-paragraph tree heuristic and caret offset rule are fitted to tested drafts on Slack 4.53.304 and need broader edge-case verification.
