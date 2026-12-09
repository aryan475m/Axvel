# Changelog

All notable changes to Axvel are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] - 2026-12-09

First public `v1.0.0` release of Axvel, completing Milestone 4 on top of the daemon-first Rust core and Tauri v2 + Svelte 5 desktop IDE.

### Added Since v0.4.0 (Milestone 4)

- **Authenticated Remote Daemon Mode (`axveld --listen`, `axvel-ipc`, Desktop UI):**
  - Added `--listen [ADDR]` (defaults to `127.0.0.1:7744`), `--token` / `AXVEL_DAEMON_TOKEN`, and `--allow-remote` flags to `axveld`.
  - Added authenticated WebSocket JSON-RPC 2.0 server (`WsServer`) with bearer token verification, loopback safety guards, and an unauthenticated `GET /health` endpoint reporting `daemon_version`, `host_os`, `host_arch`, and `uptime_secs`.
  - Added a Local/Remote daemon connection switcher and profile configuration in the desktop UI for SSH-tunneled or private-network remote workstations.
- **Multi-Workspace (`Ctrl+K`) & Git Worktree Management:**
  - Added fast multi-workspace switching (`Ctrl+K`) with normalized path deduplication across repositories.
  - Added integrated Git worktree creation, switching, dirty-worktree force delete, and scratch worktree cleanup in the desktop workbench and daemon RPC layer.
- **MCP & Skills Manager UI & Token-Efficient Loading:**
  - Added dedicated UI for managing MCP servers and progressive skills with live tool/skill discovery.
  - Implemented lazy 2-tier tool loading to keep prompt token overhead minimal, `/` composer autocomplete for skills/commands, and Windows `.cmd` shim resolution for local MCP servers.
- **Version Synchronization:**
  - Unified workspace crates, `axveld` `/health`, `axvel`, `tauri.conf.json`, and the desktop UI Settings → Updates panel on `1.0.0`.

### Platform Summary (Milestones 1–4)

- **Milestone 1 — Daemon-First Core & Local Inference:**
  - Cross-platform UDS / Named Pipe NDJSON JSON-RPC 2.0 transport (`axvel-ipc`, `axvel-protocol`).
  - SQLite actor store, BLAKE3 content-addressed blob store, layered TOML config, and structured `tracing` logs (`axvel-core`).
  - Hardware probing, live 1 Hz CPU/GPU/VRAM telemetry, runtime sidecar supervisor, GGUF model hub, and hybrid local/cloud provider routing (`axvel-inference`).
  - Multi-grammar tree-sitter repo map, ripgrep search, forgiving `SEARCH/REPLACE` editor (`axvel-code`), policy-gated agent loop, and 3-tier context engine (`axvel-agent`).
- **Milestone 2 — Multi-Agent Orchestrator, PTY, LSP & Frameless Desktop Shell:**
  - Persistent SQLite-backed task DAG orchestrator with Planner / Coder / Reviewer / Debugger roles and bounded inference slot semaphores (`axvel-orchestrator`).
  - Cross-platform `portable-pty` terminal with OS process isolation (Windows Job Objects / Linux process group cleanup) and integrated xterm.js tab (`axvel-exec`).
  - Async LSP diagnostics self-heal loop (`axvel-lsp`), external JSON lifecycle hooks (`axvel-hooks`), and BLAKE3-deduplicated artifact review with anchored comments (`axvel-artifacts`).
  - Frameless obsidian Tauri v2 + Svelte 5 desktop IDE with two-column diff review, quick open, searchable model picker, and token usage tracking.
- **Milestone 3 — Embedded Browser, On-Demand CDP Telemetry & CI/CD:**
  - Native WebView2 / WebKit inspection tab inside Tauri paired with on-demand headless Chromium DevTools Protocol console, network, and DOM inspection (`axvel-browser`).
  - GitHub Actions CI and multi-platform release workflows for Windows (`.exe` NSIS, `.msi`, standalone `.exe`) and Ubuntu Linux (`.AppImage`, `.deb`).
- **v0.4.0 — Signed Auto-Updater:**
  - Signature-verified automatic updates via `tauri-plugin-updater` and GitHub Releases `latest.json` with in-app **Settings → Updates** controls.
