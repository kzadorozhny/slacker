# <View Name> (`crates/ui/src/<view_snake>.rs`)

<!-- - **Status:** final -- uncomment once verified and approved to mark this spec read-only. -->

- **Beads:** `slacker-xxx`
- **Fixtures:** `crates/test/src/fixtures.rs` (`<view-kebab>-*`)
- **Tier 1 Suite:** `crates/test/tests/<view_snake>.rs`
- **Tier 2 Suite:** `crates/test/visual/<view-kebab>.test.ts`

## Intent

> 1–3 sentences describing what this view does and the visual feel you want.

## Stories

- As a user, I can <action> so that <outcome>.
- As a user, I can <action> so that <outcome>.

## Open Questions

- [ ] `[TBD]` <Ambiguity to resolve during Storybook review>

---

## Layout & Appearance

- **Hierarchy:** <Root `test_id`, default/min/max dimensions, primary/secondary/muted regions, accessibility roles/labels.>
- **Typography & Spacing:** <`UiTypeScale` roles (`crates/ui/src/typography.rs`, 16pt default base, 12..=24pt range): `title()`, `heading()`, `body()`, `secondary()`, `meta()`, `control_height()`.>
- **Appearance (`Light` / `Dark`):** <Semantic tokens, `assert_theme_differs`, WCAG AA contrast (`4.5:1` normal / `3.0:1` large), borders.>
- **Overflow:** <What truncates with ellipsis vs. what scrolls vertically via `scroll()`.>

## Interactions

- When the user clicks `<Control>` (`id:<test-id>`), the view posts `host_post(<VIEW>_POST_<ACTION>, <payload>)`.
- When the user presses `<Key>`, <observable UI change>.
- When the host sends `on_host_event(<VIEW>_EVENT_<ACTION>, <payload>)`, the view transitions to `<State>`.
- **Host window (optional):** <Window-level behaviors owned by `crates/app/src/windows/`, such as non-activating focus preservation, Escape/outside-click dismissal, or autosave framing.>
- **Capabilities:** Register `<VIEW>_POST_*` in `<view>_capabilities()`, `crates/test/src/harness.rs` (`harness_capabilities()`), and `crates/test/nsh.json`.

## State Matrix

Every row MUST have a matching kebab-case fixture in `crates/test/src/fixtures.rs` and appear in `mise run storybook`.

| Fixture ID              | State / Permutation    | Key Inputs                  | Expected Behavior / Visual                                 |
| :---------------------- | :--------------------- | :-------------------------- | :--------------------------------------------------------- |
| `<view-kebab>-default`  | Baseline happy path    | Standard copy, Light & Dark | All controls visible; zero clipping.                       |
| `<view-kebab>-empty`    | No data / initial      | Empty payload               | Shows empty-state message; primary action disabled.        |
| `<view-kebab>-overflow` | Extreme text length    | 400-char string             | Body scrolls; footer remains pinned and clickable.         |
| `<view-kebab>-error`    | Host or action failure | Error message               | Displays inline error banner with WCAG-compliant contrast. |

## Verification

- **Tier 1 (`mise run check`):**
  - [ ] All fixtures pass `crates/test/src/lint.rs` (`assert_clean_layout`, CoreText height parity, `assert_text_contrast`, `assert_theme_differs`, `assert_labeled_controls`, `UiTypeScale` font sizes).
  - [ ] `WorkDelta` (`measure_work`) stays within budget on state transitions.
  - [ ] `HostChannel` round-trip tests cover all events in `## Interactions`.
- **Tier 2 (`mise run visual-test -- --filter "<test title>" --reporter json`):**
  - [ ] Drives `VisualHarness` via `harness.show` / `app.host.send(...)` (no `host.handlers` in `nsh test --target macos`; `--filter` matches the JS test title, not the filename).
  - [ ] All interactive controls pass pointer hit-testing (no `ERR_NSH_TEST_COVERED`).
  - [ ] Keyboard focus order matches visual top-to-bottom order.
  - [ ] Screenshots in `crates/test/artifacts/` visually inspected in `Light` and `Dark`.
- **Storybook (`mise run storybook`):**
  - [ ] All `<view-kebab>-*` fixtures visually reviewed across `Light` / `Dark` and `UiTypeScale` (`+/-`, `12pt`–`24pt`).
- **Tier 3 (`mise run app-test` — milestone only):**
  - [ ] Verified inside `dist/Slacker.app` if this view changes `NonActivatingPanel`, click-through overlays, `NSStatusItem`, or `crates/app` host windowing (otherwise `N/A`).

## Related

<!-- Relative path for specs copied into `docs/specs/ui/<view-kebab>.md`. -->

- [design.md](../../design.md)
