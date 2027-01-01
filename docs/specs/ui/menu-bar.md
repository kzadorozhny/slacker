# Menu Bar (`crates/ui/src/menu.rs`)

- **Beads:** `slacker-2tj`, `slacker-fgz`, `slacker-mbu`, `slacker-3gj`, `slacker-b87`, `slacker-1vz`
- **Fixtures:** `crates/test/src/fixtures.rs` (`menu-bar-*`, preview rendered by `crates/test/src/storybook/menu_bar.rs`)
- **Tier 1 Suite:** `crates/test/tests/storybook.rs` (plus unit tests in `crates/ui/src/menu.rs`, `crates/app/src/menu.rs`, `crates/app/src/pasteboard.rs`, and `crates/test/src/storybook/menu_bar.rs`)
- **Tier 2 Suite:** N/A (live status item and dropdown menu are native AppKit controls verified via Tier 3 `mise run app-test`; Storybook previews are covered by `crates/test/tests/storybook.rs`)
- **Status:**
  - [x] `[OPEN]`

## Intent

> A lightweight, native macOS menu bar presence—a monochrome template status icon with three persistent states (normal, highlights unavailable, and needs attention) plus a brief copy-confirmation flash, paired with a compact native dropdown menu rebuilt on open—that surfaces live readiness and failure status without cluttering the menu bar with full settings controls. It gives quick opt-in toggles for the frontmost app and active browser domain alongside direct access to `Manage Apps…`, Settings, and Quit.

## Stories

- As a user, I see a monochrome template status icon in the macOS menu bar that adapts automatically to light and dark menu bars, switching from its normal state to a needs-attention indicator whenever user action is required (such as missing Accessibility permission, or a selected AI backend that is unconfigured or unavailable), with a resting tooltip of `"Slacker"` across persistent states and a VoiceOver label identifying Slacker.
- As a user in an opted-in prose field whose app does not expose character screen bounds, the menu bar icon switches to a persistent highlights-unavailable indicator and the menu's top status line reads `"Highlights unavailable"`, clearing automatically when bounds resolve or focus leaves the field.
- As a user opening the menu, Slacker re-checks macOS Accessibility trust and active backend availability live without showing an unsolicited system prompt, and displays the current status at the top of the menu (`Ready`, `Highlights unavailable`, `Accessibility permission needed`, or—only when an AI provider is actively selected and unconfigured or unavailable—`Claude not configured` or `Apple Intelligence unavailable`, with `Accessibility permission needed` > selected backend notice > `Highlights unavailable` > `Ready`). When AI is `None` (disabled), Slacker acts as a local-only checker and shows normal `Ready` (with no AI-disabled or backend-issue indication).
- As a user seeing an actionable status line at the top of the menu, I can click it directly to remediate the issue—opening macOS Privacy & Security → Accessibility for missing trust, or opening Settings → `Model / Backend` for active backend notices (`Claude not configured` or `Apple Intelligence unavailable`)—without a backend switcher cluttering the menu bar.
- As a user, under a non-clickable `Checking` section header, I can quickly opt the current frontmost app in or out via a bare checkmarked `<App>` menu item (omitting Slacker itself and showing a disabled `"No active app"` placeholder when no external app is frontmost), persisted immediately and synced with Settings → `Apps & Permissions`.
- As a user in an opted-in supported web browser (such as Safari or Chromium-based browsers), Slacker reads the active tab's host strictly via Accessibility (with no Automation/AppleScript permission): on a readable website host, I see a bare checkmarked `<host>` toggle directly beneath the frontmost browser item inside the `Checking` section to exclude (or re-enable) the active exact hostname across all opted-in browsers without disabling the browser; on known non-host pages (`about:`, `chrome://`, `file://`, etc.) the host item is shown disabled, and it is hidden while the browser itself is disabled or no URL is readable, with the excluded-domains list synced with Settings → `Apps & Permissions`.
- As a user, I can click `Manage Apps…` at the bottom of the `Checking` section to open Settings directly to the `Apps & Permissions` pane to inspect and manage all running apps, previously opted-in apps, and excluded website hostnames.
- As a user, I can open Settings via `Settings…` (`⌘,`) or exit cleanly via `Quit Slacker` (`⌘Q`).

