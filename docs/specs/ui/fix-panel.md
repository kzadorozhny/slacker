# Fix Panel (`crates/ui/src/fix_panel.rs`)

- **Beads:** `slacker-540`, `slacker-1eo`, `slacker-4pn`, `slacker-sif`, `slacker-edg`, `slacker-ecc`
- **Fixtures:** `crates/test/src/fixtures.rs` (`fix-panel-*`)
- **Tier 1 Suite:** `crates/test/tests/fix_panel.rs`
- **Tier 2 Suite:** `crates/test/visual/fix-panel.test.ts`
- **Status:**
  - [x] `[OPEN]`

## Intent

> A compact, non-activating floating card that either lets users apply/dismiss an individual active-editor suggestion or review/copy/dismiss a fallback rewrite without stealing focus from the target app or silently overwriting the clipboard.

## Stories

- As a user, I can inspect an issue suggestion's colored replacement diff snippet and click the suggested text directly to apply it (with a subtle hover highlight indicating clickability) without losing focus in the app I am typing in.
- As a user, when a misspelled word or short phrase has multiple dictionary/spelling replacements, I can see them side by side as clickable pills (with a subtle hover highlight) and apply any choice in a single click without paging through `<` / `>`.
- As a user, when many dictionary replacements exist, the panel caps the visible replacement pills (up to 5) so the card stays compact, never scrolls, and keeps controls pinned and clickable.
- As a user, when a flagged word or suggestion is intentional (such as a name or jargon), I can soft-ignore it from the panel so it hides immediately and appears less often over time without permanently altering a dictionary.
- As a user, I should never have to scroll over long rewritten drafts inside the panel; the text replacement snippet should stay short enough to keep controls pinned and clickable.
- As a user, I should see a panel that matches the active text editor's theme.
- As a user, I should see a full-sentence AI rewrite suggestion when it becomes available, as well as an AI rewrite of the selected text when a large enough selection is made.
- As a user, when multiple multi-word or AI rewrite variants are available, I can cycle through them with previous/next (`<` / `>`) controls and click the suggested text directly to apply it.
- As a user, I can see why a direct edit was blocked or flagged (mention guard, embedded object, structure guard, marker/focus failure, large rewrite, or stale draft) with hover/click-to-apply disabled on the preview text and an explicit Copy button instead.
- As a user, I can close the panel without acting via a compact `[×]` button, `Esc`, or moving away from the editor highlight (moving the pointer away in mouse-over trigger mode, or clicking outside in right-click trigger mode without moving the editor cursor).

## Open Questions

- None.

---

## Layout & Appearance

