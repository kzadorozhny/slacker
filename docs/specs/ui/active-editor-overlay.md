# Active Editor Overlay (`crates/ui/src/overlay.rs`)

- **Beads:** `slacker-ekg`, `slacker-0zr`, `slacker-1eo`, `slacker-qrc`, `slacker-16s`, `slacker-9sf`, `slacker-b87`
- **Fixtures:** `crates/test/src/fixtures.rs` (`overlay-*`, defined in `crates/test/src/storybook/overlay.rs`)
- **Tier 1 Suite:** `crates/test/tests/storybook.rs` (plus unit tests in `crates/ui/src/overlay.rs`, `crates/test/src/storybook/overlay.rs`, `crates/app/src/active_editor/overlay.rs`, `crates/app/src/active_editor/hit_test.rs`, `crates/app/src/ax/bounds.rs`)
- **Tier 2 Suite:** N/A (live overlay is an AppKit `NSPanel` verified via Tier 3 `mise run app-test`; anchored popup Tier 2 rendering is covered by `crates/test/visual/fix_panel.test.ts`)
- **Status:**
  - [ ] `[OPEN]`

## Intent

> A transparent, click-through, non-activating underline overlay rendered directly over detected issues in opted-in external text fields—coral-red rounded bars for replacement/deletion spans and centered indicators for zero-length insertions—with zero floating field buttons or badges. Hover or right-click interactions open the anchored non-activating suggestion popup directly beside the underlined span without stealing focus or moving the editor caret.

## Stories

