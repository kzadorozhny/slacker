# Active Editor Overlay (`crates/ui/src/overlay.rs`)

- **Beads:** `slacker-ekg`, `slacker-0zr`, `slacker-1eo`, `slacker-qrc`, `slacker-16s`, `slacker-9sf`, `slacker-b87`, `slacker-0c7`, `slacker-che`
- **Fixtures:** `crates/test/src/fixtures.rs` (`overlay-*`, defined in `crates/test/src/storybook/overlay.rs`)
- **Tier 1 Suite:** `crates/test/tests/storybook.rs` (plus unit tests in `crates/ui/src/overlay.rs`, `crates/test/src/storybook/overlay.rs`, `crates/app/src/active_editor/overlay.rs`, `crates/app/src/active_editor/hit_test.rs`, `crates/app/src/ax/bounds.rs`)
- **Tier 2 Suite:** N/A (live overlay is an AppKit `NSPanel` verified via Tier 3 `mise run app-test`; anchored popup Tier 2 rendering is covered by `crates/test/visual/fix_panel.test.ts`)
- **Status:**
  - [x] `[OPEN]`

## Intent

> A transparent, click-through overlay rendered directly over detected writing issues in opted-in external text fields using color-coded rounded underline bars (coral-red for spelling, blue for grammar and mechanics, green for clarity and style) and compact centered insertion indicators, with zero floating field buttons or badges. Interacting with an underline—or pressing the Slacker global hotkey—opens the anchored suggestion popup beside the span (or triggers an inline AI rewrite) without stealing focus or moving the editor caret.

## Stories

- As a user, I see color-coded underline bars under flagged spans (coral-red for spelling and typos, blue for grammar and mechanics, green for clarity and style) and compact centered indicators at insertion points, with no floating field button or issue-count badge.
- As a user, typing, clicking, scrolling, and text selection pass straight through the overlay unmodified to the app underneath without stealing focus or flashing selections.
- As a user, underlines follow soft-wrapped lines, clip inside the field's visible scroll area, reposition on window move/scroll/resize, and clear immediately on text edits, focus loss, app switches, disabled browser domains, or disabling checking.
- As a user, I can open a suggestion popup anchored directly above an underlined span (flipping below near the top edge) either by hovering over it (dismissing automatically when I move away) or by right-clicking it without moving my cursor or opening the app's context menu, depending on my chosen trigger mode.
- As a user typing in an opted-in active editor, I can press the Slacker global hotkey to open the fix panel on the first underlined issue without lifting my hands from the keyboard.
- As a user in hotkey-activated mode, I can move between underlines with Left/Right arrows, choose a variant with Up/Down arrows, accept a suggestion and advance to the next underline with Enter, soft-ignore it and advance to the next underline with Del, or close the panel with Esc.
- As a user pressing the global hotkey when text is selected—or when no active suggestions remain—the fix panel opens with an inline AI rewrite of the selection, the entire editor field, or (when the text exceeds the length limit) the last paragraph up to that limit ending at the current cursor position.
- As a user in rich-text composers (such as Slack), underlines stay clear of inline mentions and embedded attachments, and blocked edits or large rewrites fall back cleanly to the suggestion popup.
- As a user, Slacker skips small or non-prose inputs—such as number fields, date/time or short form inputs, custom selectors, dropdowns, and search or password fields—so underlines only appear where I am writing prose.
- As a user in web browsers and Electron apps, Slacker ignores placeholder and hint text (such as empty-input prompts like `"Ask Gemini"` or `"Message #channel"`) so it never spell-checks or underlines app-supplied hints.
- As a user in an opted-in app that does not expose character screen bounds, Slacker omits underlines (without adding a floating field badge) and shows an indicator on the menu bar icon with a message that highlights are unavailable.

## Open Questions

- None.

---

## Layout & Appearance

