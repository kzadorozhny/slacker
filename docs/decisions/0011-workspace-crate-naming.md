# 0011: Use short crate folder names with `slacker-`-prefixed Cargo package names

- **Date:** 2026-12-26
- **Amends:** [0005](0005-mise-and-cargo-build-tooling.md): crate folder/package naming and explicit workspace members; [0010](0010-three-tier-visual-testing-and-ui-crate.md): crate folder/package naming (`crates/ui`, `crates/test`, `crates/app`, `crates/build`)
- **Required by:** [0013](0013-storybook-and-tier3-app-test-hook.md)
- **Related:** [0004](0004-rust-and-nsh-for-further-ui.md), [0014](0014-ui-spec-contract-and-workflow.md), [design.md](../design.md)

## Context

As Slacker grows from two crates (`crates/slacker`, `crates/multitool` per [0005](0005-mise-and-cargo-build-tooling.md)) to include dedicated UI and visual-testing crates ([0010](0010-three-tier-visual-testing-and-ui-crate.md)) and potential future subsystem crates, mixing prefixed (`crates/slacker-ui`) and unprefixed (`crates/multitool`, `crates/testing`) folder names makes directory trees noisy and `cargo -p` flags inconsistent.

Alternatives considered:

- Prefixing folder names (`crates/slacker-ui`, `crates/slacker-test`): repeats `slacker-` in every path under `crates/`.
- Unprefixed Cargo package names (`ui`, `test`, `build`): collides with Rust and Cargo conventions and makes `cargo -p` and import paths ambiguous.
- Keeping the `members = ["crates/*"]` glob: hides explicit crate registration and breaks if a non-crate folder is placed under `crates/`.

## Decision

For `slacker-38i`, adopt **"short folders, `slacker-`-prefixed packages"** across the workspace:

- **Folder paths under `crates/`** are short, lowercase, unprefixed nouns describing the layer or subsystem.
- **`Cargo.toml` package names** are `slacker-<folder>`, except the main app binary (`crates/app` -> `name = "slacker"`).

| Folder Path    | `Cargo.toml` `name` | Rust import path | Role                                                                                               |
| -------------- | ------------------- | ---------------- | -------------------------------------------------------------------------------------------------- |
| `crates/app`   | `slacker`           | _(binary)_       | App shell, host wiring, menu, prefs, hotkey                                                        |
| `crates/ui`    | `slacker-ui`        | `slacker_ui`     | Pure UI components (no AppKit/AX/Swift deps)                                                       |
| `crates/test`  | `slacker-test`      | `slacker_test`   | Test harnesses and shared test fixtures (`dev-dependencies` only)                                  |
| `crates/build` | `slacker-build`     | _(binary)_       | Repo automation, bundling, signing, launch, and verification CLI (renamed from `crates/multitool`) |

Future subsystem crates (`crates/ax` -> `slacker-ax`, `crates/llm` -> `slacker-llm`, `crates/core` -> `slacker-core`) are added only when justified by a real dependency seam, heavy/FFI build isolation, or a second consumer.

Boundary and workspace rules:

- Only `crates/app` (`slacker`) and `crates/build` (`slacker-build`) are runnable binaries; library crates never depend on `crates/app`.
- `crates/test` (`slacker-test`) is only listed under `[dev-dependencies]`, never `[dependencies]`.
- Register every crate explicitly in root `Cargo.toml` `[workspace].members` and `[workspace.dependencies]` (keeping `resolver = "3"`, `edition = "2024"`, and `default-members = ["crates/app"]`).
- Always reference crates by package name (`cargo -p slacker-...`) in docs, `mise.toml`, and CI — never by folder name.

## Consequences

- Directory trees under `crates/` stay short and scannable while package names, Rust imports, and `cargo -p` flags remain unambiguous.
- Existing `crates/slacker`, `crates/multitool`, and `crates/slacker-ui` (if created) move to `crates/app`, `crates/build`, and `crates/ui` in `slacker-38i` (`refactor:` commit), and `mise.toml` switches to `-p slacker-build`.
- Explicit `[workspace].members` makes new crates an intentional registration step.