## Open Questions

- None.

---

## Layout & Appearance

- **Status Bar Item (`NSStatusItem`, `NSVariableStatusItemLength`):** Monochrome template SF Symbol (`is_template: true`) adapting automatically to Light and Dark menu bars, with resting tooltip `"Slacker"` across all persistent states. Three persistent icon appearances map from the 5 `AppState` variants, plus one temporary copy-confirmation flash:
  - **Normal (`DEFAULT_ICON`):** `text.badge.checkmark`, fallback title `"S"`, VoiceOver `"Slacker"` — `AppState::Ready`.
  - **Highlights unavailable (`HIGHLIGHTS_UNAVAILABLE_ICON`):** `text.badge.xmark`, fallback title `"!"`, VoiceOver `"Slacker — highlights unavailable"` — `AppState::HighlightsUnavailable`.
  - **Needs attention (`NEEDS_ATTENTION_ICON`):** `exclamationmark.triangle`, fallback title `"!"`, VoiceOver `"Slacker — attention needed"` — `AppState::AccessibilityNeeded`, `AppState::ClaudeNotConfigured`, `AppState::AppleIntelligenceUnavailable`.
  - **Temporary flash (`FlashStyle::Copied`):** `doc.on.clipboard.fill`, fallback title `"C"`, VoiceOver `"Slacker — copied to clipboard"`, duration `1200ms` (`DEFAULT_FLASH_DURATION`).
- **Native Dropdown Menu (`NSMenu`, `setAutoenablesItems(false)`):** Compact flat native menu (zero submenus) rebuilt on `menuWillOpen:` in 4 separator-delimited groups:
  1. **Status group:** Status line (`Ready`, `Highlights unavailable`, `Accessibility permission needed`, `Claude not configured`, or `Apple Intelligence unavailable`) plus an optional disabled `Last failure: <label>` line directly beneath.
  2. **Checking group:** Non-clickable native `Checking` section header (`NSMenuItem::sectionHeaderWithTitle`) → bare checkmarked frontmost `<App>` toggle (omitting Slacker itself; disabled `"No active app"` placeholder when no external app is frontmost) → optional active browser host row directly beneath opted-in supported browsers (bare checkmarked exact `<host>` toggle for readable hosts; disabled row on known non-host pages such as `about:`, `chrome://`, and `file://`; hidden for non-browsers, disabled browsers, or unreadable URLs) → `Manage Apps…`.
  3. **Settings group:** `Settings…` (`⌘,`).
  4. **Quit group:** `Quit Slacker` (`⌘Q`).
- **Storybook Preview (`crates/test/src/storybook/menu_bar.rs`):** Root `id:menu-bar-preview-root` containing a simulated macOS menu bar strip `id:menu-bar-strip` (`28pt` tall, `role:status`) with `id:menu-bar-status-item` (active dropdown chip) or `id:menu-bar-strip-icon` (strip icon grid chips). The status-strip icon grid renders at `760×340pt`; open dropdown scenes render inside `420×340pt`–`420×368pt` viewports with a `268pt`-wide simulated dropdown card `id:menu-bar-dropdown` exposing stable `test_id`s: `id:menu-bar-state-line`, `id:menu-bar-last-failure`, `id:menu-bar-checking-header`, `id:menu-bar-frontmost-toggle`, `id:menu-bar-host-toggle`, `id:menu-bar-manage-apps`, `id:menu-bar-settings`, and `id:menu-bar-quit`.
- **Typography & Appearance (`Light` / `Dark`):** Uses `UiTypeScale` (`crates/ui/src/typography.rs`, `16pt` default base, `12..=24pt` range) and semantic Light/Dark tokens (`popover` / `popover_foreground`, `card` / `card_foreground`, `muted_foreground`, `secondary` / `secondary_foreground`, `border`) meeting `assert_theme_differs` and `WCAG_AA_NORMAL` (`4.5:1`).
- **Overflow:** Native `NSMenu` handles long titles natively; the Storybook dropdown card constrains to `268pt` with `overflow_hidden` and single-line `.truncate()` ellipsis on long app names, hostnames, and failure lines.

