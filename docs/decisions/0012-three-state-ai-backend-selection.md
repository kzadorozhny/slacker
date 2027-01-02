# 0012: Default to 3-state AI backend selection and standardize on `claude` terminology

- **Date:** 2026-12-27
- **Amends:** [0008](0008-model-backend-abstraction.md): 3-state backend selection defaulting to None (AI disabled) and claude module naming
- **Amended by:** [0016](0016-omit-ai-disabled-status-indicator.md): omit AI-disabled status indicators in the menu bar and Settings when `None` is selected; [0017](0017-harper-live-underlines-and-optional-ai-rewrites.md): always runs `harper-core` for live underlines and limits the 3-state AI backend selection to on-demand AI rewrites, gracefully hiding AI rewrites when unset/`None`
- **Related:** [0003](0003-nsurlsession-gateway.md), [0007](0007-tokio-async-gateway.md), [0009](0009-editor-hotkey-and-live-active-editor.md), [0015](0015-hotkey-keyboard-correction-workflow.md), [0019](0019-live-ai-rewrite-underlines-alongside-harper.md), [design.md](../design.md), [active-editor-overlay.md](../specs/ui/active-editor-overlay.md), [menu-bar.md](../specs/ui/menu-bar.md), [settings.md](../specs/ui/settings.md)

## Context

[0008](0008-model-backend-abstraction.md) introduced `FixBackend` with `BackendKind::{Gateway, AppleIntelligence}`, defaulting to `Gateway`. That terminology reflected the original "gateway" framing from [0003](0003-nsurlsession-gateway.md) and [0007](0007-tokio-async-gateway.md), even though the remote client talks directly to the Anthropic-compatible Claude API configured by Claude Code. `slacker-5q0` renamed the module and types to `claude` (`crates/app/src/claude/`, `BackendKind::Claude`).

Separately, `slacker-fgz` established that AI checking and fixing should be opt-in rather than active by default. Users should be able to launch Slacker with AI disabled until they explicitly pick a provider in Settings.

Alternatives considered:

- Keeping Claude active by default: risks unexpected network requests or error states on first launch for users who have not configured Claude Code or who prefer on-device checking.
- Adding a separate boolean "Enable AI" toggle alongside a 2-state backend picker: allows redundant or ambiguous states (such as AI disabled with a backend visually highlighted as active).
- Putting a backend switcher in the menu bar: clutters the lightweight menu bar presence when model selection belongs in Settings ([0009](0009-editor-hotkey-and-live-active-editor.md)).

## Decision

- Model the persisted AI backend preference (`NSUserDefaults`) as three explicit states — `None` (AI disabled), `Claude`, and `Apple Intelligence (On-Device)` — defaulting to `None` when unset (`slacker-fgz`).
- When `None` is selected, disable AI checks across both live active-editor checking and the standalone editor window: dispatch no backend requests, skip model prewarming, clear active suggestions and underlines, and show a lightweight disabled status in Settings and the menu bar (clicking the menu bar line opens Settings → Model / Backend).
- When `Claude` or `Apple Intelligence` is selected, route checks through the shared `FixBackend` (`crates/app/src/backend.rs`), calling `prewarm()` on launch or switch only when Apple Intelligence is active and re-checking `apple::is_available()` live whenever Settings or the menu opens.
- Standardize code, docs, and UI terminology on `claude` (`crates/app/src/claude/`, `BackendKind::Claude`, `ClaudeClient`, `ClaudeError`) rather than "gateway" (`slacker-5q0`).

## Consequences

- No cloud or on-device inference runs until the user explicitly chooses a backend in Settings, aligning AI activation with Slacker's opt-in app checking model.
- `crates/app/src/backend.rs` currently keeps `BackendKind::Claude` as its enum `#[default]` until `slacker-fgz` lands the 3-state `NSUserDefaults` wrapper (e.g., `Option<BackendKind>`).
- Shared copy-editing rules, `large_rewrite` detection, post-processing guardrails, and `FixError` menu labels from [0008](0008-model-backend-abstraction.md) remain unchanged, as do the `NSURLSession`, Tokio, and credential rules from [0003](0003-nsurlsession-gateway.md) and [0007](0007-tokio-async-gateway.md).
- Existing references to `gateway` in committed ADRs ([0003](0003-nsurlsession-gateway.md), [0007](0007-tokio-async-gateway.md), [0008](0008-model-backend-abstraction.md)) remain as written per `docs/AGENTS.md` and are clarified here.