- As a user, I see minimal coral-red underline bars under replacement or deletion spans and compact centered indicators under zero-length insertions, with no floating field button or issue-count badge cluttering external text fields.
- As a user, typing, clicking, scrolling, and text selection pass straight through the overlay unmodified to the target app without stealing focus or flashing selections.
- As a user, underlines split cleanly across soft-wrapped lines, clip strictly inside the field's visible scroll frame, reposition live on window move/scroll/resize (restoring on scroll-back without re-checking), and clear immediately on text edits, focus loss, app switches, opt-out, or switching the AI backend to `None`.
- As a user in mouse-over trigger mode (default), hovering or left-clicking an underline opens the non-activating suggestion popup anchored directly above the span (or flipped below when space above is insufficient), and moving away from both the underline and popup dismisses it after a brief grace period.
- As a user in right-click trigger mode, right-clicking an underline opens the anchored popup without moving the editor caret or opening the target app's context menu, and the popup stays open on pointer exit until explicitly dismissed or acted upon.
- As a user typing in rich-text composers (such as Slack), underlines stay clear of inline mentions and embedded attachments, and blocked edits or large rewrites fall back cleanly to the non-activating popup anchored to the span (or the field's visible frame when no span rect exists).
- As a user working in apps that do not expose character screen bounds, the overlay degrades gracefully by hiding underlines rather than drawing misplaced bars or introducing a floating field badge.

## Open Questions

- [ ] `[TBD]` Missing character bounds: how to surface active-editor suggestions in apps that do not expose screen bounds for underlines without introducing a floating field badge (tracked in [design.md](../../design.md)).
- [ ] `[TBD]` Confirm during Storybook review whether deletion spans should keep the same coral-red range underline bar as replacements or adopt a distinct visual treatment.

---

## Layout & Appearance

- **Shared Visual Tokens & Pure Geometry (`crates/ui/src/overlay.rs`):**
  - Underline stroke: `UNDERLINE_HEIGHT = 2.0pt`, `UNDERLINE_CORNER_RADIUS = 1.0pt`, `UNDERLINE_RGBA = (0.90, 0.25, 0.22, 0.88)` / `UNDERLINE_RGBA_HEX = 0xE640_38E0`.
  - Span kinds (`UnderlineSpanKind`): `Range` for replacements and deletions; `Insertion` for zero-length insertion points. Raw insertion rects narrower than `INSERTION_INDICATOR_WIDTH = 6.0pt` expand to `6.0pt` centered on `x`; wider raw widths are preserved.
  - Popup spacing: `POPUP_ANCHOR_GAP = 8.0pt` between span and popup; `POPUP_SCREEN_MARGIN = 8.0pt` minimum inset from screen or viewport edges.
- **Live AppKit Overlay (`crates/app/src/active_editor/overlay.rs`, `crates/app/src/ax/bounds.rs`):**
  - Window (`UnderlinePanelWindow`): borderless `NSPanel` (`Borderless | NonactivatingPanel`), `canBecomeKeyWindow = false`, `canBecomeMainWindow = false`, unconstrained `constrainFrameRect:toScreen:` so AppKit never shifts coordinates across displays, `CanJoinAllSpaces | FullScreenAuxiliary`, `setHidesOnDeactivate(false)`, `setFloatingPanel(true)` followed by `setLevel(NSPopUpMenuWindowLevel - 1)` (above normal and full-screen windows, strictly beneath `FixPanel` at `NSPopUpMenuWindowLevel`), `setIgnoresMouseEvents(true)`, `setOpaque(false)`, `NSColor::clearColor()`, `setHasShadow(false)`, and `setAcceptsMouseMovedEvents(false)`.
  - View (`UnderlineView`): `isOpaque = false`, paints only rounded bars via `NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius` in panel-local coordinates (`to_panel_local_rect`). Renders zero floating buttons, issue-count badges, background cards, or hit-testable chrome.
  - Frame computation: `compute_underline_rect` aligns each `2.0pt` bar along the bottom edge of `screen_rect` clamped inside `visible_frame`. `compute_overlay_frame` sizes the panel to the tightest union of active `draw_rect`s intersected with `visible_frame`.
  - AX bounds resolution (`resolve_span_bounds`): uses `BoundsStrategy::TextMarkerFirst` (`AXBoundsForTextMarkerRange`, fallback `AXBoundsForRange`) for Electron apps, Chromium browsers, and WebKit browsers (`com.apple.Safari`, `com.apple.SafariTechnologyPreview`), and `BoundsStrategy::RangeFirst` (`AXBoundsForRange`, fallback `AXBoundsForTextMarkerRange`) for all other apps. Offset mapping uses `BoundsOffsetMode::SlackEditor` for Slack plain drafts (`com.tinyspeck.slackmacgap`) and `BoundsOffsetMode::Utf16` otherwise.
  - Soft-wrap splitting and clipping: splits spans taller than `first_char.height * 1.5` (`WRAP_HEIGHT_RATIO`) via bounded UTF-16 surrogate-safe binary search (`MAX_WRAP_SPLIT_DEPTH = 6`, `MAX_WRAP_PROBES = 64`, `MAX_WRAP_WALK_SPAN = 128` UTF-16 code units). Converts CoreGraphics rects to AppKit bottom-left coordinates, intersects with `visible_frame_appkit`, coalesces same-line rects when vertical overlap is at least `0.5 * min_height`, drops slivers narrower than `MIN_UNDERLINE_WIDTH = 2.0pt`, and degrades to `SpanBoundsResult::Unavailable` when bounds or visible frame are missing.
- **Popup Anchoring & Placement (`crates/ui/src/overlay.rs`, `crates/app/src/windows/fix_panel.rs`, `crates/app/src/active_editor/coordinator.rs`):**
  - Anchors to the interacted underline's unpadded `anchor_rect = screen_rect.union(draw_rect)`, never the enclosing edit control. Falls back to `visible_frame_appkit` (or `DEFAULT_ANCHOR` `510, 420, 420×40pt`) only when no span rect exists (such as whole-draft `LargeRewrite`); apply-time fallbacks prefer `last_anchor` over the enclosing field frame.
  - Screen selection (`select_screen_frame`): chooses the display containing `anchor.center()`, else the display with the largest intersection area, else the first available screen.
  - Placement (`position_panel` / `position_popup_top_down`): defaults to `Above` separated by `POPUP_ANCHOR_GAP = 8.0pt`, flips `Below` when space above is insufficient and either `Below` fits or `space_below > space_above`, left-aligns to `anchor.x`, and clamps both axes inside the screen/viewport inset by `POPUP_SCREEN_MARGIN = 8.0pt` (falling back to viewport origin when the viewport is smaller than the panel).
  - Forwards computed `Above` / `Below` placement into `FixPanelView` (`crates/ui/src/fix_panel.rs`) so its bands invert with clickable actions closest to the underlined word, and applies active-editor Light/Dark detection (`detect_editor_appearance`) to the fix panel window only.
- **Storybook Preview & Typography (`crates/test/src/storybook/overlay.rs`, `620×440pt` preview viewport):**
  - Root `id:overlay-preview-root` holds chrome bar `id:overlay-app-chrome` (height `max(scale.secondary() * 2.0, 32pt)`, app title `secondary()` `SEMIBOLD`, status `id:overlay-chrome-status` `meta()`) above canvas `id:overlay-canvas` (`12pt` vertical padding).
  - Simulated target field `id:overlay-target-field` (`background`, `8pt` radius, `1pt` `border`, height `round(visible_field_height * max(font_size / 16.0, 1.0))`, `overflow_hidden`) wraps `scroll()` `id:overlay-field-scroll` (`12pt` padding, `6pt` line gap).
  - Uses `UiTypeScale` (`crates/ui/src/typography.rs`, `16pt` default base, `12..=24pt` range): plain and underlined text runs render at `body()` (`line_height = ceil(body() * 1.25)`); inline rich-draft mention (`id:overlay-mention`) and attachment (`id:overlay-attachment`) chips render at `secondary()` (`MEDIUM`).
  - Interactive underline buttons `id:overlay-underline-<span_index>` (`role:button[Issue: ...]`) wrap the text run (or `6pt` insertion spacer) above the `2pt` rounded bar `id:overlay-underline-bar-<span_index>` (`UNDERLINE_RGBA_HEX`). Zero non-underline buttons appear inside `id:overlay-target-field`.
  - Floating popup wrapper `id:overlay-popup-container` (`role:group[Anchored suggestion popup]`, `absolute`, `z_index(10)`) measures span layout bounds (falling back to `estimated_span_anchor`), computes coordinates via `position_popup_top_down`, and renders `render_fix_panel_with_placement` scaled by `font_size` inside `id:overlay-canvas`.
- **Appearance (`Light` / `Dark`):** Constant coral-red `UNDERLINE_RGBA` (`0xE640_38E0`) paints transparently over both light and dark external editors with no background card. The Storybook preview adapts chrome, field, chips, hover/active underline highlight (`accent`), and anchored `FixPanelView` across Light and Dark (`assert_theme_differs`, `WCAG_AA_NORMAL` `4.5:1` contrast).
- **Overflow:** Live underlines clip to `visible_frame_appkit`, drop slivers `< 2.0pt`, and hide when every span scrolls offscreen while preserving snapshot metadata so scrolling back restores them without re-checking. The Storybook preview clips long drafts inside `id:overlay-field-scroll` (`scroll()`) and clamps `id:overlay-popup-container` strictly inside `id:overlay-canvas`.

## Interactions

- **Hit-testing (`crates/app/src/active_editor/hit_test.rs`):** Expands unpadded `anchor_rect = screen_rect.union(draw_rect)` by `HIT_PADDING_X = 2.0pt` and `HIT_PADDING_Y = 3.0pt`, clipped to `visible_frame`. Tie-breaking prefers exact containment inside the unpadded `anchor_rect`, then nearest center, then lowest `span_index`; non-finite coordinates never hit. `HitTestState` emits `HoverChanged` only when `(field_id, span_index)` changes.
- **Trigger Mode — Show on mouse over (`FixPanelTriggerMode::Hover`, default, `"hover"` under `fixPanelTriggerMode`):** Installs `NSEvent` global `MouseMoved` and `LeftMouseDown` monitors only while underlines are visible (no Input Monitoring permission; clicks pass through unmodified with `consume_event = false`). Hovering or left-clicking an underline opens or switches `FixPanel` and cancels any pending hover-dismiss timer. Leaving both the highlight and the panel schedules a `150ms` (`HOVER_DISMISS_GRACE`) auto-dismiss timer; re-entering either cancels it. Non-underline fallback panels (`FallbackOpen`) stay open on pointer exit.
- **Trigger Mode — Show on right click (`FixPanelTriggerMode::RightClick`, `"Show on right click (does not move editor cursor)"`, `"right_click"`):** Installs a CoreGraphics `SessionEventTap` (`HeadInsertEventTap`, `Default` options, `RightMouseDown | RightMouseUp`; falls back to a passive global `NSEvent` `RightMouseDown` monitor if tap creation fails) while underlines are visible. Right-clicking an active underline converts CoreGraphics top-left coordinates to AppKit (`primary_height - y`), consumes both `RightMouseDown` and its matching `RightMouseUp` (`consume_event = true`) so the editor caret does not move and no native context menu opens, and dispatches `ShowSuggestion` asynchronously on the main queue. Right-clicks outside active underlines pass straight through. Hover and left-click are no-ops in this mode; the popup stays open on pointer exit and dismisses on outside click, `Escape`, `[×]`, apply, copy, ignore, or target text/focus change. The tap auto-reenables on `TapDisabledByTimeout` or `TapDisabledByUserInput` and tears down on hide or drop.
- **Overlay lifecycle & host actions (`crates/app/src/active_editor/coordinator.rs`, `crates/app/src/active_editor/overlay.rs`):**
  - Debounced checking (`750ms`, `DEFAULT_DEBOUNCE`) runs only in opted-in apps on valid editable targets; stale snapshots for another field or diverged draft text are ignored.
  - When `AxFieldEvent::MovedOrResized` fires, underlines reposition immediately (`OverlayAction::NoChange` when geometry is unchanged).
  - Target text change, focus loss, app switch, app opt-out, switching the AI backend to `None`, or `SpanBoundsResult::Unavailable` clears underlines immediately, removes monitors/taps, and dismisses target-bound popups.
  - When `fix_panel.apply` succeeds or leaves text unchanged, active underlines clear and the coordinator re-polls; when blocked or failing guardrails, the host opens Fallback `FixPanel` anchored to `last_anchor` (or the field visible frame).
  - When `fix_panel.ignore` fires, `SoftIgnoreTracker` records an ephemeral exponential backoff cooldown (`5m` base doubling up to `24h` cap, decaying by 1 step after a full quiet cooldown period), removes the span immediately from the active snapshot, and re-renders remaining underlines (or clears the overlay if empty).
  - When `fix_panel.dismiss`, `Escape`, or outside click closes the popup, active underlines remain visible and no soft-ignore signal is recorded.
  - When a `LargeRewrite` (`>30%` edit distance) arrives, underlines clear and Fallback `FixPanel` opens anchored to the field's visible frame.
- **Storybook preview interactions (`crates/test/src/storybook/overlay.rs`):** Hovering or pressing `id:overlay-underline-<idx>` opens `id:overlay-popup-container` with `FixPanelView` anchored above or flipped below the span. Leaving the underline (`on_mouse_leave`) keeps `active_span` open so users can click popup controls inside the preview. Pressing Apply logs `fix_panel.apply` and closes the popup without setting dismissed; pressing Close logs `fix_panel.dismiss`, closes the popup, updates `id:overlay-chrome-status` to `"Popup dismissed"`, and leaves all underlines visible.
- **Capabilities:** The live overlay is pure AppKit and requires no NSH host capabilities. The anchored popup uses `fix_panel_capabilities()` (`fix_panel.apply`, `fix_panel.copy`, `fix_panel.dismiss`, `fix_panel.ignore`), mirrored in `crates/test/src/harness.rs` (`harness_capabilities()`) and `crates/test/nsh.json`.

## State Matrix

Every row has a matching kebab-case fixture in `crates/test/src/fixtures.rs` (defined in `crates/test/src/storybook/overlay.rs`, `620×440pt` preview viewport) and appears in `mise run storybook`.

| Fixture ID                    | State / Permutation          | Key Inputs                                                                                         | Expected Behavior / Visual                                                                                                                               |
| :---------------------------- | :--------------------------- | :------------------------------------------------------------------------------------------------- | :------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `overlay-no-issues`           | Clean field                  | Plain `"Notes — Draft"`, 76pt field, no suggestions, popup closed                                  | Zero underlines, zero floating field badge or button; status reads `"No issues"`.                                                                        |
| `overlay-single-underline`    | Single range underline       | Plain `"Notes — Draft"`, 76pt field, `"teh"` → `"the"`, popup closed                               | Coral-red `2pt` rounded bar below `"teh"`; status reads `"Hover or click an underline"`.                                                                 |
| `overlay-multiple-underlines` | Multi-line mixed spans       | Plain `"Notes — Quarterly Update"`, 92pt field, `"recieve"`, insertion `"very"`, `"extra"`, closed | Wrapped 2-line draft shows replacement, `6pt` insertion indicator, and deletion underlines; clicking each opens its popup.                               |
| `overlay-popup-replace`       | Popup open: Replace (above)  | Plain `"Notes — Draft"`, 76pt field, `"teh"` → `"the"`, `initial_popup: Open(0)`                   | `FixPanelView` opens `Above` the span (`8pt` gap, left-aligned to span); status reads `"Popup above span"`.                                              |
| `overlay-popup-insert`        | Popup open: Insert (above)   | Plain `"Notes — Draft"`, 76pt field, `""` → `"very"` (`6pt` indicator), `initial_popup: Open(0)`   | `FixPanelView` opens `Above` the synthetic `6pt` insertion indicator bar; status reads `"Popup above span"`.                                             |
| `overlay-popup-delete`        | Popup open: Delete (above)   | Plain `"Notes — Draft"`, 76pt field, `"extra"` → `""`, `initial_popup: Open(0)`                    | `FixPanelView` opens `Above` the deletion underline bar; status reads `"Popup above span"`.                                                              |
| `overlay-popup-flipped-below` | Popup flipped below top edge | Plain `"Slack — #engineering"`, 72pt field (`anchor_near_top: true`), `"teh"` → `"the"`, `Open(0)` | `FixPanelView` flips `Below` the underlined span (`8pt` gap, inverted bands, still inside the enclosing field bounds); `"Popup flipped below span"`.     |
| `overlay-rich-draft`          | Rich draft & clipped scroll  | Rich `"Slack — #design-review"`, 92pt scrollable field, `@alice`, `overlay-spec.pdf`, 5 lines      | Underlines stay strictly inside clipped `scroll()` visible frame without touching mention or attachment chips; lines 4–5 scroll cleanly inside viewport. |
| `overlay-dismissed`           | Popup dismissed              | Plain `"Notes — Draft"`, 76pt field, `"teh"` → `"the"`, `initial_popup: Dismissed`                 | Popup is closed; underline bar remains visible; status reads `"Popup dismissed"`.                                                                        |

## Verification

- **Tier 1 (`mise run check`):**
  - [x] Pure token and geometry unit tests in `crates/ui/src/overlay.rs` verify `UNDERLINE_RGBA_HEX` channel parity, `OverlayRect` validation/union/intersection, and `position_popup_top_down` (default `Above`, flipped `Below`, margin clamping, span-vs-field anchoring).
  - [x] Host unit tests in `crates/app/src/ax/bounds.rs`, `crates/app/src/active_editor/overlay.rs`, `crates/app/src/active_editor/hit_test.rs`, `crates/app/src/active_editor/coordinator.rs`, `crates/app/src/active_editor/soft_ignore.rs`, `crates/app/src/windows/fix_panel.rs`, and `crates/app/src/prefs.rs` cover bounds strategies, `6pt` insertion expansion, `2pt` sliver clipping, soft-wrap splits, show/reposition/scroll-offscreen/clear lifecycle, hit-test padding and tie-breaking, `Hover` `150ms` grace vs `RightClick` event consumption, soft-ignore exponential backoff, and `last_anchor` fallback priority.
  - [x] All 9 `overlay-*` fixtures pass headless CoreText checks in `crates/test/tests/storybook.rs` (`assert_clean_layout`, `UNDERLINE_RGBA_HEX` paint check, zero non-underline buttons inside `id:overlay-target-field`, Light/Dark contrast and `assert_theme_differs`, `assert_labeled_controls`, interactive click → Apply / Close keeping underlines visible, `Above` / flipped-`Below` `8pt` span anchoring, and `UiTypeScale` `12pt`–`24pt` scaling).
- **Tier 2 (`mise run visual-test -- --reporter json`):**
  - [x] Anchored `FixPanelView` rendering and `Above` / `Below` band inversion verified in `crates/test/visual/fix_panel.test.ts` (live transparent overlay `NSPanel` is AppKit-hosted and verified at Tier 3).
- **Storybook (`mise run storybook`):**
  - [ ] All 9 `overlay-*` fixtures visually reviewed across `Light` / `Dark` and `UiTypeScale` (`+/-`, `12pt`–`24pt`) before locking this spec.
- **Tier 3 (`mise run app-test` — milestone only):**
  - [x] Live smoke verification (`crates/build/src/app_test.rs`, `slacker-b87`) confirms `UnderlineOverlay` window level (`NSPopUpMenuWindowLevel - 1`), `ignoresMouseEvents = true`, onscreen `CGWindowList` visibility, click-through `leftMouseDown` delivery to the underlying `NSTextField`, and optional `underline-overlay.png` capture.
  - [ ] End-to-end live verification in opted-in apps (Notes, Slack, Safari/Chrome) covering hover (`150ms` grace) and right-click (`CGEventTap` caret preservation) triggers, wrapped multi-line underlines, scroll clip/restore, and multi-display/full-screen spaces.

## Related

- [design.md](../../design.md)
- [0006: Edit rich drafts with AX caret-keys, and show fallbacks in an NSH floating panel](../../decisions/0006-rich-draft-caret-keys-and-fix-panel.md)
- [0009: Open the editor window via global hotkey and use live active-editor integration](../../decisions/0009-editor-hotkey-and-live-active-editor.md)
- [0012: Default to 3-state AI backend selection and standardize on `claude` terminology](../../decisions/0012-three-state-ai-backend-selection.md)
- [0013: Add interactive Storybook, split `crates/test` layout, and gate Tier 3 `app-test` on an opt-in hook](../../decisions/0013-storybook-and-tier3-app-test-hook.md)
- [0014: Track per-view UI contracts in two-part specs with read-only `final` status](../../decisions/0014-ui-spec-contract-and-workflow.md)
- [slack-composer.md](../../findings/slack-composer.md)