- **Hierarchy:** Root `id:fix-panel-root` (`role:dialog`, label `"Slacker fix suggestion"`), fixed `420pt` width (`PANEL_WIDTH`), compact auto-fitted height clamped to `<= 320pt` (`MAX_PANEL_HEIGHT`) via `estimate_payload_height`. Structure:
  - Quiet header (`id:fix-panel-header`): left side has small semantic accent dot + muted heading/category label + subtle status pill badge (`"Suggestion"`, `"AI Rewrite"`, `"Blocked"`, `"Review"`, or `"Outdated"`); top-right has a compact close icon button `id:fix-panel-dismiss` (`×`, `role:button[Close]`, closes without recording an ignore signal).
  - Status block (`accessibility_live_region: Polite`): concise explanation message + optional secondary detail line (kept quiet so the diff/preview text stays the visual hero).
  - Borderless preview body (`id:fix-panel-body`, directly on the `popover` card surface — no inner `muted` box, no inner border, and zero `scroll()` containers):
    - **Dictionary quick-pick mode (single-word / short spelling replacements):** Wrapping row of up to 5 clickable replacement pills (`id:fix-panel-choice-0`..`id:fix-panel-choice-4`, `role:button[Apply "<choice>"]`) with a subtle hover background/border highlight; clicking any pill applies it immediately in one click without paging through `<` / `>`.
    - **Suggestion / AI Rewrite mode (localized phrase or full-sentence / selection rewrite):** Single flowing inline word-level diff paragraph wrapped in a clickable container (`id:fix-panel-apply`, `role:button[Apply suggested fix]`) with a subtle hover surface highlight indicating clickability (no separate `"Apply"` button). Capped at 4 lines (`.number_of_lines(4)` with trailing ellipsis `…`) and zero scrollbars:
      - Unchanged context words render in regular `body()` (`popover_foreground`).
      - Removed runs render inline with `.line_through()` in red/destructive foreground on a subtle red-tinted rounded span background; omitted for pure insertions.
      - Added/replacement runs render inline in `SEMIBOLD` green/positive foreground on a subtle green-tinted rounded span background; omitted for pure deletions.
      - To avoid duplicate `test_id`s in multi-edit diffs, `id:fix-panel-original` attaches only to the first removed span and `id:fix-panel-replacement` attaches only to the first added span (when present).
    - **Fallback / blocked mode:** Compact preview snippet of `suggested_text` rendered directly on the card surface, capped at 4 lines with trailing ellipsis (`…`). **Hover effect is disabled** and the preview text is non-clickable.
  - Footer (no `"Apply"` or `"Dismiss"` text buttons):
    - **Dictionary / Suggestion / AI Rewrite modes:** Left side holds an optional quiet `"Ignore"` button (`id:fix-panel-ignore`, `role:button[Ignore suggestion]`) to hide the underline immediately and record a soft-ignore signal. Right side: when multi-word / AI rewrite mode has `> 1` variant, compact `id:fix-panel-prev-variant` (`<`, `role:button[Previous suggestion variant]`) and `id:fix-panel-next-variant` (`>`, `role:button[Next suggestion variant]`), disabled at the first/last variant and hidden when `<= 1` variant; otherwise muted `"Esc to close"` hint.
    - **Fallback / blocked mode:** Left-aligned solid `id:fix-panel-copy` (`"Copy"`, `role:button[Copy suggested fix]`) button + muted `"Esc to close"` hint on the right.
- **Typography & Spacing:** Uses `UiTypeScale` (`crates/ui/src/typography.rs`, `16pt` default base, `12..=24pt` range):
  - Header label, badge, detail line, `"Esc to close"` hint: `meta()`.
  - Explanation message: `secondary()`.
  - Inline diff paragraph (unchanged context, removed strikethrough, added `SEMIBOLD`), dictionary pill labels, and fallback preview snippet: `body()`.
  - Action buttons, dictionary pills, and `[×]` / `<` / `>` icon buttons: hit target height `>= control_height()` (`28pt` minimum).
- **Appearance (`Light` / `Dark`):** Matches the active text editor's Light/Dark appearance for the fix panel only (other Slacker windows remain on macOS system appearance), falling back to system appearance when the target app's theme cannot be determined. Uses semantic theme tokens (`popover`/`popover_foreground`, `muted_foreground`, `secondary`/`secondary_foreground` badge, `border` 1pt outer card border), distinct Light/Dark removed/added foreground and span-tint tokens, and a subtle hover surface token (active only on dictionary pills and clickable Suggestion/AI-Rewrite diff, never on Fallback preview). Light and Dark tokens must differ (`assert_theme_differs`) and every text, badge, pill, and diff span pair (removed foreground on removed tint, added foreground on added tint) must satisfy `WCAG_AA_NORMAL` (`4.5:1`) contrast.
- **Overflow:** Never scrolls vertically. Outer panel uses `overflow_hidden`, `id:fix-panel-body` caps diff/fallback snippets to a 4-line budget (`.number_of_lines(4)` with trailing ellipsis `…`), and dictionary quick-pick mode caps visible pills at 5 items so header `[×]` and footer controls stay pinned and clickable.

