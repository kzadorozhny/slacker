# 0017: Always use `harper-core` for live underlines and keep AI backends for on-demand rewrites

- **Date:** 2027-01-01
- **Amends:** [0004](0004-rust-and-nsh-for-further-ui.md): adopts `harper-core` for offline local checking; [0012](0012-three-state-ai-backend-selection.md): always runs `harper-core` for live underlines and limits the 3-state AI backend selection to on-demand AI rewrites, gracefully hiding AI rewrites when unset/`None`
- **Amended by:** [0019](0019-live-ai-rewrite-underlines-alongside-harper.md): runs the enabled AI backend asynchronously in parallel with `harper-core` and merges non-overlapping AI rewrite underlines live as soon as ready
- **Related:** [0008](0008-model-backend-abstraction.md), [0009](0009-editor-hotkey-and-live-active-editor.md), [0015](0015-hotkey-keyboard-correction-workflow.md), [0016](0016-omit-ai-disabled-status-indicator.md), [design.md](../design.md), [active-editor-overlay.md](../specs/ui/active-editor-overlay.md), [fix-panel.md](../specs/ui/fix-panel.md), [menu-bar.md](../specs/ui/menu-bar.md), [settings.md](../specs/ui/settings.md)

## Context

[0004](0004-rust-and-nsh-for-further-ui.md) kept `harper-core` open as a future offline checking option without committing to it yet. [0012](0012-three-state-ai-backend-selection.md) defaulted `aiBackend` to `None` (AI disabled) so no cloud or on-device model inference runs until the user opts in, and [0016](0016-omit-ai-disabled-status-indicator.md) established that `None` is an intentional local-only checking mode presenting a normal `Ready` menu bar status.

Because no local linter was wired into `ActiveEditorEngine` when `aiBackend` was unset, opting in an app such as Slack silently dropped every observed draft while the menu bar showed `Ready`. Even when an AI backend (`Claude` or `Apple Intelligence`) is selected, replacing the live debounced checker with an LLM trades away fast, offline, multi-choice spelling underlines.

Alternatives considered:

- Replacing `HarperChecker` with `FixBackend` whenever `Claude` or `Apple Intelligence` is selected: sacrifices fast offline live underlines and multi-choice spelling suggestions, and ties live typing checks to remote/on-device latency and availability.
- Requiring an AI backend for any active-editor underlines: forces cloud setup or supported hardware even for basic spell and grammar checking, contradicting [0016](0016-omit-ai-disabled-status-indicator.md)'s local-only `Ready` mode.
- Defaulting `aiBackend` to `Claude` or `Apple Intelligence`: triggers unexpected model configuration errors or inference on first launch, violating [0012](0012-three-state-ai-backend-selection.md)'s opt-in AI rule.

## Decision

- Keep `ActiveEditorEngine` **always** backed by `HarperChecker` (`harper-core` curated American English dictionary and lint group, `concurrent` feature) for fast, offline live underlines, multi-choice spelling suggestions, and grammar/clarity lints—regardless of whether `aiBackend` is `None`, `Claude`, or `Apple Intelligence`.
- Hold `Option<Arc<FixBackend>>` separately on `ActiveEditorCoordinator` strictly for on-demand AI rewrites (hotkey selection, full-field, and cursor-bounded last-paragraph rewrites, plus `AI Rewrite` badges and rewrite variants).
- Treat unset `aiBackend` (`None`) as graceful degradation for AI rewrites only: AI rewrites are unavailable and not shown, with zero cloud or on-device model requests and zero model prewarming. Switching `aiBackend` (including back to `None`) cancels or hides any in-flight/open AI rewrite without disrupting or clearing live Harper underlines.
- Keep all non-AI active-editor functionality working identically in every mode: debounced Accessibility observation, `UnderlineCategory::{Spelling, Grammar, Clarity}` underlines mapped from Harper `LintKind`, Fix Panel dictionary quick-pick choices (up to 5 options) and single/multi-word/insert/delete suggestions, soft-ignore, hover/right-click triggers, hotkey underline navigation (`Esc`/`Up`/`Down`/`Left`/`Right`/`Enter`/`Del`), and flash-free plain/rich write-back with Copy fallback.

## Consequences

- Opting in any supported app (including Slack) immediately provides fast, offline spell and grammar underlines and multi-choice spelling fixes out of the box, with or without AI configured.
- Selecting `Claude` or `Apple Intelligence` layers optional on-demand AI rewrites alongside Harper without adding latency, network calls, or errors to live typing underlines.
- Switching back to `None` cancels/hides active AI rewrites while keeping live Harper underlines intact.
- Adds `harper-core` to workspace dependencies (`crates/app`), keeping `crates/ui` free of linter dependencies.
