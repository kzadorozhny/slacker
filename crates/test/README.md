# `slacker-test`

Shared UI testing harness, headless CoreText lint helpers, fixture catalog, and interactive Storybook for Slacker.

## Layout

- `src/lib.rs` — crate-level docs, re-exports, and the minimal `#[native_module]` glue required by `nsh` at the crate root.
- `src/harness.rs` — `VisualHarness` root component, `HarnessView` switching via `harness.show`, and least-privilege host capabilities.
- `src/lint.rs` — Tier 1 headless `CoreTextEngine` helpers (layout bounds, WCAG contrast, accessibility trees, render-work deltas, batch tracing).
- `src/fixtures.rs` — shared visual-state fixture catalog reused by Storybook and Tier 1 suites.
- `src/storybook/` — interactive Storybook walkthrough shell (`mod.rs`), menu bar preview (`menu_bar.rs`), and active-editor overlay preview (`overlay.rs`).
- `tests/` — Tier 1 Rust integration tests grouped by view (`editor.rs`, `fix_panel.rs`, `settings.rs`, `storybook.rs`).
- `visual/` — Tier 2 NSH TypeScript specs (`fix_panel.test.ts`, `settings.test.ts`) plus shared `layout.ts` and `accessibility.ts` assertions.

## Running

- **Tier 1 (headless CoreText, Rust):** `cargo test -p slacker-test` or `mise run check` (also runs formatting and clippy). Fast unit and integration tests asserting layout invariants, Light/Dark contrast, accessibility trees, and render-work budgets.
- **Tier 2 (off-screen macOS, NSH):** `mise run visual-test` (runs `nsh test --target macos --headless` with cwd set to `crates/test`, saving screenshots under `artifacts/`). Forward extra `nsh test` flags after `--` (for example, `mise run visual-test -- --filter settings --reporter json`).
- **Storybook (interactive macOS walkthrough):** `mise run storybook` (runs `nsh run --target macos` rooted at `VisualHarness`, defaulting to `StorybookView`).

## Why TypeScript for Tier 2

`nsh test` executes specs through its `nsh/test` JavaScript/TypeScript runtime against the compiled macOS `VisualHarness` binary, providing off-screen rendering, hit-test-checked pointer input, keyboard navigation, layout/accessibility inspection, and PNG screenshots. Keeping those specs in `visual/*.test.ts` isolates the NSH runtime's TypeScript surface from Rust Tier 1 tests in `tests/`.
