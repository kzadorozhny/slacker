# 0007: Run the `NSURLSession` gateway on Tokio instead of a blocking worker thread

- **Date:** 2026-12-26
- **Amends:** [0003](0003-nsurlsession-gateway.md): execution model (Tokio async instead of blocking worker thread and dispatch semaphore)
- **Required by:** [0008](0008-model-backend-abstraction.md)
- **Related:** [0004](0004-rust-and-nsh-for-further-ui.md), [0006](0006-rich-draft-caret-keys-and-fix-panel.md), [0012](0012-three-state-ai-backend-selection.md), [design.md](../design.md)

## Context

[0003](0003-nsurlsession-gateway.md) chose macOS `NSURLSession` on a dedicated worker thread blocked on a dispatch semaphore specifically to avoid adding an async runtime.

What changed since [0003](0003-nsurlsession-gateway.md): [0006](0006-rich-draft-caret-keys-and-fix-panel.md) piloted NSH (per [0004](0004-rust-and-nsh-for-further-ui.md)), and `nsh-engine` already depends on `tokio` in `Cargo.lock` (creating a small multi-threaded Tokio runtime on first use). Because Tokio is already in the dependency graph and binary, blocking a dedicated OS thread on a dispatch semaphore no longer saves a runtime dependency, while making timeout cancellation, retry backoff, and `apiKeyHelper` subprocess timeout handling harder to compose cleanly.

Alternatives considered:

- Keep a dedicated OS thread and dispatch semaphore per [0003](0003-nsurlsession-gateway.md): avoids naming `tokio` directly in `crates/slacker/Cargo.toml`, but duplicates concurrency/timeout plumbing alongside the Tokio runtime NSH already links.
- Replace `NSURLSession` with a Rust HTTP/TLS client (`reqwest`, `hyper`, etc.): loses automatic macOS system proxy resolution and Keychain custom root certificate trust, which [0003](0003-nsurlsession-gateway.md) still requires.

## Decision

For `slacker-73p`, keep [0003](0003-nsurlsession-gateway.md)'s choice of `NSURLSession`, macOS Keychain TLS trust, user-level `~/.claude/settings.json` credentials, `/bin/sh -c` `apiKeyHelper` execution, 10 s helper timeout with process-group kill, 30 s end-to-end budget, and token redaction/zeroization, and amend only its execution model:

- Implement `Gateway::fix` as an `async fn` running on Tokio (reusing the runtime ecosystem already pulled in by NSH).
- Bridge `NSURLSession::dataTaskWithRequest_completionHandler` to async via `tokio::sync::oneshot` instead of a blocking dispatch semaphore, canceling the `NSURLSessionDataTask` on drop if the future is cancelled.
- Enforce the 30 s end-to-end budget with `tokio::time::timeout`, retry `429`/`529`/`5xx` backoff with `tokio::time::sleep`, and run `apiKeyHelper` via `tokio::process::Command` with bounded pipe draining and an RAII process-group kill guard.

## Consequences

- No extra async runtime is added beyond the `tokio` crate already linked via NSH; `crates/slacker` declares only the minimal `tokio` features it uses (`io-util`, `macros`, `process`, `rt`, `sync`, `time`).
- System proxy settings, Keychain TLS trust, and zero disk persistence (via `ephemeralSessionConfiguration`) remain intact.
- Dropping a timed-out `Gateway::fix` future cancels both in-flight `NSURLSessionDataTask`s and helper process groups promptly.
- `block2` completion handlers still cross an `unsafe` FFI boundary and are tested against a local `127.0.0.1` stub listener.
