# Snapshot: Slack rich text editor spike (`505399b`)

> **Point-in-time snapshot (2026-11-21).** The `delta-edit` recommendation below was later superseded on 2026-12-19 by the no-visible-selection requirement (`1427019`). See [slack-composer.md](../findings/slack-composer.md) and [0001-plain-draft-write-only.md](../decisions/0001-plain-draft-write-only.md) for the current decision.

This note explains commit `505399b`, which added rich-text inspection and write-back probes to `examples/ax_spike.rs`.

## Background

Slack's composer is a web editor (Quill). On copy it places `public.utf8-plain-text` and a Chromium Pickle blob (`org.chromium.web-custom-data`) on the pasteboard. Inside that blob, `slack/texty` is a Quill Delta JSON list of inserts: mentions are string inserts with a `slackmention` attribute, emoji are object inserts (`slackemoji`), and bold/italic/code are attributes on string inserts.

## Intuition

Edit only the plain runs of the `slack/texty` Delta, repack the Chromium Pickle, and paste it back — leaving protected mention and emoji ops untouched.

```mermaid
flowchart LR
  composer[Slack composer] -->|cmd-A cmd-C| board[Pasteboard]
  board --> delta["slack/texty ops"]
  delta --> edit[Edit plain runs only]
  edit --> board2[Repacked blob]
  board2 -->|cmd-A cmd-V| composer
```

## Code

New subcommands in `examples/ax_spike.rs`, plus `objc2-core-graphics` and pasteboard features in `Cargo.toml`:

- `structure`: dumps the composer AX tree and range/marker attributes.
- `delta`: copies the composer, decodes the Chromium Pickle, and prints each `slack/texty` op.
- `offsets`: selects every word of `AXValue` and compares with `AXSelectedText`.
- `patch` / `patch-keys`: word diff skipping protected spans, then paste or type.
- `delta-edit`: edits plain ops only, repacks the Pickle, verifies pasteboard read-back, and pastes over select-all.
- `menu`: inspects `Edit > Undo/Copy/Paste/Select All` and tests `AXPress` on Paste.

Key events were posted via `.cghidEventTap` with only `⌘` after waiting for `⌃`/`⌥` release, with temporary clipboard items marked `org.nspasteboard.TransientType`.

## Verification (Slack 4.53.292, macOS 26.7.1)

- 5 unit tests passed (word diff, protected-range edge rule, `slackmention` preservation, run splitting, Pickle round-trip).
- `delta`: copy took ~110–160 ms; clipboard restored.
- `offsets`: matched through line 1 and diverged at UTF-16 index 55 (first newline).
- `patch`: synthesised `⌘V` arrived; Slack also removed a trailing `U+FEFF`.
- `delta-edit`: preserved mention ID, both emoji, and bold/italic/code formatting.
- `menu paste`: `AXPress` on `Edit > Paste` landed text in the composer.

## Related

- [slack-composer.md](../findings/slack-composer.md)
- [0001: Write only to plain drafts, with no visible selection](../decisions/0001-plain-draft-write-only.md)
