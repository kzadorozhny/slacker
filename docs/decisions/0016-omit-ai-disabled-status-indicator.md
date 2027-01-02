# 0016: Omit AI-disabled status indicators in the menu bar and Settings

- **Date:** 2027-01-01
- **Amends:** [0012](0012-three-state-ai-backend-selection.md): omit AI-disabled status indicators in the menu bar and Settings when `None` is selected
- **Related:** [0008](0008-model-backend-abstraction.md), [0009](0009-editor-hotkey-and-live-active-editor.md), [0015](0015-hotkey-keyboard-correction-workflow.md), [0017](0017-harper-live-underlines-and-optional-ai-rewrites.md), [0019](0019-live-ai-rewrite-underlines-alongside-harper.md), [design.md](../design.md), [menu-bar.md](../specs/ui/menu-bar.md), [settings.md](../specs/ui/settings.md)

## Context

[0012](0012-three-state-ai-backend-selection.md) modeled the AI backend preference as three states (`None`, `Claude`, `Apple Intelligence (On-Device)`), defaulting to `None`, and specified that selecting `None` both disables AI checks and shows a lightweight disabled status in Settings and the menu bar (with the menu bar status line opening Settings → `Model / Backend`).

Two UI changes since [0012](0012-three-state-ai-backend-selection.md) make that disabled indicator redundant:

- The Settings → `Model / Backend` selector (`slacker-qfy`, `slacker-fgz`) already shows directly when `None` (AI disabled) is selected, so an extra disabled status banner adds duplicate chrome.
- In the menu bar (`slacker-2tj`), running with AI set to `None` is an intentional local-only checking mode ([0015](0015-hotkey-keyboard-correction-workflow.md)), not an error or missing setup state; surfacing an AI-disabled status line or backend-configuration warning in the default mode adds noise and expands the menu bar state set unnecessarily.

Alternatives considered:

- Keeping a clickable AI-disabled status line in the menu bar (as in [0012](0012-three-state-ai-backend-selection.md)): treats the default local-only mode like a problem needing attention and complicates the menu bar status states.
- Showing provider issues (`Claude not configured`, `Apple Intelligence unavailable`) while `None` is selected: reports irrelevant backend errors when the user has opted out of AI.
- Adding an extra AI-disabled banner in Settings → `Model / Backend`: duplicates the active `None` selection already visible in the 3-state control.

## Decision

Keep [0012](0012-three-state-ai-backend-selection.md)'s 3-state AI backend preference (defaulting to `None`), `claude` terminology, active-provider routing/prewarming/availability re-checks, and the core disablement rule:

- When `None` is selected, disable AI checks across both live active-editor checking and the standalone editor window: dispatch no backend requests, skip model prewarming, and clear active AI suggestions and underlines while operating as a local-only checker ([0015](0015-hotkey-keyboard-correction-workflow.md)).

Amend [0012](0012-three-state-ai-backend-selection.md) by deleting the requirement to show a lightweight disabled status in Settings and the menu bar (and the clickable AI-disabled menu bar line opening Settings → `Model / Backend`):

- **Menu bar:** When `None` is selected, display no AI-disabled status line, no needs-attention icon, and no backend-issue indicators—show normal `Ready` (or `Accessibility permission needed` / `Highlights unavailable` when applicable). Display backend notices (`Claude not configured`, `Apple Intelligence unavailable`) and the needs-attention icon only when `Claude` or `Apple Intelligence` is actively selected and unconfigured or unavailable (clicking those notices opens Settings → `Model / Backend`).
- **Settings:** Rely on the 3-state selector in `Model / Backend` itself to show that AI is disabled (`None`), without adding a separate disabled status banner.

## Consequences

- The default `None` state presents a clean `Ready` menu bar presence with zero false warnings while local offline checking runs normally.
- Settings → `Model / Backend` stays uncluttered without duplicating the selected state in a separate banner.
- Backend configuration and availability notices surface only when the user has explicitly selected a provider, preserving [0012](0012-three-state-ai-backend-selection.md)'s opt-in AI and zero-inference guarantees when `None` is active.
