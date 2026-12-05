# Axvel Developer & Agent Guide

## Build, Lint & Test
- Format check: `cargo fmt --all -- --check`
- Lint: `cargo clippy --workspace --all-targets -- -D warnings`
- Test: `cargo test --workspace`

## Workspace Crate Map (Milestone 1)
- `axvel-protocol`: JSON-RPC 2.0 envelopes, method traits, event topics, IDs, hardware DTOs.
- `axvel-ipc`: Cross-platform UDS / Named Pipe transport, NDJSON framing, auth token, server/client.
- `axvel-core`: Paths, layered TOML config, logging, SQLite store actor, blake3 blob store, event log.
- `axvel-inference`: Hardware probe + telemetry, runtime sidecar supervisor, model hub, providers.
- `axvel-code`: Tree-sitter repo map (lean default grammars), ripgrep search, fuzzy `SEARCH/REPLACE` editor.
- `axvel-agent`: Policy rules, tools, progressive skills, MCP host, 3-tier context engine, agent loop.
- `axvel-daemon`: Embeddable daemon service wiring and RPC dispatch.

## Engineering Conventions
- Errors: `thiserror` in library crates; `anyhow` only in binaries.
- Logging: `tracing` for structured diagnostics; never `println!` in libraries.
- Safety: `unsafe_code = "deny"` workspace-wide; any unavoidable FFI module must be platform-gated and include a `// SAFETY:` comment on every `unsafe` block.
- Panics: no `.unwrap()` outside tests (`clippy::unwrap_used = "warn"`).
- Boundaries: keep internal modules decoupled with dedicated `error.rs` and public APIs so crates can be extracted cleanly later.
