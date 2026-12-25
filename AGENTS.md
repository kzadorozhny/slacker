# Slacker

macOS menu bar app (Rust, objc2) that fixes typos and grammar in other apps' text fields.
Design and build intake list: https://app.notion.com/p/40a9532a1f86809ba7d7d47baf3a5347

## Checks

Tasks are defined in `mise.toml` and run through `mise`. The Rust toolchain itself comes from
`rust-toolchain.toml` (rustup), so `mise` only runs the commands.

Run all of these before handing back code.

```bash
mise run fmt
mise run check   # fmt-check, lint (clippy -D warnings) and test
```

Other tasks: `mise run lint`, `mise run test`, `mise run build`. Run `mise tasks` to list them.

Lints are configured once in `[lints]` in `Cargo.toml` and `clippy.toml`. Fix a lint rather than
silencing it; when a lint is wrong for one item, use `#[expect(clippy::name, reason = "...")]` on
the narrowest item. Never add `#![deny(warnings)]`.

## Conventions

This is application code: prefer concrete types, `anyhow`-style errors and no speculative
generality. Rust style follows the `beautiful-rust:rust-best-practices` skill.

## Workflow

### Work on `main`, no feature branches

Commit changes directly on `main`; do not create feature branches.

- **Why:** solo personal repo; review happens via the Notion task board and local runs, not PRs, so feature branches only add overhead.
- **How:** work and commit on `main`; don't `git checkout -b`. Only push or open a PR if explicitly asked.

### Review Rust changes as they are made

Run the `beautiful-rust:rust-review` skill on Rust source files as they are created or modified, not as a one-off at the end.

- **Why:** idiomatic Rust matters here; the review should be woven into the build.
- **How:** after writing or editing `src/**/*.rs`, ground the review in `cargo clippy --all-targets --all-features -- -D warnings`, fix what it reports, then confirm `cargo build` and `cargo test` are still green.

### Prefer the rust-coder workflow for code changes

For non-trivial changes, use the `rust-coder` workflow rather than editing files ad hoc. In Claude Code this is `~/.claude/workflows/rust-coder.js`.

- **Why:** it runs explore, plan, parallel worktree-isolated implement, clippy-grounded review, integrate, and adversarial verify with a bounded fix/re-verify loop.
- **How:** invoke `Workflow({ name: 'rust-coder', args: { task: '…', paths: […] } })` (or the `rust-coder` skill) for a change that decomposes into 2+ largely independent units. A genuine one-file tweak can be a direct edit.
