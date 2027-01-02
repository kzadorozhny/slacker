# 0019: Show live AI rewrite underlines alongside `harper-core` lints

- **Date:** 2027-01-01
- **Amends:** [0015](0015-hotkey-keyboard-correction-workflow.md): global hotkey no-ops when no selection or underlines remain instead of triggering a full-field/paragraph AI rewrite; [0017](0017-harper-live-underlines-and-optional-ai-rewrites.md): runs the enabled AI backend asynchronously in parallel with `harper-core` and merges non-overlapping AI rewrite underlines live as soon as ready
- **Related:** [0008](0008-model-backend-abstraction.md), [0009](0009-editor-hotkey-and-live-active-editor.md), [0012](0012-three-state-ai-backend-selection.md), [0016](0016-omit-ai-disabled-status-indicator.md), [0018](0018-cgeventtap-shift-cmd-semicolon-hotkey.md), [design.md](../design.md), [active-editor-overlay.md](../specs/ui/active-editor-overlay.md), [fix-panel.md](../specs/ui/fix-panel.md), [settings.md](../specs/ui/settings.md)

## Context

[0017](0017-harper-live-underlines-and-optional-ai-rewrites.md) kept `harper-core` always on for live offline underlines and restricted the enabled AI backend (`Claude` or `Apple Intelligence`) strictly to on-demand hotkey rewrites, so live typing never waited on or errored from LLM calls. [0015](0015-hotkey-keyboard-correction-workflow.md) paired that with a zero-underline hotkey fallback that requested a full-field or cursor-bounded last-paragraph AI rewrite when pressed with no active suggestions.

Now that on-device Apple Intelligence runs end-to-end with low latency, users who enable an AI backend want AI rewrite suggestions to surface automatically as live underlines alongside Harper lints—as soon as the background check completes—rather than only when manually triggered via `⇧⌘;`.

Alternatives considered:

- Superseding [0017](0017-harper-live-underlines-and-optional-ai-rewrites.md) to replace `harper-core` with the AI backend when AI is enabled: drops instant offline underlines and multi-choice spelling suggestions, and makes all live highlights wait on model latency or availability.
- Letting AI spans replace overlapping Harper underlines once AI finishes: discards fast, deterministic spelling choices and causes underlines to jump or change category mid-edit after the user has already seen them.
- Keeping [0015](0015-hotkey-keyboard-correction-workflow.md)'s zero-underline full-field/last-paragraph AI rewrite fallback: duplicates the live background AI check and surprises users pressing `⇧⌘;` after resolving all suggestions.

## Decision

Keep `harper-core` always on for immediate offline live underlines ([0017](0017-harper-live-underlines-and-optional-ai-rewrites.md)), and amend [0017](0017-harper-live-underlines-and-optional-ai-rewrites.md) and [0015](0015-hotkey-keyboard-correction-workflow.md) as follows:

- **Parallel background AI checks:** Whenever an AI backend (`Claude` or `Apple Intelligence`) is enabled, run it asynchronously in parallel with `harper-core` after the active-editor debounce pause. Harper underlines appear immediately without waiting for AI; AI rewrite spans merge into the live overlay as soon as the background response arrives.
- **Non-overlapping merge (Harper wins overlaps):** Keep all existing Harper underlines on overlapping spans, and add AI rewrite underlines only for spans that do not overlap an active Harper underline. AI rewrite spans render with the green `Clarity` underline category and open `FixPanel` with the `AI Rewrite` badge and inline word-level diff when selected via pointer or hotkey.
- **Non-disruptive stale and large-rewrite handling:** Drop AI responses whose checked text is stale (superseded by an edit, focus loss, app switch, or backend change). Drop background `LargeRewrite` (`>30%`) results silently instead of auto-opening a Fallback `FixPanel` while the user is typing.
- **Updated `⇧⌘;` hotkey priority ([0015](0015-hotkey-keyboard-correction-workflow.md)):**
  1. Non-empty text selection → request an inline AI rewrite of the selection (when an AI backend is enabled) and immediately open `FixPanel` in a compact generating/loading state anchored to the selection (cancellable via `Esc` or `[×]`), transitioning in place to the rewrite variants once ready. Automatic background live AI checks remain silent until non-overlapping underlines are ready.
  2. No selection and active underlines exist → enter hotkey-activated keyboard correction mode stepping through all active live underlines (both Harper lints and AI rewrites) in document order.
  3. No selection and no active underlines remain → do nothing (no full-field or cursor-bounded last-paragraph AI rewrite fallback).
- **Graceful degradation when `aiBackend` is `None`:** Unset/`None` dispatches no background or selection AI requests, skips prewarming, and shows no AI rewrite underlines or badges while live `harper-core` underlines, Fix Panel suggestions, and hotkey underline navigation work normally ([0012](0012-three-state-ai-backend-selection.md), [0016](0016-omit-ai-disabled-status-indicator.md)). Switching `aiBackend` cancels any in-flight AI check and removes AI rewrite underlines (switching to `None`) without disrupting live Harper underlines.

## Consequences

- Users with `Claude` or `Apple Intelligence` enabled see instant Harper underlines first and non-overlapping AI rewrite underlines appear automatically as soon as ready, using the same pointer and keyboard interaction model.
- Existing Harper spelling choices and lints stay stable on overlapping spans when AI finishes.
- Pressing `⇧⌘;` with no selection cleanly cycles through both Harper and AI underlines and is a predictable no-op once all suggestions are resolved; explicit selection rewrites remain available on `⇧⌘;`.
- Background `LargeRewrite` results never interrupt typing with unsolicited popups.