## Interactions

- **`menuWillOpen:` live re-check:**
  - Checks Accessibility trust via `AXIsProcessTrusted` without prompting.
  - Checks the selected AI provider's availability (`~/.claude/settings.json` for `Claude`, live `apple::is_available()` for `Apple Intelligence`; skipped when AI is `None`).
  - Queries the frontmost external app via `NSWorkspace` (omitting Slacker itself) and reads the active browser host strictly via Accessibility (no Automation/AppleScript permission).
  - Resolves effective state precedence as `AccessibilityNeeded` > selected backend notice (`ClaudeNotConfigured` / `AppleIntelligenceUnavailable`) > `HighlightsUnavailable` > `Ready`. When AI is `None`, Slacker operates as a local-only checker showing normal `Ready` with zero AI-disabled or backend-issue indicators ([0016](../../decisions/0016-omit-ai-disabled-status-indicator.md)).
  - Updates the resting status-bar icon via `StatusIconFlash::set_default_icon`.
- **Clickable status lines:**
  - `Accessibility permission needed` opens macOS System Settings → Privacy & Security → Accessibility.
  - `Claude not configured` and `Apple Intelligence unavailable` open the single-instance Settings window directly on `SettingsSection::ModelBackend` (`SettingsWindow::show_section`).
  - `Ready`, `Highlights unavailable`, and `Last failure: <label>` are non-clickable.
- **`Checking` group actions:**
  - Bare `<App>` toggles the app's bundle ID in `enabledBundleIds` (`AppPrefs`, `NSUserDefaults`), synced live with Settings → `Apps & Permissions` and active-editor checking.
  - Bare `<host>` toggles the normalized exact hostname (lowercased, optional leading `www.` stripped) in global `excludedBrowserHosts` (`NSUserDefaults`), shared across all opted-in browsers and synced live with Settings → `Apps & Permissions` and active-editor checking (clearing underlines immediately when a host is excluded).
  - `Manage Apps…` opens or focuses the Settings window directly on `SettingsSection::AppsAndPermissions` (`SettingsWindow::show_section`).
- **Footer actions:** `Settings…` (`⌘,`) opens or focuses Settings; `Quit Slacker` (`⌘Q`) calls `NSApplication::terminate`.
- **`StatusIconFlash`:** Flashes `FlashStyle::Copied` (`1200ms`) on explicit Copy actions via the main dispatch queue with generation-guarded overlap cancellation, deferred resting-icon revert when persistent state changes mid-flash, and clean cancellation plus `removeStatusItem` on `Drop`.
- **Capabilities:** Pure AppKit live host (no NSH host capabilities); display-only NSH Storybook preview (no extra capabilities).

## State Matrix

Every row has a matching kebab-case fixture in `crates/test/src/fixtures.rs` (rendered by `crates/test/src/storybook/menu_bar.rs`) and appears in `mise run storybook`.

