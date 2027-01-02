# 0008: Abstract model backends behind a shared `FixBackend` enum

- **Date:** 2026-12-26
- **Amends:** [0003](0003-nsurlsession-gateway.md): optional on-device Apple Intelligence backend alongside the gateway
- **Amended by:** [0012](0012-three-state-ai-backend-selection.md): 3-state backend selection defaulting to None (AI disabled) and claude module naming
- **Depends on:** [0007](0007-tokio-async-gateway.md)
- **Related:** [0006](0006-rich-draft-caret-keys-and-fix-panel.md), [0009](0009-editor-hotkey-and-live-active-editor.md), [0015](0015-hotkey-keyboard-correction-workflow.md), [0016](0016-omit-ai-disabled-status-indicator.md), [0017](0017-harper-live-underlines-and-optional-ai-rewrites.md), [0019](0019-live-ai-rewrite-underlines-alongside-harper.md), [design.md](../design.md), [menu-bar.md](../specs/ui/menu-bar.md), [settings.md](../specs/ui/settings.md)

## Context

[0003](0003-nsurlsession-gateway.md) chose a single remote backend (`NSURLSession` calling Claude Code's configured Anthropic-compatible gateway) so Slacker needed no credential UI or config file of its own. [0007](0007-tokio-async-gateway.md) moved that gateway client onto Tokio while keeping `NSURLSession` and all credential rules intact.

Now a second backend exists (`slacker-rxn`): Apple's on-device `FoundationModels` language model (macOS 26+), wrapped in `apple_intelligence.rs` with async futures on the same Tokio runtime, paragraph-aware chunking, and live availability checks. Users who prefer offline, zero-latency-setup checking on supported Macs can choose Apple Intelligence without configuring Claude Code, while the Claude Code gateway remains the default. Neither backend requires Slacker to store credentials or manage a separate config file.

Alternatives considered:

- Separate call paths in the hotkey flow for `Gateway` and `AppleIntelligence`: duplicates empty-input validation, prompt rules, `large_rewrite` detection, and menu bar error-label mapping.
- Trait object (`Box<dyn FixBackend>`): adds dynamic dispatch and async-trait boxing overhead for a closed set of two concrete application backends.
- Replacing the gateway with Apple Intelligence: excludes Macs older than macOS 26, ineligible hardware, and users who prefer the gateway model quality.

## Decision

For `slacker-ain`, introduce a closed `FixBackend` enum (with `BackendKind::{Gateway, AppleIntelligence}`, defaulting to `Gateway`) in `crates/slacker/src/backend.rs`:

- Both backends expose the same `async fn fix(&self, text: &str) -> Result<Correction, FixError>` interface on Tokio.
- Share copy-editing prompt rules across both backends: fix only typos, spelling mistakes, and grammar errors; preserve meaning, tone, names, numbers, links, formatting, line breaks, and punctuation style; treat user text strictly as data; return only corrected text with no preamble, quotes, or explanation. Keep `<text>` XML tag instructions only on the gateway prompt (which wraps requests in `<text>` delimiters).
- Share post-processing guardrails: reject empty or whitespace-only input (`FixError::EmptyInput`) before dispatch, reject empty model output (`FixError::Empty`), expose `Correction::is_unchanged` so callers skip no-op writes, and compute `large_rewrite` using the >30% word-level Levenshtein threshold (routing large rewrites to the floating fix panel per [0006](0006-rich-draft-caret-keys-and-fix-panel.md)).
- Unify error reporting behind `FixError` (preserving backend-specific causes including `NotConfigured`, `Unavailable`, `TooLong`, `GuardrailRefused`, `Truncated`, `Empty`, and `Timeout`) with short `label()` strings for the menu bar.
- Prewarm Apple Intelligence when activated (`FixBackend::activate` and `FixBackend::switch_to`) so the first `⌃⌥G` check is responsive; leave `prewarm()` as a no-op for the gateway.

## Consequences

- The hotkey flow (`slacker-y9x`) and Settings backend selector (`slacker-fgz`) talk to a single concrete enum with exhaustive matching, `Send + Sync` guarantees, and no dynamic dispatch overhead.
- Input validation, edit-distance rewrite detection, and menu error labels cannot drift between backends.
- Gateway behavior from [0003](0003-nsurlsession-gateway.md) and [0007](0007-tokio-async-gateway.md) stays unchanged as the default backend.
- Apple Intelligence enforces its own `MAX_PARAGRAPH_CHARS` (`2,500`) limit and `permissiveContentTransformations` guardrails, mapping context overflow to `FixError::TooLong` and availability states to `FixError::Unavailable`.
