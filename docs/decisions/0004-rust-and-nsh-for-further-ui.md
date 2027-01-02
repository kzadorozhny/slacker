# 0004: Stay with Rust, and prefer NSH when more UI is needed

- **Date:** 2026-12-25
- **Amended by:** [0009](0009-editor-hotkey-and-live-active-editor.md): commits to the editor window and live active-editor overlays; [0017](0017-harper-live-underlines-and-optional-ai-rewrites.md): adopts `harper-core` for offline local checking
- **Required by:** [0006](0006-rich-draft-caret-keys-and-fix-panel.md), [0010](0010-three-tier-visual-testing-and-ui-crate.md), [0014](0014-ui-spec-contract-and-workflow.md)
- **Related:** [0001](0001-plain-draft-write-only.md), [0005](0005-mise-and-cargo-build-tooling.md), [0007](0007-tokio-async-gateway.md), [0011](0011-workspace-crate-naming.md), [0013](0013-storybook-and-tier3-app-test-hook.md), [design.md](../design.md), [menu-bar.md](../specs/ui/menu-bar.md), [settings.md](../specs/ui/settings.md)

## Context

Slacker's current design is a hotkey-triggered LLM check with a menu-only UI. Feature parity with [Harper Desktop](https://github.com/Automattic/harper/tree/master/harper-desktop), as an all-native app, is a **potential end state, not a commitment**. It would add offline checking with `harper-core` (a Rust library), live underlines, suggestion popups, settings and onboarding. The aim is to keep that path open without building for it now.

Alternatives considered:

- Swift + AppKit: simpler UI for the current design, but makes adding `harper-core` harder.
- [GPUI Kit](https://github.com/longbridge/gpui-kit): draws its own controls and runs the app and its windows.
- AppKit only, long term: more code for settings and popups. Remains the fallback.
- Tauri: web UI, so not native.

## Decision

- Slacker stays a Rust app using `objc2`.
- The menu-only UI uses plain AppKit and does not add [NSH](https://github.com/longbridge/nsh).
- If popups or settings windows are built, NSH is the preferred choice: written in Rust (not TSX) and embedded through `AppView` in windows Slacker owns.
- Accessibility and text-editing code stays independent of the UI layer.

## Consequences

- Adopting `harper-core` or reusing Harper Desktop's Mac code later needs no rewrite.
- Waiting avoids an early dependency on a young library. NSH was at 0.11 on the date above and had not been run for this decision.
- NSH uses native AppKit views and the same `objc2` versions as Slacker, but leaves visual design to the app.
- Adopting NSH would raise the minimums to macOS 14 and Rust 1.97.
- Accessibility and Carbon calls still need `unsafe`.

## Revisit when

Slacker first needs a popup or settings window, which may come from the rich-draft decision (`slacker-0h5`). Before adopting NSH, build one popup and check:

- Clicking it keeps the target app's focus and selection.
- It works over full-screen apps and on a second display.
- VoiceOver can read and activate it.
- Memory use and app size are within limits set before the test.