| Fixture ID                                         | State / Permutation             | Key Inputs                                                                                      | Expected Behavior / Visual                                                                                                                                                                             |
| :------------------------------------------------- | :------------------------------ | :---------------------------------------------------------------------------------------------- | :----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `menu-bar-status-strip`                            | All status icon states & flash  | 5 `AppState` variants (3 persistent template icons) + `FlashStyle::Copied` (`760×340pt`)        | Menu bar strip and grid show `text.badge.checkmark` (`Ready`), `text.badge.xmark` (`Highlights unavailable`), `exclamationmark.triangle` (3 attention states), and `doc.on.clipboard.fill` (`Copied`). |
| `menu-bar-dropdown-ready`                          | Ready, enabled non-browser app  | Trusted, `Ready`, no failure, frontmost `Slack` (enabled) (`420×340pt`)                         | Normal icon, `"Ready"` non-clickable status line, `Checking` header, checked `Slack`, no host row, `Manage Apps…`, `Settings…` (`⌘,`), `Quit Slacker` (`⌘Q`).                                          |
| `menu-bar-dropdown-browser-enabled`                | Opted-in browser, readable host | Trusted, `Ready`, frontmost `Google Chrome` (enabled), active host `github.com` (not excluded)  | Checked `Google Chrome` with checked `github.com` toggle directly beneath inside `Checking`, followed by `Manage Apps…`.                                                                               |
| `menu-bar-dropdown-browser-host-excluded`          | Opted-in browser, excluded host | Trusted, `Ready`, frontmost `Safari` (enabled), active host `docs.example.com` (excluded)       | Checked `Safari` with unchecked `docs.example.com` toggle directly beneath so the user can re-enable the exact host without disabling Safari.                                                          |
| `menu-bar-dropdown-browser-non-host`               | Opted-in browser, non-host page | Trusted, `Ready`, frontmost `Google Chrome` (enabled), URL `chrome://settings` (non-host page)  | Checked `Google Chrome` with a disabled non-host row directly beneath; `Manage Apps…` stays enabled below.                                                                                             |
| `menu-bar-dropdown-browser-disabled`               | Browser opted out               | Trusted, `Ready`, frontmost `Google Chrome` (disabled), active URL readable                     | Unchecked `Google Chrome` with no host row beneath (host row is hidden while the browser is disabled).                                                                                                 |
| `menu-bar-dropdown-no-active-app`                  | No external frontmost app       | Trusted, `Ready`, no external frontmost app (or Slacker frontmost)                              | Disabled `"No active app"` placeholder beneath `Checking` header with no host row; `Manage Apps…`, `Settings…`, and `Quit Slacker` remain enabled.                                                     |
| `menu-bar-dropdown-highlights-unavailable`         | Missing character screen bounds | Trusted, `HighlightsUnavailable`, frontmost opted-in app                                        | Highlights-unavailable icon (`text.badge.xmark`), non-clickable `"Highlights unavailable"` status line, normal `Checking` group below.                                                                 |
| `menu-bar-dropdown-accessibility`                  | Missing Accessibility trust     | Untrusted (`AccessibilityNeeded`), `Last failure: permission revoked` (`420×368pt`)             | Needs-attention icon (`exclamationmark.triangle`), clickable `"Accessibility permission needed"` line, disabled failure line directly beneath.                                                         |
| `menu-bar-dropdown-claude-unconfigured`            | Claude selected, unconfigured   | Trusted, AI `Claude`, `ClaudeNotConfigured`, optional `Last failure:` line (`420×368pt`)        | Needs-attention icon (`exclamationmark.triangle`), clickable `"Claude not configured"` line opening `SettingsSection::ModelBackend`, disabled failure line directly beneath.                           |
| `menu-bar-dropdown-apple-intelligence-unavailable` | Apple Intelligence unavailable  | Trusted, AI `Apple Intelligence`, `AppleIntelligenceUnavailable`, optional `Last failure:` line | Needs-attention icon (`exclamationmark.triangle`), clickable `"Apple Intelligence unavailable"` line opening `SettingsSection::ModelBackend`, disabled failure line directly beneath.                  |

## Verification

