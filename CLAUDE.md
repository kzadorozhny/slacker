# Slacker

macOS menu bar app (Rust, objc2) that fixes typos and grammar in other apps' text fields.
Design and build intake list: https://app.notion.com/p/40a9532a1f86809ba7d7d47baf3a5347

## Checks

Run all of these before handing back code.

```bash
cargo fmt
cargo clippy --all-targets --all-features -- -D warnings
cargo test
```

Lints are configured once in `[lints]` in `Cargo.toml` and `clippy.toml`. Fix a lint rather than
silencing it; when a lint is wrong for one item, use `#[expect(clippy::name, reason = "...")]` on
the narrowest item. Never add `#![deny(warnings)]`.

## Conventions

This is application code: prefer concrete types, `anyhow`-style errors and no speculative
generality. Rust style follows the `beautiful-rust:rust-best-practices` skill.