## Interactions

- When the user clicks a dictionary pill `id:fix-panel-choice-<idx>` (`role:button[Apply "<choice>"]`), the view posts `host_post(FIX_PANEL_POST_APPLY, suggestion_for_choice.to_json())` (`"fix_panel.apply"`).
- When the user clicks the suggested diff text `id:fix-panel-apply` (`role:button[Apply suggested fix]`), the view posts the currently selected variant via `host_post(FIX_PANEL_POST_APPLY, suggestion.to_json())` (`"fix_panel.apply"`).
- When the user clicks `id:fix-panel-ignore` (`role:button[Ignore suggestion]`), the view posts `host_post(FIX_PANEL_POST_IGNORE, suggestion.to_json())` (`"fix_panel.ignore"`), hiding the underline immediately and recording a soft-ignore signal so the host surfaces it less often over time.
- When the user clicks `id:fix-panel-prev-variant` (`role:button[Previous suggestion variant]`) or `id:fix-panel-next-variant` (`role:button[Next suggestion variant]`), the view steps through multi-word / AI rewrite variants in place (bounded to `0..variants.len()`, no wrap, updating the inline diff snippet and explanation without closing the panel or posting a host event).
- When the user clicks `id:fix-panel-copy` (`role:button[Copy suggested fix]`, Fallback mode only), the view posts `host_post(FIX_PANEL_POST_COPY, { "text": content.suggested_text })` (`"fix_panel.copy"`), sending the full `suggested_text` even when the preview snippet is truncated. Hovering or clicking the preview text in Fallback mode has no hover state and posts nothing.
- When the user clicks `id:fix-panel-dismiss` (`×`, `role:button[Close]`), the view posts `host_post(FIX_PANEL_POST_DISMISS, suggestion.to_json() | null)` (`"fix_panel.dismiss"`), closing the panel without recording a soft-ignore signal.
- When the host sends `on_host_event(FIX_PANEL_EVENT_SHOW, payload)` (`"fix_panel.show"`), the view decodes via `FixPanelPayload::from_json`, resets the active variant index to `0` (or the payload's clamped initial index), and transitions mode/content cleanly.
- **Host window (`crates/app/src/windows/fix_panel.rs`):** Borderless non-activating `NSPanel` that never steals editor focus, applies any detected active-editor Light/Dark appearance override to this panel window only, always closes on `Escape` or `[×]`, and supports two configurable trigger/dismissal modes:
  1. **Show on mouse over:** Moving the pointer away from both the editor highlight and the panel dismisses the panel automatically.
  2. **Show on right click (does not move editor cursor):** Right-clicking an underline opens the panel without moving the editor caret; the panel stays open on pointer exit and dismisses on outside click, `Escape`, `[×]`, or applying/copying.
- **Capabilities:** `fix_panel_capabilities()` grants `fix_panel.apply`, `fix_panel.copy`, `fix_panel.dismiss`, and `fix_panel.ignore` (mirrored in `crates/test/src/harness.rs` `harness_capabilities()` and `crates/test/nsh.json`).

## State Matrix

Every row has a matching kebab-case fixture in `crates/test/src/fixtures.rs` and appears in `mise run storybook`.

| Fixture ID                            | State / Permutation                      | Key Inputs                                                       | Expected Behavior / Visual                                                                                                                                                                                                                                                     |
| :------------------------------------ | :--------------------------------------- | :--------------------------------------------------------------- | :----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `fix-panel-dictionary-choices`        | Dictionary: Multiple single-word choices | `"teh"` → `["the", "ten", "tea"]`, unknown/misspelled word       | Side-by-side clickable pills (`id:fix-panel-choice-0..2`) with hover highlight; single click posts `fix_panel.apply`; quiet `"Ignore"` button posts `fix_panel.ignore`; `[×]` in header closes without ignoring; no `Apply` button and no `<` / `>`.                           |
| `fix-panel-dictionary-choices-capped` | Dictionary: Choice cap                   | 8 candidate single-word replacements                             | Renders at most 5 pills with zero scrollbars; `[×]` and `"Ignore"` stay pinned and clickable.                                                                                                                                                                                  |
| `fix-panel-suggestion-replace`        | Suggestion: Replace                      | `"teh"` → `"the"` (or multi-word contextual phrase), detail line | Quiet header (`"Suggested fix"` / `"Suggestion"` + `[×]`); clickable inline word-level diff (`id:fix-panel-apply`) with hover highlight (unchanged context, red strikethrough removed on red tint, green `SEMIBOLD` added on green tint); no `Apply` or `Dismiss` text button. |
| `fix-panel-suggestion-insert`         | Suggestion: Insert                       | `""` → `"very"`, no detail                                       | Clickable inline diff shows green `SEMIBOLD` `"very"` on green tint only with hover highlight (no placeholder text); `[×]` in header.                                                                                                                                          |
| `fix-panel-suggestion-delete`         | Suggestion: Delete                       | `"extra"` → `""`, no detail                                      | Clickable inline diff shows red strikethrough `"extra"` on red tint only with hover highlight (no placeholder text); `[×]` in header.                                                                                                                                          |
| `fix-panel-ai-rewrite`                | Suggestion: AI Rewrite                   | Multi-edit sentence or selection rewrite, detail line            | Quiet header (`"AI Rewrite"` badge + `[×]`), clickable inline word-level diff with hover highlight, capped at 4 lines with trailing ellipsis (`…`) and zero scrollbars; clicking diff posts `fix_panel.apply`.                                                                 |
| `fix-panel-suggestion-variants`       | Suggestion: Multiple rewrite variants    | 3 multi-word/AI rewrite variants (index 0 active), detail line   | Clickable inline diff for active variant; footer right displays `<` (disabled) and `>` (enabled); clicking `>` advances the diff (bounded, no wrap) and clicking diff posts the selected variant.                                                                              |
| `fix-panel-mention-guard`             | Fallback: Mention guard                  | `RichDraftMentionGuard`, detail                                  | Quiet header (`"Mention protected"` / `"Blocked"` + `[×]`); preview hover disabled and non-clickable; left-aligned `Copy` button.                                                                                                                                              |
| `fix-panel-embedded-object`           | Fallback: Embedded object                | `RichDraftEmbeddedObject`, no detail                             | Quiet header (`"Embedded item protected"` / `"Blocked"` + `[×]`); preview hover disabled and non-clickable; left-aligned `Copy` button.                                                                                                                                        |
| `fix-panel-structure-guard`           | Fallback: Structure guard                | `RichDraftStructureGuard`, detail                                | Quiet header (`"Rich draft not edited"` / `"Blocked"` + `[×]`); preview hover disabled and non-clickable; left-aligned `Copy` button.                                                                                                                                          |
| `fix-panel-marker-or-focus`           | Fallback: Marker / focus                 | `RichDraftMarkerOrFocusFailed`, no detail                        | Quiet header (`"Could not apply in place"` / `"Blocked"` + `[×]`); preview hover disabled and non-clickable; left-aligned `Copy` button.                                                                                                                                       |
| `fix-panel-large-rewrite-pct`         | Fallback: Large rewrite (%)              | `LargeRewrite { distance_percent: Some(42) }`, no detail         | Message cites `42%`; `"Review"` badge + `[×]`; preview hover disabled and non-clickable; left-aligned `Copy` button.                                                                                                                                                           |
| `fix-panel-large-rewrite-no-pct`      | Fallback: Large rewrite (no %)           | `LargeRewrite { distance_percent: None }`, detail                | Generic `>30%` message; `"Review"` badge + `[×]`; preview hover disabled and non-clickable; left-aligned `Copy` button.                                                                                                                                                        |
| `fix-panel-stale-text`                | Fallback: Stale draft                    | `StaleText`, no detail                                           | Quiet header (`"Draft changed"` / `"Outdated"` + `[×]`); preview hover disabled and non-clickable; left-aligned `Copy` button.                                                                                                                                                 |
| `fix-panel-medium-text`               | Fallback: Medium wrapping                | `MEDIUM_WRAPPING_TEXT`, 38%, detail                              | Compact preview fits within 4 lines on card surface without scrollbars; hover disabled; `[×]` and `Copy` pinned.                                                                                                                                                               |
| `fix-panel-long-truncated`            | Fallback: Long draft truncation          | `long_scrolling_text()` (16 paragraphs), 61%, detail             | Clamped to `<= 320pt`; snippet truncated to 4 lines with ellipsis (`…`) and zero scrollbars; hover disabled; `[×]` and `Copy` pinned; Copy posts full text.                                                                                                                    |

## Verification

- **Tier 1 (`mise run check`):**
  - [x] All fixtures pass `crates/test/src/lint.rs` (`assert_clean_layout`, CoreText height parity, `assert_text_contrast` including Light/Dark diff span fg/tint pairs, `assert_theme_differs`, `assert_labeled_controls`, `UiTypeScale` font sizes, and zero scroll containers).
  - [x] `WorkDelta` (`measure_work`) stays within budget on state transitions and variant stepping.
  - [x] `HostChannel` & local-interaction tests cover `fix_panel.show` (including variant-index reset), click-to-apply diff (`fix_panel.apply`), dictionary pill click-to-apply and 5-item cap, `fix_panel.ignore` (soft-ignore), fallback hover-disabled non-clickable preview, `fix_panel.copy` (full `suggested_text` on truncated snippet), `[×]` `fix_panel.dismiss` (close without ignoring), and `<` / `>` variant cycling bounds.
- **Tier 2 (`mise run visual-test -- --filter "fix panel" --reporter json`):**
  - [x] Drives `VisualHarness` via `harness.show` / `app.host.send(...)` (no `host.handlers` in `nsh test --target macos`).
  - [x] All dictionary pills, click-to-apply diffs, `Ignore`, variant-cycling (`<` / `>`), `[×]` close, and fallback `Copy` controls pass pointer hit-testing (no `ERR_NSH_TEST_COVERED`) in Light and Dark; hover highlight appears on clickable suggestions/pills and stays disabled on fallback previews.
  - [x] Keyboard focus order matches visual top-to-bottom / left-to-right order.
  - [x] Screenshots in `crates/test/artifacts/` visually inspected in `Light` and `Dark`.
- **Storybook (`mise run storybook`):**
  - [ ] All `fix-panel-*` fixtures visually reviewed across `Light` / `Dark` and `UiTypeScale` (`+/-`, `12pt`–`24pt`).
- **Tier 3 (`mise run app-test` — milestone only):**
  - [ ] Verified inside `dist/Slacker.app` for `NonActivatingPanel` focus preservation, panel-only active-editor Light/Dark theme override, Escape/`[×]` dismissal, mouse-over trigger (pointer exit dismiss), right-click trigger (does not move editor cursor), and click-through overlay positioning.

## Related

- [design.md](../../design.md)
- [0006: Edit rich drafts with AX caret-keys, and show fallbacks in an NSH floating panel](../../decisions/0006-rich-draft-caret-keys-and-fix-panel.md)
- [0009: Open the editor window via global hotkey and use live active-editor integration](../../decisions/0009-editor-hotkey-and-live-active-editor.md)
- [0013: Add interactive Storybook, split crates/test layout, and gate Tier 3 app-test on an opt-in hook](../../decisions/0013-storybook-and-tier3-app-test-hook.md)
- [0014: Track per-view UI contracts in two-part specs with read-only final status](../../decisions/0014-ui-spec-contract-and-workflow.md)