- **Tier 1 (`mise run check`):**
  - [x] Baseline unit tests in `crates/ui/src/menu.rs` verify `AppState::HighlightsUnavailable` label and `HIGHLIGHTS_UNAVAILABLE_ICON` template metadata, `DEFAULT_ICON` template metadata, `AppEnabled` toggling, `TrustStatus` precedence, `format_last_failure` trimming, and `build_frontmost_toggle` own-bundle exclusion.
  - [x] Baseline unit tests in `crates/app/src/menu.rs` verify `MenuHooks` debug tracking, `MenuController` highlights-unavailable and Accessibility trust precedence, and `state_item_opens_accessibility_settings` clickability for `AppState::AccessibilityNeeded`.
  - [x] Baseline unit tests in `crates/app/src/pasteboard.rs` verify `copy_text_to`, `DEFAULT_FLASH_DURATION` (`1200ms`), `FlashStateMachine` timer/early-wakeup rescheduling, generation-guarded overlap cancellation, zero/overflow/cancel handling, and deferred `set_default_icon` during an active flash.
  - [x] Baseline headless CoreText tests in `crates/test/tests/storybook.rs` (`storybook_menu_bar_fixtures_render_in_light_and_dark_with_contrast_and_a11y`, `storybook_menu_bar_failure_and_submenu_states_render_cleanly`) verify existing menu bar fixtures pass `assert_clean_layout`, `WCAG_AA_NORMAL` contrast, `assert_theme_differs`, and `assert_labeled_controls`.
  - [ ] `crates/ui/src/menu.rs` covers the 5 `AppState` variants (`Ready`, `HighlightsUnavailable`, `AccessibilityNeeded`, `ClaudeNotConfigured`, `AppleIntelligenceUnavailable`), `NEEDS_ATTENTION_ICON` (`exclamationmark.triangle`, `"!"`, `"Slacker — attention needed"`, `is_template: true`), single `FlashStyle::Copied` flash style, bare `<App>` / `"No active app"` frontmost row, active browser host row states (enabled/excluded/non-host/hidden), flat `MenuSnapshot` with zero submenu entries, precedence (`AccessibilityNeeded` > selected backend notice > `HighlightsUnavailable` > `Ready`), and local-only `Ready` with AI `None` ([0016](../../decisions/0016-omit-ai-disabled-status-indicator.md)).
  - [ ] `crates/app/src/prefs.rs` persists global `excludedBrowserHosts` in `NSUserDefaults` with exact-host normalization (lowercased, optional leading `www.` stripped) and unit tests covering deduplication, persistence, reload, and matching.
  - [ ] `crates/app/src/menu.rs` implements live `menuWillOpen:` AI provider checks (`~/.claude/settings.json` for `Claude`, `apple::is_available()` for `Apple Intelligence`, skipped when AI is `None`), flat 4-group `NSMenu` with `NSMenuItem::sectionHeaderWithTitle` `"Checking"`, bare `<App>` and AX-only `<host>` toggles (with disabled non-host row and hidden state for non-browsers, disabled browsers, or unreadable URLs), `Manage Apps…` opening `SettingsSection::AppsAndPermissions`, clickable `Claude not configured` / `Apple Intelligence unavailable` opening `SettingsSection::ModelBackend`, resting `"Slacker"` tooltip across all persistent states, and live sync with Settings and active-editor checking (clearing underlines immediately when a host is excluded).
  - [ ] `crates/app/src/pasteboard.rs` preserves the resting `"Slacker"` tooltip across all persistent icon states (setting `"Slacker — copied to clipboard"` only during `FlashStyle::Copied`) and aligns unit tests to the single flash style.
  - [ ] `crates/test/src/storybook/menu_bar.rs` and `crates/test/src/fixtures.rs` implement the 11 `menu-bar-*` fixtures (`760×340pt` strip, `420×340pt`–`420×368pt` dropdowns, `268pt` card), stable `test_id`s (`id:menu-bar-checking-header`, `id:menu-bar-host-toggle`, `id:menu-bar-manage-apps`, `id:menu-bar-settings`, `id:menu-bar-quit`), `UiTypeScale` (`16pt` default base, `12..=24pt`), and `overflow_hidden` with single-line `.truncate()` ellipsis on long app names, hostnames, and failure lines.
  - [ ] `crates/test/tests/storybook.rs` verifies all 11 `menu-bar-*` fixtures across `Light` / `Dark` (`assert_clean_layout`, `WCAG_AA_NORMAL` contrast, `assert_theme_differs`, `assert_labeled_controls`), `UiTypeScale` (`12pt`–`24pt`), overflow single-line truncation, flat menu structure (zero submenus), and exact status/host permutations.