- **Overlay Window & Chrome:** Transparent, borderless, shadowless, click-through, non-activating `NSPanel` floating across all Spaces and full-screen windows at `NSPopUpMenuWindowLevel - 1` (above target windows, strictly beneath `FixPanel` at `NSPopUpMenuWindowLevel`). Sizes to the tightest clipped bounds of active segments and paints only underline bars—zero floating field buttons, issue-count badges, background cards, or hit-testable chrome. When an opted-in prose field exposes no character screen bounds, the overlay remains completely hidden (zero bars, zero floating field badge) and delegates status to the menu bar icon indicator and `"Highlights unavailable"` message.
- **Underline Treatments (`crates/ui/src/overlay.rs`):**
  - **Stroke geometry:** Solid `2.0pt` height (`UNDERLINE_HEIGHT`) rounded bars with `1.0pt` corner radius (`UNDERLINE_CORNER_RADIUS`) across all categories, aligned along the bottom edge of each resolved span rect.
  - **Span shapes (`UnderlineSpanKind`):** `Range` spans the full width of replaced or deleted text, splitting into one bar per visual line on soft wraps; `Insertion` renders a `6.0pt`-wide centered bar (`INSERTION_INDICATOR_WIDTH`) under zero-length insertion points (preserving wider OS-reported widths when `>= 6.0pt`).
  - **Correction category palette (`UnderlineCategory`, grouped from Harper's `LintKind` categories):**
    - **Spelling & Typos (`UnderlineCategory::Spelling`, Coral-Red):** `(0.90, 0.25, 0.22, 0.88)` / `0xE640_38E0` — spelling mistakes, typos, word-boundary errors, malapropisms, and eggcorns.
    - **Grammar & Mechanics (`UnderlineCategory::Grammar`, Blue):** `(0.15, 0.45, 0.92, 0.88)` / `0x2673_EBE0` — grammar, agreement, punctuation, capitalization, formatting, usage, word order, and grammatical insertions or deletions.
    - **Clarity & Style (`UnderlineCategory::Clarity`, Green):** `(0.11, 0.60, 0.33, 0.88)` / `0x1C99_54E0` — style, readability, redundancy, repetition, word choice, enhancements, and AI rewrites.
  - **Rich-text composer boundaries:** Underlines never overlap inline mentions or embedded attachments (`U+FFFC`) in rich-text composers such as Slack.
- **Popup Anchoring & Placement:**
  - **Underlined span rect:** Anchors pointer-triggered popups and hotkey-activated underline navigation to the active underline's unpadded span rect (never the enclosing edit control), re-anchoring whenever stepping via `Left` / `Right` or advancing via `Enter` / `Del`.
  - **Selected text span rect:** Anchors hotkey-triggered inline AI rewrites of a selection to the selection's span rect, falling back to the field's visible frame when span bounds are unavailable.
  - **Visible field frame:** Used only when no span rect exists (whole-draft large rewrite, full-field or cursor-bounded last-paragraph AI rewrite without span bounds, or apply-time fallback without a prior span anchor).
  - Opens `Above` by default separated by `8.0pt` (`POPUP_ANCHOR_GAP`), flips `Below` when vertical space above is insufficient, left-aligns to the anchor rect, and clamps inside the target display's visible frame with an `8.0pt` margin (`POPUP_SCREEN_MARGIN`). Forwards `Above` / `Below` placement and detected active-editor Light/Dark appearance to `FixPanelView` (`crates/ui/src/fix_panel.rs`).
- **Appearance (`Light` / `Dark`):** Semi-opaque coral-red, blue, and green bars paint transparently over light or dark external editors with no background card, each maintaining `>= 3.0:1` WCAG AA non-text contrast on both Light (`#FFFFFF`) and Dark (`#1E1E1E`) editor surfaces (`3.55:1`/`3.42:1`, `3.67:1`/`3.19:1`, and `3.10:1`/`3.82:1`). The Storybook preview (`620×440pt`, `crates/test/src/storybook/overlay.rs`) shares these exact tokens, adapts its simulated editor chrome, field, chips, hover highlight, and anchored `FixPanelView` across Light/Dark (`assert_theme_differs`, WCAG AA `4.5:1`) and `UiTypeScale` (`12pt`–`24pt`), and enforces zero non-underline buttons inside `id:overlay-target-field`.
- **Clipping & Overflow:** Underlines clip strictly to the target field's visible scroll frame, drop partial slivers narrower than `2.0pt` (`MIN_UNDERLINE_WIDTH`), and hide (along with any open popup whose span scrolls out of view) when all spans scroll out of view, restoring automatically on scroll-back without re-checking.

## Interactions

- **Click-through & focus preservation:** All typing, left-clicks, drags/text selection, and scroll events pass unmodified through the overlay to the target app without stealing focus or flashing selections, except when Right-click trigger mode consumes a right-click over an active underline or hotkey-activated mode intercepts its 7 navigation/action keys.
- **Target eligibility & filtering:**
  - Runs only in opted-in apps (and enabled web browser domains) on prose-capable editable fields.
  - Excludes disabled, read-only, secure/password (`AXSecureTextField`), search (`AXSearchField`), toolbar fields (`AXToolbar` ancestors), and small/non-prose controls (number/stepper fields, date/time/email/URL/short single-line form fields, custom selectors, dropdowns, and comboboxes). When focus enters any excluded field, active underlines clear immediately and the global hotkey is a no-op.
  - **Placeholder / hint text exclusion (web browsers & Electron):** Treats an input as empty—skipping checking, drawing zero underlines, and ignoring hotkey AI-rewrite triggers—whenever its text comes solely from placeholder or hint UI (e.g., `AXValue` matching `AXPlaceholderValue`, empty or newline-only `AXValue` with placeholder child nodes, or ARIA/DOM placeholder nodes such as `"Ask Gemini"` or `"Message #channel"`).
- **Hit-testing:** Expands each underline's unpadded span rect by `2.0pt` horizontal and `3.0pt` vertical slop (`HIT_PADDING_X` / `HIT_PADDING_Y`), clipped to the visible frame. Overlaps prefer exact containment, then nearest center, then lowest `span_index`.
- **Trigger modes (`fixPanelTriggerMode`):**
  - _Mouse over (default, `"hover"`):_ Global pointer-move and left-click observation without Input Monitoring or blocking clicks. Hovering or left-clicking an underline opens or switches `FixPanel`; moving off both the highlight and the panel auto-dismisses after `150ms` (`HOVER_DISMISS_GRACE`). `Esc`, `[×]`, outside click, apply, copy, and ignore also dismiss. Non-underline fallback panels stay open on pointer exit.
  - _Right click (`"right_click"`):_ Consumes right-clicks (`RightMouseDown` and paired `RightMouseUp`) strictly over active underlines so the editor caret stays put and no native context menu opens; misses pass through untouched. Hover and left-click do not trigger; the popup stays open on pointer exit until outside click, `Esc`, `[×]`, apply, copy, ignore, or target text/focus change.
  - Switching trigger modes updates monitors/taps cleanly and cancels any pending hover-dismiss timer.
- **Global hotkey — keyboard-driven correction mode:**
  - **Scope:** Active only when focus is inside an eligible opted-in active text field (and enabled browser domain); outside opted-in active fields the global hotkey does nothing (the standalone editor opens from the menu bar only).
  - **Target selection on hotkey press (in priority order):**
    1. Non-empty text selection → request an inline AI rewrite for the selected text and open `FixPanel` anchored to the selection (falling back to the visible field frame if span bounds are unavailable).
    2. No selection and active underlines exist → open `FixPanel` in hotkey-activated mode anchored to the first active visible underline in document order (lowest `start_utf16` / `span_index`).
    3. No selection and no active suggestions remain → request an inline AI rewrite for the entire editor field, or when the field text exceeds the active backend's length limit, the last paragraph (up to that limit) ending at the current cursor position, and open `FixPanel` with the rewrite variants (or Copy fallback if write-back is blocked or oversized). Live underlines always run locally via `harper-core` regardless of `aiBackend`; when `aiBackend` is unset (`None`), AI rewrites are unavailable and not shown (no AI rewrite request is dispatched), while local underlines, pointer popups, and hotkey underline navigation work normally ([0017](../../decisions/0017-harper-live-underlines-and-optional-ai-rewrites.md)). In-flight AI rewrite requests cancel immediately on text edit, focus loss, app switch, or `Esc`.
  - **Key bindings in hotkey-activated mode (intercepted without leaking into the target editor; released immediately on exit):**
    - `Esc`: closes the panel and exits hotkey-activated mode without recording soft-ignore.
    - `Up` / `Down`: selects the previous / next suggestion variant (wrapping across dictionary choices; bounded across multi-word and AI rewrite variants; no-op on single-suggestion or fallback payloads).
    - `Left` / `Right`: moves to the previous / next active underline in document order (wrapping across active underlines; no-op when only 1 active underline remains) and re-anchors `FixPanel` to that span.
    - `Enter`: accepts and applies the active suggestion (`fix_panel.apply`), advancing to the next active underline and closing when none remain (if write-back is blocked and switches to Fallback mode, keeps the Fallback panel open for review; in Fallback mode, `Enter` posts `fix_panel.copy` and closes).
    - `Del` (`Backspace` / forward `Delete`): soft-ignores the active suggestion (`fix_panel.ignore`, recording `5m`–`24h` soft-ignore backoff and hiding its underline), advancing to the next active underline and closing when none remain (no-op in Fallback mode).
  - Resolving the final underline via `Enter` or `Del` closes the panel cleanly without auto-triggering an AI rewrite (an AI rewrite runs only if the user presses the global hotkey again with no suggestions left). Outside click, user text edit, focus loss, or app switch also exit hotkey-activated mode.
- **Lifecycle, rich-text guards & degraded states:**
  - Underlines reposition immediately on window move, scroll, or resize (hiding an open popup if its span scrolls out of view and restoring on scroll-back) and clear immediately on text edit, focus loss, app switch, disabled browser domain, opt-out, or checking disabled.
  - **Rich-text guards:** Underlines skip protected inline mentions and embedded objects (`U+FFFC`). Blocked rich-draft edits (mention guard, embedded object, structure guard, marker/focus failure) open Fallback `FixPanel` anchored to the span; whole-draft `LargeRewrite` (`>30%`) clears underlines and opens Fallback `FixPanel` anchored to the visible field frame.
  - **Missing character bounds:** When an opted-in prose field exposes no usable character screen bounds, underlines stay hidden (with no floating field badge) and the host signals the menu bar to show an icon indicator and `"Highlights unavailable"` status message, clearing on focus change or once bounds resolve.
  - **Popup actions:** `fix_panel.apply` clears applied underlines (or falls back to Fallback `FixPanel` if blocked); `fix_panel.ignore` hides the span immediately with `5m`–`24h` soft-ignore backoff; `fix_panel.dismiss`, `Esc`, and outside click close the popup while keeping underlines visible without recording soft-ignore.
- **Storybook preview interactions:** Hovering or pressing `id:overlay-underline-<idx>` opens `id:overlay-popup-container` with `FixPanelView` anchored above or flipped below the span's clipped visible rect inside `id:overlay-field-scroll`, keeping it open on pointer leave so preview controls remain clickable. Scrolling hides the popup while the active span is outside the scroll viewport (restoring it on scroll-back), and switching overlay fixtures resets the scroll offset and measured span geometry. Apply logs `fix_panel.apply` and closes without setting dismissed; Close logs `fix_panel.dismiss`, updates status to `"Popup dismissed"`, and keeps underlines visible.
- **Capabilities:** The live overlay is pure AppKit and requires no NSH host capabilities. The anchored popup uses `fix_panel_capabilities()` (`fix_panel.apply`, `fix_panel.copy`, `fix_panel.dismiss`, `fix_panel.ignore`), mirrored in `crates/test/src/harness.rs` (`harness_capabilities()`) and `crates/test/nsh.json`.

## State Matrix

Every row has a matching kebab-case fixture in `crates/test/src/fixtures.rs` (defined in `crates/test/src/storybook/overlay.rs`, `620×440pt` preview viewport) and appears in `mise run storybook`.

| Fixture ID                    | State / Permutation          | Key Inputs                                                                                         | Expected Behavior / Visual                                                                                                                                                     |
| :---------------------------- | :--------------------------- | :------------------------------------------------------------------------------------------------- | :----------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `overlay-no-issues`           | Clean field                  | Plain `"Notes — Draft"`, 76pt field, no suggestions, popup closed                                  | Zero underlines, zero floating field badge or button; status reads `"No issues"`.                                                                                              |
| `overlay-single-underline`    | Single range underline       | Plain `"Notes — Draft"`, 76pt field, `"teh"` → `"the"`, popup closed                               | Coral-red `2pt` rounded bar below `"teh"`; status reads `"Hover or click an underline"`.                                                                                       |
| `overlay-multiple-underlines` | Multi-line mixed spans       | Plain `"Notes — Quarterly Update"`, 92pt field, `"recieve"`, insertion `"very"`, `"extra"`, closed | Wrapped 2-line draft shows coral-red spelling (`"recieve"`), blue grammar `6pt` insertion indicator (`"very"`), and green clarity/redundancy bar (`"extra"`).                  |
| `overlay-popup-replace`       | Popup open: Replace (above)  | Plain `"Notes — Draft"`, 76pt field, `"teh"` → `"the"`, `initial_popup: Open(0)`                   | `FixPanelView` opens `Above` the coral-red spelling bar (`8pt` gap, left-aligned to span); status reads `"Popup above span"`.                                                  |
| `overlay-popup-insert`        | Popup open: Insert (above)   | Plain `"Notes — Draft"`, 76pt field, `""` → `"very"` (`6pt` indicator), `initial_popup: Open(0)`   | `FixPanelView` opens `Above` the blue grammar `6pt` insertion indicator bar; status reads `"Popup above span"`.                                                                |
| `overlay-popup-delete`        | Popup open: Delete (above)   | Plain `"Notes — Draft"`, 76pt field, `"extra"` → `""`, `initial_popup: Open(0)`                    | `FixPanelView` opens `Above` the green clarity/redundancy underline bar; status reads `"Popup above span"`.                                                                    |
| `overlay-popup-flipped-below` | Popup flipped below top edge | Plain `"Slack — #engineering"`, 72pt field (`anchor_near_top: true`), `"teh"` → `"the"`, `Open(0)` | `FixPanelView` flips `Below` the underlined span (`8pt` gap, inverted bands, still inside the enclosing field bounds); status reads `"Popup flipped below span"`.              |
| `overlay-rich-draft`          | Rich draft & clipped scroll  | Rich `"Slack — #design-review"`, 92pt scrollable field, `@alice`, `overlay-spec.pdf`, 5 lines      | Underlines stay strictly inside clipped `scroll()` visible frame without touching mention or attachment chips; lines 4–5 scroll cleanly inside viewport.                       |
| `overlay-dismissed`           | Popup dismissed              | Plain `"Notes — Draft"`, 76pt field, `"teh"` → `"the"`, `initial_popup: Dismissed`                 | Popup is closed; underline bar remains visible; status reads `"Popup dismissed"`.                                                                                              |
| `overlay-placeholder-hint`    | Placeholder hint text only   | Browser/Electron prompt with placeholder hint (e.g., `"Ask Gemini"`), no user text                 | Treated as empty: zero underlines, zero floating badges, and no popup.                                                                                                         |
| `overlay-hotkey-keyboard`     | Hotkey keyboard navigation   | Multiple underlines with hotkey-activated `FixPanelView` open on first underline in document order | `FixPanelView` opens `Above` the first underline; `Left`/`Right` step underlines, `Up`/`Down` select variants, `Enter` applies/advances, `Del` ignores/advances, `Esc` closes. |
| `overlay-hotkey-ai-rewrite`   | Hotkey inline AI rewrite     | Selected text (or field / cursor-bounded last paragraph when no suggestions remain)                | Anchored `FixPanelView` opens in AI Rewrite mode with variants (`Up`/`Down` select variant, `Enter` applies or falls back to Copy if blocked, `Esc` closes).                   |

## Verification

- **Tier 1 (`mise run check`):**
  - [x] Pure token and geometry unit tests in `crates/ui/src/overlay.rs` verify `UNDERLINE_RGBA_HEX` channel parity, `OverlayRect` validation/union/intersection, and `position_popup_top_down` (default `Above`, flipped `Below`, margin clamping, span-vs-field anchoring).
  - [x] Host unit tests in `crates/app/src/ax/bounds.rs`, `crates/app/src/active_editor/overlay.rs`, `crates/app/src/active_editor/hit_test.rs`, `crates/app/src/active_editor/coordinator.rs`, `crates/app/src/active_editor/soft_ignore.rs`, `crates/app/src/windows/fix_panel.rs`, and `crates/app/src/prefs.rs` cover bounds resolution, `6pt` insertion expansion, `2pt` sliver clipping, soft-wrap splits, show/reposition/scroll-offscreen/clear lifecycle, hit-test padding and tie-breaking, `Hover` `150ms` grace vs `RightClick` event consumption, soft-ignore exponential backoff, and `last_anchor` fallback priority.
  - [x] All 9 `overlay-*` fixtures pass headless CoreText checks in `crates/test/tests/storybook.rs` (`assert_clean_layout`, `UNDERLINE_RGBA_HEX` paint check, zero non-underline buttons inside `id:overlay-target-field`, Light/Dark contrast and `assert_theme_differs`, `assert_labeled_controls`, interactive click → Apply / Close keeping underlines visible, `Above` / flipped-`Below` `8pt` span anchoring, and `UiTypeScale` `12pt`–`24pt` scaling).
  - [ ] Multi-category underline palette (`UnderlineCategory::{Spelling, Grammar, Clarity}`: coral-red `0xE640_38E0`, blue `0x2673_EBE0`, green `0x1C99_54E0`, `>= 3.0:1` WCAG AA non-text contrast on Light `#FFFFFF` and Dark `#1E1E1E`) implemented in `crates/ui/src/overlay.rs`, `crates/app/src/active_editor/overlay.rs`, and Storybook `overlay-*` fixtures.
  - [ ] Target eligibility and filtering unit tests cover small/non-prose exclusion (number/stepper fields, date/time/email/URL/short single-line form fields, custom selectors, dropdowns, comboboxes) and web browser / Electron placeholder/hint text exclusion (`AXPlaceholderValue`, empty-value placeholder children, ARIA/DOM placeholder nodes).
  - [ ] Missing-character-bounds degraded signal notifies the menu bar to display an icon indicator and `"Highlights unavailable"` status message, clearing on focus change or bounds recovery.
  - [ ] Global-hotkey keyboard correction mode unit and headless tests cover first-underline activation in document order, `Esc`/`Up`/`Down`/`Left`/`Right`/`Enter`/`Del` (`Backspace` / forward `Delete`) key handling, variant stepping and underline wrap-around, advance-and-close behavior, selection / full-field / cursor-bounded last-paragraph AI rewrite scope, ADR `0012` `None`-backend no-op, and no-op outside opted-in active fields.
  - [ ] New Storybook fixtures (`overlay-placeholder-hint`, `overlay-hotkey-keyboard`, `overlay-hotkey-ai-rewrite`) added to `crates/test/src/fixtures.rs` / `crates/test/src/storybook/overlay.rs` and verified by `crates/test/tests/storybook.rs`.
- **Tier 2 (`mise run visual-test -- --reporter json`):**
  - [x] Anchored `FixPanelView` rendering and `Above` / `Below` band inversion verified in `crates/test/visual/fix_panel.test.ts` (live transparent overlay `NSPanel` is AppKit-hosted and verified at Tier 3).
- **Storybook (`mise run storybook`):**
  - [ ] All 12 `overlay-*` fixtures visually reviewed across `Light` / `Dark` and `UiTypeScale` (`+/-`, `12pt`–`24pt`) before locking this spec.
- **Tier 3 (`mise run app-test` — milestone only):**
  - [x] Live smoke verification (`crates/build/src/app_test.rs`, `slacker-b87`) confirms `UnderlineOverlay` window level (`NSPopUpMenuWindowLevel - 1`), `ignoresMouseEvents = true`, onscreen `CGWindowList` visibility, click-through `leftMouseDown` delivery to the underlying `NSTextField`, and optional `underline-overlay.png` capture.
  - [ ] End-to-end live verification in opted-in apps (Notes, Slack, Safari/Chrome) covering click-through pass-through (typing, clicks, selection, scroll), hover (`150ms` grace), right-click (`CGEventTap` caret preservation), global-hotkey keyboard correction mode (key interception without editor leak, inline AI rewrite of selection / field / cursor-bounded last paragraph), small/non-prose and browser/Electron placeholder exclusion, missing-bounds menu bar indicator, wrapped multi-line underlines, scroll clip/restore, and multi-display/full-screen spaces.

## Related

- [design.md](../../design.md)
- [0006: Edit rich drafts with AX caret-keys, and show fallbacks in an NSH floating panel](../../decisions/0006-rich-draft-caret-keys-and-fix-panel.md)
- [0009: Open the editor window via global hotkey and use live active-editor integration](../../decisions/0009-editor-hotkey-and-live-active-editor.md)
- [0012: Default to 3-state AI backend selection and standardize on `claude` terminology](../../decisions/0012-three-state-ai-backend-selection.md)
- [0013: Add interactive Storybook, split `crates/test` layout, and gate Tier 3 `app-test` on an opt-in hook](../../decisions/0013-storybook-and-tier3-app-test-hook.md)
- [0014: Track per-view UI contracts in two-part specs with read-only `final` status](../../decisions/0014-ui-spec-contract-and-workflow.md)
- [0015: Use the global hotkey for keyboard-driven active-editor corrections and inline AI rewrites](../../decisions/0015-hotkey-keyboard-correction-workflow.md)
- [0017: Always use harper-core for live underlines and keep AI backends for on-demand rewrites](../../decisions/0017-harper-live-underlines-and-optional-ai-rewrites.md)
- [fix-panel.md](fix-panel.md)
- [slack-composer.md](../../findings/slack-composer.md)
