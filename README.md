# Axvel

[![CI](https://github.com/aryan475m/Axvel/actions/workflows/ci.yml/badge.svg)](https://github.com/aryan475m/Axvel/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/aryan475m/Axvel)](https://github.com/aryan475m/Axvel/releases/latest)
[![License](https://img.shields.io/badge/license-Apache--2.0%20OR%20MIT-blue.svg)](LICENSE-MIT)

Axvel (`v1.0.0`) is a local-first, zero-telemetry, open-source agentic coding IDE and multi-agent workstation built with Rust and Tauri v2.

Axvel decouples all inference, code intelligence, orchestration, process isolation, and persistence into a persistent or embeddable Rust daemon (`axveld`), paired with a thin CLI (`axvel`) and a native Tauri v2 + Svelte 5 desktop shell (`apps/desktop`) communicating over authenticated local IPC (Unix Domain Sockets / Windows Named Pipes) or authenticated WebSocket JSON-RPC 2.0.

## Feature Highlights

- **Multi-Agent DAG Orchestrator (`axvel-orchestrator`, `axvel-lsp`, `axvel-hooks`):** Persistent SQLite-backed task DAG execution with Planner, Coder, Reviewer, and Debugger roles, bounded local/cloud inference slot semaphores, an async LSP post-edit diagnostics self-heal loop, and JSON stdin/stdout lifecycle hooks.
- **Embedded Browser & CDP Inspection (`axvel-browser`):** Native WebView2 / WebKit inspection tab inside Tauri alongside on-demand headless Chromium DevTools Protocol (`chromiumoxide`) console, network, and DOM telemetry with URL safety policies.
- **MCP & Skills Manager (`axvel-agent`):** Dedicated management UI for MCP servers and progressive skills featuring lazy 2-tier token-efficient tool loading, `/` composer autocomplete, and Windows `.cmd` shim support.
- **Multi-Workspace (`Ctrl+K`) & Git Worktree Management:** Instant workspace switching with normalized path deduplication and integrated Git worktree creation, switching, and cleanup.
- **Authenticated Remote Daemon Mode:** Run `axveld --listen 127.0.0.1:7744` with bearer token authentication, an unauthenticated `/health` probe, and a built-in Local/Remote connection switcher in the desktop app (designed for SSH tunnels and private tailnets).
- **Signed Auto-Updates:** Signature-verified automatic updates via Tauri v2 updater and GitHub Releases (`latest.json`), controllable from **Settings → Updates**.
- **Local-First Inference, PTY Terminal & Code Engine (`axvel-inference`, `axvel-exec`, `axvel-code`, `axvel-artifacts`):** Live 1 Hz CPU/GPU/VRAM telemetry, GGUF model hub & hybrid local/cloud routing, cross-platform xterm.js PTY terminal with OS process isolation, tree-sitter repo map, ripgrep search, fuzzy `SEARCH/REPLACE` editor, and BLAKE3-deduplicated artifact review.

## Download / Install

Prebuilt release binaries and installers are published on [GitHub Releases](https://github.com/aryan475m/Axvel/releases/latest):

- **Windows (`x86_64`):** NSIS installer (`.exe`), MSI installer (`.msi`), and standalone executable (`axvel-v1.0.0-x86_64-windows-standalone.exe`).
- **Linux (`x86_64`):** AppImage (`.AppImage`) and Debian package (`.deb`).

Desktop releases verify updater signatures automatically using the embedded public key in [`tauri.conf.json`](apps/desktop/src-tauri/tauri.conf.json).

## Remote Daemon Quickstart

Start `axveld` on a remote workstation or build server with an authenticated WebSocket listener (loopback by default):

```bash
axveld --listen 127.0.0.1:7744
```

`axveld` prints the generated bearer token to stderr on startup (or you can provide one via `--token` / `AXVEL_DAEMON_TOKEN`). Forward the port over SSH from your local machine:

```bash
ssh -N -L 7744:127.0.0.1:7744 user@remote-host
```

Then switch to **Remote** in the Axvel desktop connection bar and connect to `ws://127.0.0.1:7744` with your bearer token.

## Workspace Architecture

### Crates

| Crate | Responsibility |
| --- | --- |
| `axvel-protocol` | JSON-RPC 2.0 wire envelopes, typed method traits, event topics, prefixed IDs, and hardware/browser DTOs |
| `axvel-ipc` | Cross-platform UDS / Named Pipe transport, authenticated WebSocket server + `/health` probe, NDJSON framing, and RPC client |
| `axvel-core` | Platform paths, layered TOML config, structured `tracing` logs, SQLite store actor, BLAKE3 blob store, and event log |
| `axvel-inference` | Hardware probing, live 1 Hz telemetry, inference providers, sidecar supervisor, and GGUF model hub |
| `axvel-code` | Tree-sitter repo map, ripgrep search, and forgiving `SEARCH/REPLACE` editor |
| `axvel-agent` | Policy rules, fixed tools, progressive skills, MCP host, lazy 2-tier tool loading, 3-tier context engine, and multi-turn agent loop |
| `axvel-exec` | Cross-platform PTY management (`portable-pty`), ring buffer capture, and OS process isolation |
| `axvel-lsp` | Lightweight async LSP client pool, post-edit diagnostics collector, and go-to-definition |
| `axvel-orchestrator` | Persistent Task DAG engine, role-specialized agents, inference slot semaphore, and worktree merges |
| `axvel-artifacts` | Versioned BLAKE3-deduplicated artifact storage and anchored inline review comments |
| `axvel-hooks` | External lifecycle hooks configuration and JSON stdin/stdout runner |
| `axvel-browser` | Headless CDP (`chromiumoxide`) automation, system browser discovery, URL safety policy, and telemetry |
| `axvel-daemon` | Embeddable daemon service wiring, catalog, git/worktree helpers, and JSON-RPC 2.0 dispatch |

### Applications

| Path | Binary / App | Description |
| --- | --- | --- |
| `apps/axveld` | `axveld` | Persistent daemon serving authenticated JSON-RPC 2.0 over UDS / Named Pipes and optional `--listen` WebSocket mode |
| `apps/axvel` | `axvel` | Thin local CLI client (supports `--ephemeral` in-process daemon mode) |
| `apps/desktop` | `Axvel` | Tauri v2 (`src-tauri`) + Svelte 5 (`ui/`) desktop IDE shell |

## Build from Source

### Prerequisites

- **Rust:** Toolchain pinned via `rust-toolchain.toml` (`1.100.1` with `rustfmt` and `clippy`).
- **Node.js:** Node 22+ with `npm`.
- **Windows:** Visual Studio Build Tools (MSVC C++ toolchain) and WebView2 Runtime (preinstalled on Windows 10/11).
- **Ubuntu Linux (22.04+):** Install Tauri v2 system dependencies:

```bash
sudo apt-get update
sudo apt-get install -y \
  libwebkit2gtk-4.1-dev \
  libappindicator3-dev \
  librsvg2-dev \
  patchelf \
  libssl-dev \
  pkg-config \
  libdbus-1-dev \
  libsecret-1-dev
```

### Build & Run

1. Install desktop UI dependencies:

```bash
npm --prefix apps/desktop/ui ci
```

2. Run frontend type-checks and build the static bundle (required before `cargo` workspace checks on a clean checkout):

```bash
npm --prefix apps/desktop/ui run check
npm --prefix apps/desktop/ui run build
```

3. Launch the Tauri desktop app in development mode:

```bash
npm --prefix apps/desktop run dev
```

Or run the Rust daemon and CLI directly:

```bash
cargo run -p axveld
cargo run -p axvel -- --help
```

### Verification & Release Bundles

Run all local verification checks:

```bash
npm --prefix apps/desktop/ui run check
npm --prefix apps/desktop/ui run build
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Build native release installers and standalone binaries:

```bash
# Desktop bundles (.msi / .exe NSIS on Windows; .deb / .AppImage on Ubuntu)
npm --prefix apps/desktop run build

# Standalone Rust daemon & CLI release binaries
cargo build --release -p axveld -p axvel
```

See [docs/blueprint.md](docs/blueprint.md) for architecture decisions, IPC schemas, and the phased implementation plan, and [CHANGELOG.md](CHANGELOG.md) for release history.

## License

Dual-licensed under [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT).