- **Tier 2:** N/A (live status item and dropdown menu are native AppKit controls verified via Tier 3 `mise run app-test`; Storybook previews are covered by Tier 1 `crates/test/tests/storybook.rs`).
- **Storybook (`mise run storybook`):**
  - [ ] All 11 `menu-bar-*` fixtures visually reviewed across `Light` / `Dark` and `UiTypeScale` (`+/-`, `12pt`–`24pt`) before locking this spec.
- **Tier 3 (`mise run app-test` — milestone only):**
  - [x] Baseline live `NSStatusItem` presence (`crates/build/src/app_test.rs`, `slacker-b87`) confirms `status_item_count > 0` and opens the menu to assert baseline item presence.
  - [ ] Live host verification (`crates/build/src/app_test.rs`) confirms the 3 persistent template icons (`text.badge.checkmark`, `text.badge.xmark`, `exclamationmark.triangle`), `FlashStyle::Copied` flash (`doc.on.clipboard.fill`, `1200ms`), resting `"Slacker"` tooltip across all persistent states, flat 4-group menu layout (zero submenus), native `Checking` section header, clickable remediation actions (`Accessibility permission needed` → System Settings; `Claude not configured` / `Apple Intelligence unavailable` → `SettingsSection::ModelBackend`), `Manage Apps…` jumping to `SettingsSection::AppsAndPermissions`, AX-only browser-host lookup (enabled toggle, disabled non-host row, hidden when browser disabled or URL unreadable), and immediate underline clearing when excluding an active host.

## Related

- [design.md](../../design.md)
- [settings.md](settings.md)
- [0002: Use Carbon RegisterEventHotKey for the global hotkey](../../decisions/0002-carbon-hotkey.md)
- [0004: Stay with Rust, and prefer NSH when more UI is needed](../../decisions/0004-rust-and-nsh-for-further-ui.md)
- [0006: Edit rich drafts with AX caret-keys, and show fallbacks in an NSH floating panel](../../decisions/0006-rich-draft-caret-keys-and-fix-panel.md)
- [0008: Abstract model backends behind a shared FixBackend enum](../../decisions/0008-model-backend-abstraction.md)
- [0009: Open the editor window via global hotkey and use live active-editor integration](../../decisions/0009-editor-hotkey-and-live-active-editor.md)
- [0010: Verify UI with a three-tier visual testing strategy and dedicated UI/testing crates](../../decisions/0010-three-tier-visual-testing-and-ui-crate.md)
- [0012: Default to 3-state AI backend selection and standardize on claude terminology](../../decisions/0012-three-state-ai-backend-selection.md)
- [0013: Add interactive Storybook, split crates/test layout, and gate Tier 3 app-test on an opt-in hook](../../decisions/0013-storybook-and-tier3-app-test-hook.md)
- [0014: Track per-view UI contracts in two-part specs with read-only final status](../../decisions/0014-ui-spec-contract-and-workflow.md)
- [0015: Use the global hotkey for keyboard-driven active-editor corrections and inline AI rewrites](../../decisions/0015-hotkey-keyboard-correction-workflow.md)
- [0016: Omit AI-disabled status indicators in the menu bar and Settings](../../decisions/0016-omit-ai-disabled-status-indicator.md)
