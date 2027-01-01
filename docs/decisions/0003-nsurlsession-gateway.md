# 0003: Use `NSURLSession` and Claude Code's user-level credentials

- **Date:** 2026-10-31
- **Amended by:** [0007](0007-tokio-async-gateway.md): execution model (Tokio async instead of blocking worker thread and dispatch semaphore); [0008](0008-model-backend-abstraction.md): optional on-device Apple Intelligence backend alongside the gateway
- **Related:** [0012](0012-three-state-ai-backend-selection.md), [design.md](../design.md), [settings.md](../specs/ui/settings.md)

## Context

Slacker sends text to an Anthropic-compatible LLM gateway. Users may run behind TLS-inspecting proxies with custom root certificates in the macOS Keychain, and already have gateway URLs and credential helpers configured for Claude Code.

## Decision

- Use macOS `NSURLSession` (via `objc2-foundation`, `block2`, `dispatch2`) on a dedicated worker thread instead of a Rust HTTP/TLS stack or async runtime.
- Read gateway URL, model (`env.ANTHROPIC_DEFAULT_HAIKU_MODEL`), and credentials (`apiKeyHelper` first) from user-level `~/.claude/settings.json` only, ignoring project-level and managed settings.
- Run `apiKeyHelper` via `/bin/sh -c` with an explicit `PATH` (`~/.local/bin` + `/etc/paths` + `/etc/paths.d/*`) rather than `zsh -lc` (which does not read `.zshrc` in non-interactive login shells), with a 10 s timeout and process-group kill.
- Enforce a 30 s end-to-end budget, redact/zeroize tokens in memory, and never store tokens on disk.

## Consequences

- System proxy and Keychain TLS trust work out of the box, and the release binary stays small with no async runtime.
- Slacker has no credential UI or config file of its own.
- `block2` completion handlers and dispatch semaphores require careful `unsafe` boundaries and unit tests against a local `127.0.0.1` stub.
