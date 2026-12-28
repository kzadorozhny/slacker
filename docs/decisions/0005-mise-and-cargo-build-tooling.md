# 0005: Avoid shell scripts; use mise and Cargo for build tooling

- **Date:** 2026-12-25
- **Amended by:** [0011](0011-workspace-crate-naming.md): crate folder/package naming and explicit workspace members
- **Required by:** [0010](0010-three-tier-visual-testing-and-ui-crate.md)
- **Related:** [0004](0004-rust-and-nsh-for-further-ui.md), [0013](0013-storybook-and-tier3-app-test-hook.md), [design.md](../design.md)

## Context

Packaging Slacker as an `LSUIElement` `.app` bundle, maintaining a stable local code-signing identity (so macOS Accessibility approval survives rebuilds), launching/streaming logs, and running project checks require repository automation.

Alternatives considered:

- Shell scripts (`script/*.sh`): fragile quoting and error handling, hard to unit-test, and splits repository logic across Bash and Rust.
- Makefile / Justfile with shell recipes: still embeds non-trivial shell logic and duplicates orchestration that `mise` already provides.
- Standalone `xtask/` (separate `Cargo.toml` / `Cargo.lock`): isolates dependencies, but duplicates `target/` and does not inherit `[workspace.lints]`.
- Hybrid root workspace (`members = [".", "xtask"]`) with a `.cargo/config.toml` alias: avoids moving `src/`, but mixes package and workspace concerns at the root and adds an alias `mise` makes redundant.
- Single-package feature-gated `[[bin]]`: avoids workspace setup, but `--all-features` lint checks always compile and lint dev-tool dependencies alongside the app.
- Third-party Cargo bundlers (`cargo-bundle`, `cargo-packager`, etc.): less custom code, but less control over `LSUIElement`, custom `Info.plist` keys, and stable login-keychain signing for macOS Accessibility TCC preservation.

## Decision

- Do not add shell scripts (`*.sh`) for common build, packaging, signing, or development tasks.
- Lean on `mise` (`mise.toml`) for task orchestration, task dependencies, and tool/dependency management; no `.cargo/config.toml` alias is needed.
- Convert the root `Cargo.toml` into a virtual workspace with `members = ["crates/*"]`, `default-members = ["crates/slacker"]`, and shared `[workspace.lints]` and `[workspace.package]`.
- Place the macOS app in `crates/slacker` and all custom build, packaging, signing, launching, and dev tooling in `crates/multitool` (invoked via `cargo run -p multitool -- <subcmd>` from `mise.toml`).

## Consequences

- Repository automation is typed, formatted and linted with the project toolchain, and unit-testable.
- `mise.toml` stays the single entry point for common tasks and tool dependencies (simple one-line invocations in `mise.toml` are fine; multi-step logic lives in Cargo tooling).
- This applies to repository and build tooling only; runtime execution of Claude Code's `apiKeyHelper` via `/bin/sh -c` is unchanged.
