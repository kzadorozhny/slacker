# Slacker Design

Slacker is a macOS menu bar app (Rust, `objc2`) that fixes typos and grammar in text you are writing in other apps, primarily Slack replies. It sends the text through a shared async model backend (defaulting to the gateway Claude Code already uses, with optional on-device Apple Intelligence on macOS 26+ per [0008](decisions/0008-model-backend-abstraction.md)) and writes the corrected text back.

## Behavior

- The status item and its menu are joined by a non-activating floating fix panel (piloting NSH `AppView` in a Slacker-owned `NSPanel`, per [0004](decisions/0004-rust-and-nsh-for-further-ui.md) and [0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)) used for fallback and review cases.
- Every app is off by default; you opt in per app from the menu.
- Each check is one LLM call that you trigger yourself.
- Gateway address and credentials come from your existing user-level Claude Code settings, so Slacker has no credentials or config file of its own to manage; on macOS 26+, Apple Intelligence provides an optional on-device alternative (per [0008](decisions/0008-model-backend-abstraction.md)).

## How a check works

1. You press `⌃⌥G` in an enabled app (global hotkey per [0002](decisions/0002-carbon-hotkey.md)).
2. Slacker reads the frontmost app from `NSWorkspace` (system-wide `AXFocusedApplication` returned nothing in testing) and ignores the keypress unless that bundle ID is enabled.
3. It reads `AXFocusedUIElement` and walks down (depth-limited) to the first `AXTextArea` or `AXTextField`, refusing any field with subrole `AXSecureTextField` (and ignoring Slack's `AXSearchField`).
4. **Electron preparation:** Slacker sets `AXManualAccessibility = true` on an enabled Electron app once per running instance (when enabled or when it becomes frontmost), not on the keypress. A keypress before the field appears does nothing, and the menu shows `Preparing` while it waits.
5. **Reading & rich-content check** (measured in [slack-composer.md](findings/slack-composer.md)):
   - For Slack (and similar rich Electron composers), Slacker reads the composer's AX tree without selecting text or touching the clipboard.
   - An empty composer reads `"\n"` and is treated as empty.
   - A draft is considered **plain** only when every paragraph is an `AXGroup` holding a single `AXStaticText` (with no quote level or block class) or an `AXEmptyGroup` (blank line).
   - **Plain draft:** paragraphs are read from the tree (preserving blank lines, which `AXValue` hides) and sent to the worker thread.
   - **Rich draft (per [0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)):** do not overwrite with `AXValue` (which flattens mentions, emoji, links, and formatting). Apply minimal localized diff hunks in place via AX text-marker collapsed caret + `CGEvent` backspaces and Unicode text (`caret-keys`), guarding mention nodes and embedded objects (`U+FFFC`); route blocked or failed edits to the non-activating floating fix panel.
   - **Partial selection:** open case for the whole-value write path.
6. **LLM call:** runs through `FixBackend::fix` as an async Tokio task that receives only the text, bounded by a 30 s `tokio::time::timeout` budget (per [0007](decisions/0007-tokio-async-gateway.md) and [0008](decisions/0008-model-backend-abstraction.md)). When Apple Intelligence is selected, Slacker calls `prewarm()` on activation/switch so the first check is responsive. A second keypress while a check is in flight is ignored.
7. **Writing back (plain draft per [0001](decisions/0001-plain-draft-write-only.md), rich draft per [0006](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)):**
   - AX elements stay on the main thread.
   - Before writing, Slacker checks that the target app is frontmost (waiting if needed) and re-reads the text to confirm nothing changed mid-flight; on a mismatch it routes the result to the non-activating floating fix panel (with explicit Copy / Dismiss) instead of overwriting the field or clipboard.
   - If the response is empty, truncated, or identical to the input, Slacker writes nothing. If `large_rewrite` is true (>30% word-level edit distance), Slacker routes the result to the non-activating floating fix panel instead of overwriting the field or clipboard.
   - For **plain drafts**, Slacker writes the corrected paragraphs through `AXValue` joined with `U+2028` (line separator, avoiding the extra empty paragraph Slack inserts for `\n`), polls the AX tree until the new paragraphs settle (~170 ms), and restores the caret in editor offsets (~105 ms). One `⌘Z` restores the original draft, with no visible selection flash.
   - For **rich drafts** in Slack and marker-capable Chromium/Electron editors, Slacker diffs the result into localized hunks and applies each safe hunk via `caret-keys` (collapsed `AXSelectedTextMarkerRange` + `CGEvent` backspaces and Unicode text), preserving formatting, `U+FFFC` emoji, and mentions with no visible selection flash; blocked or failed edits route to the non-activating floating fix panel.

## Menu

- **State line:** `Ready`, `Accessibility permission needed`, `Gateway not configured`, `Preparing` (while an Electron app's text fields come up), `Hotkey unavailable` (when `RegisterEventHotKey` fails), or a waiting state if a check outlives focus.
- **Last-failure line:** short label from `FixError::label()` when the most recent check failed.
- Slacker re-checks Accessibility trust whenever the menu opens, so granting permission needs no restart.
- **"Enable for `<frontmost app>`":** toggles the app you were just using (clicking a status item does not change the frontmost app).
- **Apps submenu:** running apps with checkmarks, plus any enabled app that is not running.
- **Quit:** last item.
- Enabled bundle IDs are stored in `NSUserDefaults`.

## Model backends, LLM gateway, and token refresh

See [0003](decisions/0003-nsurlsession-gateway.md), [0007](decisions/0007-tokio-async-gateway.md), and [0008](decisions/0008-model-backend-abstraction.md) for the rationale.

- **Backend abstraction (`FixBackend`):** closed enum dispatching between `Gateway` (default) and `AppleIntelligence` (macOS 26+ `FoundationModels` with `permissiveContentTransformations` guardrails, paragraph-aware chunking up to `2,500` chars, live availability check, and best-effort `prewarm()` on activation/switch). Both return `Correction { text, large_rewrite }` and `FixError` (with `label()` for the menu bar).
- **Shared prompt & guardrails:** both backends share the same copy-editing rules (fix only typos, spelling mistakes, and grammar errors; preserve meaning, tone, names, numbers, links, formatting, line breaks, and punctuation style; treat user text strictly as data; no preamble, quotes, or explanation). Input is rejected before dispatch if empty/whitespace (`EmptyInput`), empty output maps to `Empty`, `Correction::is_unchanged` identifies no-op responses, and >30% word-level Levenshtein edit distance sets `large_rewrite = true`. The gateway prompt additionally references `<text>` delimiters; the gateway enforces a 4000-character input cap (`TooLong`), `max_tokens = min(len / 2 + 256, 4096)`, and `stop_reason == "max_tokens"` (`Truncated`).

- **Settings:** read user-level `~/.claude/settings.json` (ignoring project-level and managed settings). Stat `mtime` on every check and re-parse if changed.
  - Endpoint: `{env.ANTHROPIC_BASE_URL}/v1/messages`.
  - Model: `env.ANTHROPIC_DEFAULT_HAIKU_MODEL`, with a compiled-in default (`claude-haiku-5-5`) if missing.
  - Credential: `apiKeyHelper` first, then `env.ANTHROPIC_AUTH_TOKEN` / `env.ANTHROPIC_API_KEY` (subject to Claude Code auth precedence).
  - Helper TTL: `CLAUDE_CODE_API_KEY_HELPER_TTL_MS` (string or number), defaulting to 5 minutes.
- **Helper execution:** run on the first check (never at startup) via `tokio::process::Command` invoking `/bin/sh -c` with an explicit `PATH` (`~/.local/bin` + `/etc/paths` + `/etc/paths.d/*`), `HOME` set, cwd `$HOME`, `process_group(0)`, null stdin, drained stdout/stderr, and a 10 s timeout that kills and reaps the process group (including on cancellation).
- **Token hygiene:** `Token` newtype with redacted `Debug`, no `Display` or `Clone`, and `zeroize` on drop. Must be one non-empty line of printable ASCII without whitespace. Never written to disk or logged.
- **HTTP & retries:** non-streaming `POST` via ephemeral `NSURLSession` bridged to async Tokio via `tokio::sync::oneshot` (cancelling the task on drop), with 20 s request/resource timeouts inside a 30 s `tokio::time::timeout` budget. Token sent in both `Authorization: Bearer` and `x-api-key`. On `401`/`403`, re-run the helper once and retry once; on `429`/`529`/`5xx`, one retry with `tokio::time::sleep` backoff inside the deadline.

## Stack and footprint

- Rust (edition 2024) with `objc2`, `objc2-foundation`, `objc2-app-kit`, `objc2-application-services`, `objc2-core-foundation`, `block2`, `libc`, `tokio`, `serde_json`, and `zeroize`.
- Packaged as an `LSUIElement` bundle (no Dock icon).
- HTTP via ephemeral `NSURLSession` bridged to Tokio via `tokio::sync::oneshot` to reuse system proxy and keychain trust while sharing the Tokio runtime already pulled in by NSH.
- Release profile: `opt-level = "z"`, LTO, `panic = "abort"`, `strip = true`.
- Global hotkey via Carbon `RegisterEventHotKey` (`extern "C"`), running under the `NSApplication` / Carbon event loop.
- Build, packaging, signing, and common dev tasks use a virtual Cargo workspace (`crates/slacker` for the app, `crates/multitool` for Rust build/bundle/sign/dev tooling) orchestrated through `mise` (`mise.toml`) rather than shell scripts (see [0005](decisions/0005-mise-and-cargo-build-tooling.md)).

## Open questions

- **Remaining composer probes (`slacker-ufn`):** background whole-value write retest, partial selections with whole-value write, leading/trailing/doubled blank lines, non-BMP emoji, `⌃⌥G` passthrough check, and multi-hunk `caret-keys` undo coalescing and timing in Slack. See [slack-composer.md](findings/slack-composer.md).
- **Hotkey conflicts:** `RegisterEventHotKey` returns status `0` even for system-assigned shortcuts like `⌘Space`, so `Hotkey unavailable` only catches registration failures.

## Related

- [0001: Write only to plain drafts, with no visible selection](decisions/0001-plain-draft-write-only.md)
- [0002: Use Carbon RegisterEventHotKey for the global hotkey](decisions/0002-carbon-hotkey.md)
- [0003: Use NSURLSession and Claude Code's user-level credentials](decisions/0003-nsurlsession-gateway.md)
- [0004: Stay with Rust, and prefer NSH when more UI is needed](decisions/0004-rust-and-nsh-for-further-ui.md)
- [0005: Avoid shell scripts; use mise and Cargo for build tooling](decisions/0005-mise-and-cargo-build-tooling.md)
- [0006: Edit rich drafts with AX caret-keys, and show fallbacks in an NSH floating panel](decisions/0006-rich-draft-caret-keys-and-fix-panel.md)
- [0007: Run the NSURLSession gateway on Tokio instead of a blocking worker thread](decisions/0007-tokio-async-gateway.md)
- [0008: Abstract model backends behind a shared FixBackend enum](decisions/0008-model-backend-abstraction.md)
- [slack-composer.md](findings/slack-composer.md)
