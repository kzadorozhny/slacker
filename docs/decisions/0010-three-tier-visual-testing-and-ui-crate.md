# 0010: Verify UI with a three-tier visual testing strategy and dedicated UI/testing crates

- **Date:** 2026-12-26
- **Amended by:** [0011](0011-workspace-crate-naming.md): crate folder/package naming (`crates/ui`, `crates/test`, `crates/app`, `crates/build`); [0013](0013-storybook-and-tier3-app-test-hook.md): adds interactive Storybook, splits Rust/TypeScript test layout, renames Tier 3 to app-test with opt-in file-IPC hook
- **Depends on:** [0004](0004-rust-and-nsh-for-further-ui.md), [0005](0005-mise-and-cargo-build-tooling.md)
- **Required by:** [0014](0014-ui-spec-contract-and-workflow.md)
- **Related:** [0006](0006-rich-draft-caret-keys-and-fix-panel.md), [0009](0009-editor-hotkey-and-live-active-editor.md), [design.md](../design.md), [menu-bar.md](../specs/ui/menu-bar.md), [settings.md](../specs/ui/settings.md)

## Context

Slacker embeds NSH via `AppView` inside a binary-only app crate (`crates/slacker`) that also links AppKit, Accessibility, Tokio, and vendored Swift `foundation-models` ([0004](0004-rust-and-nsh-for-further-ui.md)).

Early UI tests only checked headless text presence with approximate text metrics, leaving layout overflow and clipping, Light/Dark theme contrast, accessibility trees, real Core Animation rendering, and live AppKit host behaviors (`NonActivatingPanel`, `NSStatusItem`, click-through overlays) unverified.

NSH's real off-screen macOS test runner (`nsh test --target macos --headless`) provides real screenshots, `layoutTree()`, `accessibility()`, and occlusion detection (`ERR_NSH_TEST_COVERED`), but requires a Rust library crate referenced by `nsh.json` and cannot attach to a custom `AppView`-embedded binary.

Alternatives considered:

- Headless-only tests inside `crates/slacker`: fast, but cannot capture real macOS Core Animation pixels or catch AppKit compositing and occlusion bugs.
- Converting `crates/slacker` to an NSH-managed `nsh package` app: incompatible with `AppView` embedding and Slacker-owned `NSStatusItem`, Carbon hotkey, Accessibility, and non-activating overlay windows.
- Committing pixel-exact golden PNGs to git: brittle across macOS font and antialiasing updates and Retina scale factors.
- Top-level `testing/` directory with `VisualHarness` inside `crates/slacker-ui`: pollutes the production UI crate with test-only harness code and adds an extra root directory outside `members = ["crates/*"]`.

## Decision

- Extract pure Rust NSH components (`App`, `FixPanelView`, `SettingsView`, and future editor and settings views) into a lightweight workspace library crate `crates/slacker-ui` (`slacker-hxa`) with zero AppKit, Accessibility, Tokio, Swift, or test-harness dependencies, keeping AppKit host controllers in `crates/slacker`.
- Create a dedicated workspace crate `crates/testing` (fitting `members = ["crates/*"]` per [0005](0005-mise-and-cargo-build-tooling.md)) that owns all UI and visual test infrastructure.
- Adopt a three-tier visual testing strategy:
  1. **Tier 1 — Fast headless CoreText invariants (`slacker-ncq`, runs in `mise run check`):** Shared `nsh-testing::Headless` + `CoreTextEngine` UI-lint helper in `crates/testing` asserting layout bounds with no clipping or overflow, height-estimate parity, Light/Dark resolved style contrast, accessibility trees, and render-work budgets across all views and states.
  2. **Tier 2 — Off-screen native macOS visual harness (`slacker-y0k`, runs in `mise run visual-test`):** `VisualHarness` root component in `crates/testing` paired with `crates/testing/nsh.json` (`"rust": "."`) and `nsh test --target macos --headless` specs asserting `layoutTree()`, `accessibility()`, real input without occlusion (`ERR_NSH_TEST_COVERED`), and capturing PNGs to gitignored `crates/testing/artifacts/` (no brittle pixel-exact golden PNGs in git).
  3. **Tier 3 — Live AppKit/AX host smoke verification (`slacker-b87`, runs in `mise run verify-app`):** `crates/multitool` verification against live `dist/Slacker.app` covering `NonActivatingPanel` focus and selection preservation and window level, click-through underline overlays, `NSStatusItem` presence, and optional `screencapture` snapshots.

## Consequences

- Pure UI components stay decoupled from macOS host code and Swift/`foundation-models` builds, keeping both `cargo test` and `nsh test` fast.
- `mise run check` stays fast, deterministic, and independent of the `nsh` CLI, while `mise run visual-test` and `mise run verify-app` provide real rendered visual and AppKit host verification.
- Because `nsh test --target macos` does not support `host.handlers`, bidirectional `HostChannel` handler round-trips remain verified in Tier 1 `cargo test`, while Tier 2 drives views via `host.params` and `app.host.send(...)`.
- VoiceOver remains a manual release-gate check alongside automated accessibility-tree assertions.
