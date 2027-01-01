# 0014: Track per-view UI contracts in two-part specs with read-only `final` status

- **Date:** 2026-12-27
- **Depends on:** [0004](0004-rust-and-nsh-for-further-ui.md), [0010](0010-three-tier-visual-testing-and-ui-crate.md), [0013](0013-storybook-and-tier3-app-test-hook.md)
- **Related:** [0006](0006-rich-draft-caret-keys-and-fix-panel.md), [0009](0009-editor-hotkey-and-live-active-editor.md), [0011](0011-workspace-crate-naming.md), [design.md](../design.md), [fix-panel.md](../specs/ui/fix-panel.md), [active-editor-overlay.md](../specs/ui/active-editor-overlay.md), [menu-bar.md](../specs/ui/menu-bar.md), [settings.md](../specs/ui/settings.md)

## Context

With pure NSH views isolated in `crates/ui` ([0004](0004-rust-and-nsh-for-further-ui.md), [0011](0011-workspace-crate-naming.md)) and verified through three automated tiers plus Storybook ([0010](0010-three-tier-visual-testing-and-ui-crate.md), [0013](0013-storybook-and-tier3-app-test-hook.md)), Slacker still lacked a written per-view contract separating human intent from implementation details. Without one, refactors of shared `crates/ui` primitives can quietly drift rendered behavior or weaken tests to match a broken change.

Alternatives considered:

- Treating code and tests as the sole implicit contract: makes it hard to tell whether a failing Tier 1/2 test reflects an intended design update or an accidental regression.
- Storing UI specs outside the repository (external wiki or notes): splits contracts from the commits, fixtures, and `dprint` checks that govern them.
- Unsplit prose specs with multi-stage status enums (`Draft | Iterating | Locked`): adds ceremony while blurring which parts are human-authored intent versus testable implementation contracts.

## Decision

- Store per-view UI specs at `docs/specs/ui/<view-kebab>.md`, copied from `docs/specs/ui_template.md`, using a flat `##` layout with a single `---` divider:
  - **Above `---` (`## Intent`, `## Stories`, `## Open Questions`):** human-authored intent; agents may propose additions or resolve open questions with approval, but must not silently rewrite intent or stories.
  - **Below `---` (`## Layout & Appearance`, `## Interactions`, `## State Matrix` plus `## Verification`):** CNL contract governing `crates/ui`, `crates/test/src/fixtures.rs`, Tier 1 (`crates/test/tests/`), Tier 2 (`crates/test/visual/`), and `mise run storybook`.
- Omit `- **Status:**` while a spec is in progress, and add `- **Status:** final` once verified and approved. Treat any `final` spec as read-only: refactors of shared `crates/ui` primitives must never modify a `final` spec or change its rendered behavior without explicit user approval (if a refactor breaks a final view's Tier 1 or Tier 2 tests, fix the refactor).
- Maintain strict two-way Markdown links across `docs/` — including ADR header return links per `docs/AGENTS.md` — and Beads issue back-link notes.
- Roll out incrementally: pilot with [fix-panel.md](../specs/ui/fix-panel.md), validate and adjust the template and instructions, and then backfill remaining views.

## Consequences

- Shared `crates/ui` primitives can be refactored safely with an explicit read-only boundary around approved views.
- Specs stay versioned next to code, formatted by `dprint`, and linked directly to their fixture IDs and Tier 1/2 test suites.
- Committed ADR headers accumulate `Related:` or `Required by:` return links when specs reference them, keeping `docs/` links symmetric.
