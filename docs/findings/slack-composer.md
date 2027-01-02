# Slack Composer Accessibility & Rich-Text Findings

Measured across two spikes in `examples/ax_spike.rs` (commits `702a0f1`, `505399b`, `1427019`) on macOS 26 (Darwin 25.6) against Slack 4.53.269, 4.53.292, and 4.53.304.

## Activation & tree basics

- Setting `AXManualAccessibility = true` on Slack's `AXUIElement` exposes the composer `AXTextArea` within ~33 ms on a fresh Slack (12–16 ms in Claude Desktop and Grok Build). `AXEnhancedUserInterface` is not needed. The setting persists for the life of the Slack process.
- The composer is an `AXTextArea` (distinct from Slack's always-present `AXTextField` / `AXSearchField`). An empty composer reads `AXValue = "\n"`.
- System-wide `AXFocusedApplication` returned nothing; use `NSWorkspace` for the frontmost app.
- Slack's focus attributes read nothing while Slack is in the background; the composer must be located while Slack is frontmost.

## Reading & rich-content detection (flash-free)

`AXRTFForRange` returns `NoValue` (`-25212`), and `AXStyleRangeForIndex` returns a single run for the entire text. The AX tree (`AXChildren`) is the reliable flash-free detector:

| Content                           | Tree marker                                                                            |
| --------------------------------- | -------------------------------------------------------------------------------------- |
| Bold, italic, inline code, strike | `AXStrongStyleGroup`, `AXEmphasisStyleGroup`, `AXCodeStyleGroup`, `AXDeleteStyleGroup` |
| Labelled link                     | `AXLink` with `AXURL`                                                                  |
| Emoji                             | `AXImage`, class `emoji`                                                               |
| Bullet list                       | `AXList` (`AXContentList`)                                                             |
| Quote                             | `AXBlockQuoteLevel > 0`                                                                |
| Code block                        | `AXDOMClassList` contains `ql-code-block`                                              |
| Mention / auto-linked URL         | No dedicated role; splits the paragraph into multiple `AXStaticText` nodes             |

**Plain-draft heuristic (fitted to 4 drafts):** every paragraph is an `AXGroup` holding exactly one `AXStaticText` (with `AXBlockQuoteLevel == 0` and no block class), or an `AXEmptyGroup` (blank line). Verified to refuse a draft with one bold word without touching the composer.

## Write methods tested

| Method                                                                              | Result                       | Notes                                                                                                                                                                                                                                                                                                 |
| ----------------------------------------------------------------------------------- | ---------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `AXSelectedText` write (range or marker)                                            | **Ignored**                  | Returns `Success`; `AXValue` and visible field unchanged even after waiting >1 s for selection to settle.                                                                                                                                                                                             |
| `AXReplaceRangeWithText`                                                            | **Failed**                   | Returns `NoValue` (`-25212`) for all three tested parameter shapes.                                                                                                                                                                                                                                   |
| `AXValue` splice using `AXSelectedTextRange`                                        | **Broken past line 1**       | `AXSelectedTextRange` diverges from `AXValue` after the first newline (and around emoji).                                                                                                                                                                                                             |
| Whole-`AXValue` write (plain draft, `U+2028`)                                       | **Works (chosen for plain)** | Flash-free, no clipboard/keys, single `⌘Z`. Must read paragraphs from the AX tree (since `AXValue` hides blank lines), join with `U+2028` (plain `\n`/`\r` inserts an extra empty paragraph), poll the tree (~170 ms) before restoring the caret, then set caret in editor offsets (~105 ms to land). |
| `caret-keys` (collapsed `AXSelectedTextMarkerRange` + `CGEvent` backspaces/Unicode) | **Works (chosen for rich)**  | Demonstrated in `Automattic/harper#5308` (`CaretKeysTextHandler`): flash-free, clipboard-free, preserves inline formatting, `U+FFFC` emoji, mentions (via overlap guard), and `1x ⌘Z` undo on single-span edits. Multi-hunk LLM diffs still need live measurement in Slacker.                         |
| `delta-edit` (`slack/texty` Quill Delta via `⌘A`/`⌘C`/`⌘V`)                         | **Works, but flashes**       | Preserves mentions, emoji, links, formatting, code blocks, lists, quotes, and selections; single `⌘Z`. Ruled out by the no-visible-selection requirement (selects composer ~120 ms on copy + ~111 ms on paste). Leaves an extra trailing newline on block-ending drafts (trimmed on send).            |
| `patch-markers-paste` (walked `AXSelectedTextMarkerRange` + `⌘V`)                   | **Works, but flashes**       | Preserves rich content without undocumented clipboard formats; single `⌘Z`. Ruled out by the no-visible-selection requirement.                                                                                                                                                                        |
| `AXPress` on `Edit > Copy` / `Paste`                                                | **Frontmost only**           | Works when Slack is frontmost; returns `Success` and does nothing in the background.                                                                                                                                                                                                                  |

## Chromium `AXSelectedTextMarkerRange` notes

- `AXTextMarkerForIndex` counts across the whole Slack window (including sidebar) and skips `U+FFFC`, so flat index arithmetic lands outside the composer.
- Walking from the composer's `AXTextMarkerRangeForUIElement` start marker via `AXNextTextMarkerForTextMarker` gives accurate per-character markers past newlines and emoji, because Chromium serializes `(AXTreeID, AXNodeID, offset, affinity)` into each opaque marker and resolves selections asynchronously in Blink.
- **Span bounds (measured 2027-01-01 on macOS 26):** `AXBoundsForTextMarkerRange` on Slack's composer `AXTextArea` (and enclosing `AXWebArea`) returns the full `AXTextArea` frame even for short sub-ranges (e.g., `(589, 1221, 927, 38)` for a 5-character range), and `AXBoundsForRange` on the `AXTextArea` returns an empty rect. Querying `AXBoundsForRange` on descendant `AXStaticText` nodes returns exact per-character/word bounds (e.g., `(635, 1231, 52, 18)` for `"smthing"` and exact zero-width rects for insertions).

## Cross-app baseline (2026-12-19)

- **Claude Desktop (19.39161.4):** whole-`AXValue` splice preserved a mention chip, emoji, and markdown bold; caret writes land 100–300 ms late.
- **Grok Build (3.35.11):** whole-`AXValue` splice flattened a mention (`AXButton`) and bold (`AXStrongStyleGroup`), keeping emoji.

## Untested / open gaps

- Whole-`AXValue` (`write-value`) with Slack in the background, and with a partial selection.
- Leading, trailing, or doubled blank lines; caret on a blank line; Enter on a draft with a blank line.
- Non-BMP emoji in written plain text.
- Plain-paragraph heuristic on wrapped lines, mention-only lines, and other `slackslug` types.
- Whether `⌃⌥G` is swallowed by Carbon or also reaches Slack.
- Multi-hunk `caret-keys` undo coalescing, timing across long drafts, and paragraph-boundary edits in Slack.
- Slack with no window open, editing an existing message, or a thread reply.

## Related

- [design.md](../design.md)
- [0001: Write only to plain drafts, with no visible selection](../decisions/0001-plain-draft-write-only.md)
- [0006: Edit rich drafts with AX caret-keys, and show fallbacks in an NSH floating panel](../decisions/0006-rich-draft-caret-keys-and-fix-panel.md)
- [0009: Open the editor window via global hotkey and use live active-editor integration](../decisions/0009-editor-hotkey-and-live-active-editor.md)
- [2026-10-31-ax-spike.md](../history/2026-10-31-ax-spike.md)
- [2026-11-21-rich-text-spike.md](../history/2026-11-21-rich-text-spike.md)
- [active-editor-overlay.md](../specs/ui/active-editor-overlay.md)
