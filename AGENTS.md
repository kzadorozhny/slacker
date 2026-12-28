# Slacker

macOS menu bar app (Rust, objc2) that fixes typos and grammar in other apps' text fields.

## Checks

Tasks and project tools (such as `bd`) are defined in `mise.toml` and run through `mise`. The Rust toolchain itself comes from `rust-toolchain.toml` (rustup).

Run all of these before handing back code.

```bash
mise run fmt     # rustfmt, tombi (TOML), and dprint (other project files)
mise run check   # fmt --check, lint (clippy -D warnings) and test
```

Other tasks: `mise run lint`, `mise run test`, `mise run build`, `mise run visual-test`, `mise run app-test`, `mise run storybook`. Run `mise tasks` to list them.

Tier 2 visual tests run via `mise run visual-test` (not raw `nsh`, which spams TTY spinners in agent PTYs; `slacker-build` pipes `nsh` stdout and stderr to suppress them). Extra `nsh test` flags can be forwarded after `--` (e.g. `mise run visual-test -- --filter settings --reporter json`). Tier 3 live AppKit/AX smoke verification runs via `mise run app-test` (optional `--capture <dir>` for `screencapture -l <windowID>` snapshots; requires macOS Accessibility permission, plus Screen Recording for `--capture`).

Lints are configured once in `[lints]` in `Cargo.toml` and `clippy.toml`. Fix a lint rather than silencing it; when a lint is wrong for one item, use `#[expect(clippy::name, reason = "...")]` on the narrowest item. Never add `#![deny(warnings)]`.

## Conventions

This is application code: prefer concrete types, `anyhow`-style errors and no speculative generality. Add a trait only when a second implementation, or a test in the same change, needs it. Rust style follows the `beautiful-rust:rust-best-practices` skill.

When the current structure makes a change awkward, propose a preparatory refactor and wait for approval. It lands as its own `refactor:` commit. File a declined or out-of-scope refactor in Beads.

### File naming

Do not use `kebab-case` for filenames except Markdown (`.md`) files. Use `snake_case` for all non-Markdown source, test, and script files (e.g., `crates/ui/src/fix_panel.rs`, `crates/app/src/windows/fix_panel.rs`, `crates/test/tests/fix_panel.rs`, `crates/test/visual/fix_panel.test.ts`). Markdown files (e.g., `docs/specs/ui/<view-kebab>.md`, `docs/decisions/NNNN-slug.md`) may use `kebab-case`.

### Workspace layout

Follow the workspace crate naming convention:

- Folder paths under `crates/` are short, lowercase, unprefixed nouns (`crates/app`, `crates/ui`, `crates/test`, `crates/build`; future `crates/ax`, `crates/llm`, `crates/core` only when justified).
- `Cargo.toml` package names are `slacker-<folder>`, except `crates/app` (`name = "slacker"`).
- Only `crates/app` (`slacker`) and `crates/build` (`slacker-build`) are runnable binaries; library crates never depend on `crates/app`; `crates/test` (`slacker-test`) is `[dev-dependencies]` only.
- Register every crate explicitly in root `Cargo.toml` `[workspace].members` (and library crates in `[workspace.dependencies]`), keeping `default-members = ["crates/app"]`, and always reference crates by package name (`cargo -p slacker-...`).

## Workflow

### Maintain `docs/`

Before creating or editing anything in `docs/`, read and follow [`docs/AGENTS.md`](docs/AGENTS.md). It covers checking a new decision against earlier ones, recording what it supersedes and keeping links two-way.

### UI spec workflow

Every new or substantially redesigned UI surface gets a spec at `docs/specs/ui/<view-kebab>.md`, copied from [`docs/specs/ui_template.md`](docs/specs/ui_template.md) and tracked in Beads.

- **Two-part structure:** A single `---` separates human intent from the implementation contract.
  - **The sections above `---` (`## Intent`, `## Stories`, `## Open Questions`)** are human-authored. Agents may propose additions or resolve open questions with user approval, but must not silently rewrite intent or stories.
  - **The CNL sections below `---` (`## Layout & Appearance`, `## Interactions`, `## State Matrix`)** plus `## Verification` govern `crates/ui`, `crates/test/src/fixtures.rs`, Tier 1 (`crates/test/tests/`), and Tier 2 (`crates/test/visual/`).
- **Locked specs:** New specs start with `- **Status:**` containing an unchecked ``- [ ] `[OPEN]` `` checkbox while in progress. Once that checkbox is checked (`- [x]`), the spec is **Locked** — treat it as read-only: never modify the spec or change its rendered behavior during refactors of shared `crates/ui` primitives without explicit user approval. If a refactor breaks a locked view's Tier 1 or Tier 2 tests, fix the refactor — not the spec.
- **Intent only, never inline implementation state:** Specs describe the target contract, not current progress. Never write inline status, migration, or history annotations (`(planned)`, `(deferred)`, `(not yet implemented)`, `(rename to ... when implementing)`, `"replacing the old ..."`) in a spec's prose, interactions, or state matrix — once locked, a spec becomes read-only and stale annotations cannot be cleaned up later. Track implementation state in Beads and in `## Verification` checkboxes only.
- **Keep contract and code in sync:** Update the CNL sections below `---` in the same change as any layout, interaction, capability, or fixture change. Verify with `mise run check`, `mise run visual-test -- --filter "<test title>" --reporter json`, `mise run storybook`, `mise run app-test` (when AppKit/AX host behavior changes), and `beautiful-rust:rust-review` on modified `crates/**/*.rs`.

