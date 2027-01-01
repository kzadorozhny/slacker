# 0013: Add interactive Storybook, split `crates/test` layout, and gate Tier 3 `app-test` on an opt-in hook

- **Date:** 2026-12-27
- **Amends:** [0010](0010-three-tier-visual-testing-and-ui-crate.md): adds interactive Storybook, splits Rust/TypeScript test layout, renames Tier 3 to app-test with opt-in file-IPC hook
- **Depends on:** [0011](0011-workspace-crate-naming.md)
- **Required by:** [0014](0014-ui-spec-contract-and-workflow.md)
- **Related:** [0004](0004-rust-and-nsh-for-further-ui.md), [0005](0005-mise-and-cargo-build-tooling.md), [design.md](../design.md), [fix-panel.md](../specs/ui/fix-panel.md), [active-editor-overlay.md](../specs/ui/active-editor-overlay.md), [menu-bar.md](../specs/ui/menu-bar.md), [settings.md](../specs/ui/settings.md)

## Context

[0010](0010-three-tier-visual-testing-and-ui-crate.md) established Slacker's three-tier visual testing strategy and originally named Tier 3 `verify-app`. Building out that foundation (`slacker-ws7`, `slacker-j0x`, `slacker-qrc`, `slacker-xj8`, `slacker-b87`, `slacker-44a`) surfaced three practical gaps:

1. Visually inspecting every UI surface, fixture state, theme, and font size without manually staging external apps such as Slack or Notes required an interactive walkthrough app.
2. Keeping Rust Tier 1 tests, Storybook code, and NSH TypeScript Tier 2 specs mixed at the top level of `crates/test` (with duplicated helpers) obscured what belonged to each tier.
3. Tier 3 smoke verification needed a reliable way to drive live `AppKit`/AX host behaviors (`NonActivatingPanel`, click-through underline overlays, `NSStatusItem`) inside `dist/Slacker.app` without exposing an always-on IPC endpoint during normal app launches.

Alternatives considered:

- Manually reproducing UI states in external apps for every visual review: slow, inconsistent, and difficult to check across Light/Dark themes and font sizes.
- Keeping flat mixed Rust/TypeScript files and a shared `helpers.ts` dumping ground in `crates/test`: blurs the boundary between headless Rust tests and the NSH TypeScript runner.
- Exposing an always-on XPC service, Unix socket, or CLI control endpoint in production launches: expands Slacker's runtime attack surface and background activity solely for tests.

## Decision

- Add an interactive macOS Storybook (`mise run storybook`, `crates/test/src/storybook/`) hosted inside `VisualHarness` (`slacker-ws7`, `slacker-j0x`, `slacker-qrc`). It shares `crates/test/src/fixtures.rs` with Tier 1 tests and previews all surfaces: editor, fix panel, settings, menu bar status item/dropdown menu, and active-editor overlay. Keep Storybook chrome fixed at `16pt` while `+/-` controls preview `slacker-ui`'s proportional `UiTypeScale` (`16pt` default, GPUI `rems` ratios, `slacker-44a`).
- Organize `crates/test` by concern (`slacker-xj8`): Rust Tier 1 integration tests in `crates/test/tests/`, NSH TypeScript Tier 2 specs and purpose-named assertion modules (`layout.ts`, `accessibility.ts`) in `crates/test/visual/`, and shared harness, CoreText lint helpers, fixtures, and Storybook modules in `crates/test/src/`.
- Standardize the Tier 3 command name as `mise run app-test` (`cargo run -p slacker-build -- app-test`, `slacker-b87`) and drive the live `dist/Slacker.app` through an opt-in file-IPC hook (`crates/app/src/app_test_hook.rs`) gated strictly on the `SLACKER_APP_TEST_DIR` environment variable — completely inert (zero timers, threads, or filesystem activity) on normal launches.
- Route `visual-test` and `storybook` through `slacker-build` (per [0005](0005-mise-and-cargo-build-tooling.md) and [0011](0011-workspace-crate-naming.md)) so `nsh` stdout/stderr are handled cleanly in non-TTY environments.

## Consequences

- Developers can inspect every UI surface, theme, and font scale interactively with a single command (`mise run storybook`), reusing the same fixture catalog as automated Tier 1 tests.
- The separation between Rust headless tests (`tests/`), NSH TypeScript visual specs (`visual/`), and shared harness code (`src/`) stays clear and maintainable.
- Tier 3 (`mise run app-test`) exercises real `AppKit` windowing, focus preservation, and Accessibility behavior against the signed `dist/Slacker.app` without adding any always-on IPC surface, timers, or filesystem writes to normal user launches.
- `crates/test` remains under `[dev-dependencies]` only per [0011](0011-workspace-crate-naming.md), and `crates/app/src/app_test_hook.rs` must stay gated solely on `SLACKER_APP_TEST_DIR` with no side effects when unset or empty.