### Work on `main`, no feature branches

Commit changes directly on `main`; do not create feature branches.

- **Why:** solo personal repo; review happens via Beads and local runs, not PRs, so feature branches only add overhead.
- **How:** work and commit on `main`; don't `git checkout -b`. Only push or open a PR if explicitly asked.

### Commit messages

Use Conventional Commits: `<type>[optional scope]: <description>`. The `<description>` is always lowercase, in the imperative mood, with no trailing period.

- **Types:** `feat`, `fix`, `docs`, `refactor`, `test`, `perf`, `build`, `ci`, `chore`.
- **Why:** keeps `git log` scannable and consistent across human and agent commits.
- **How:** prefix every commit subject with a type (e.g. `feat: add menu bar icon`, `chore: update mise tasks`). Tool-generated commits such as `bd init:` are acceptable as-is.

### Review Rust changes as they are made

Every time you create or modify Rust files (`crates/**/*.rs`), run the `beautiful-rust:rust-review` skill on the changed files before handing back — do not wait for the user to ask, and do not treat a clean `clippy` run as a substitute for the review.

- **Why:** `clippy` only catches mechanical lints; `beautiful-rust:rust-review` catches correctness edge cases, error-handling gaps, API/type smells, and idioms while the code is still fresh.
- **How:**
  1. Read the `beautiful-rust:rust-review` skill and walk through its checklist on every created or modified `*.rs` file (correctness/soundness, error handling, API/type design, idioms, docs/tests).
  2. Run `mise run fmt` and `mise run check` (`fmt --check`, `clippy --workspace --all-targets --all-features -- -D warnings`, and `cargo test --workspace`).
  3. Fix all Must-fix and Should-fix findings (and re-run `mise run check`) before handing back.
  4. In the handoff summary, explicitly report the `rust-review` findings you fixed (or state that the review found none).

<!-- BEGIN BEADS INTEGRATION v:1 profile:minimal hash:6ffdf896 -->

## Beads Issue Tracker

This project uses **bd (beads)** for issue tracking. Run `bd prime` to see full workflow context and commands.

### Quick Reference

```bash
bd ready              # Find available work
bd show <id>          # View issue details
bd update <id> --claim  # Claim work
bd close <id>         # Complete work
```

### Rules

- **Source of truth:** for this repo, track all work in Beads (`bd`) and keep durable project knowledge in `docs/` (`design.md`, `specs/`, `decisions/`, `findings/`, `history/`). This overrides any global external issue-tracking or knowledge-base rules — do not create or update external tracker items or wiki pages for this repo.
- Use `bd` for ALL task tracking — do NOT use TodoWrite, TaskCreate, or markdown TODO lists
- Run `bd prime` for detailed command reference and session close protocol
- Use `bd remember` for durable project facts — not per-tool memory files, which fragment across accounts; keep per-operator preferences in your harness's own memory

**Architecture in one line:** issues live in a local Dolt DB; sync uses `refs/dolt/data` on your git remote; `.beads/issues.jsonl` is a passive export. See https://github.com/gastownhall/beads/blob/main/docs/core-concepts/sync-concepts.md for details and anti-patterns.

## Agent Context Profiles

The managed Beads block is task-tracking guidance, not permission to override repository, user, or orchestrator instructions.

- **Conservative (default)**: Use `bd` for task tracking. Do not run git commits, git pushes, or Dolt remote sync unless explicitly asked. At handoff, report changed files, validation, and suggested next commands.
- **Minimal**: Keep tool instruction files as pointers to `bd prime`; use the same conservative git policy unless active instructions say otherwise.
- **Team-maintainer**: Only when the repository explicitly opts in, agents may close beads, run quality gates, commit, and push as part of session close. A current "do not commit" or "do not push" instruction still wins.

## Session Completion

This protocol applies when ending a Beads implementation workflow. It is subordinate to explicit user, repository, and orchestrator instructions.

1. **File issues for remaining work** - Create beads for anything that needs follow-up
2. **Run quality gates** (if code changed) - Tests, linters, builds
3. **Update issue status** - Close finished work, update in-progress items
4. **Handle git/sync by active profile**:
   ```bash
   # Conservative/minimal/default: report status and proposed commands; wait for approval.
   git status

   # Team-maintainer opt-in only, unless current instructions forbid it:
   git pull --rebase
   bd dolt push
   git push
   git status
   ```
5. **Hand off** - Summarize changes, validation, issue status, and any blocked sync/commit/push step

**Critical rules:**

- Explicit user or orchestrator instructions override this Beads block.
- Do not commit or push without clear authority from the active profile or the current user request.
- If a required sync or push is blocked, stop and report the exact command and error.

<!-- END BEADS INTEGRATION -->
