# Axvel

[![CI](https://github.com/aryan475m/Axvel/actions/workflows/ci.yml/badge.svg)](https://github.com/aryan475m/Axvel/actions/workflows/ci.yml)

Open-source, local-first agentic coding IDE and autonomous multi-agent workstation built on a Rust daemon-first core (`v0.3.0`).

Axvel decouples all inference, code intelligence, orchestration, process isolation, and persistence into a persistent or embeddable Rust daemon (`axveld`), paired with a thin CLI (`axvel`) and a native Tauri v2 + Svelte 5 desktop shell (`apps/desktop`) communicating over authenticated local IPC (Unix Domain Sockets / Windows Named Pipes) using NDJSON JSON-RPC 2.0.

## Feature Highlights (`v0.3.0`)

- **Multi-Agent DAG Orchestrator (`axvel-orchestrator`):** Persistent SQLite-backed task DAG execution with role-specialized agents, bounded local/cloud inference slot semaphores, and isolated scratch worktree merge coordination.
- **Cross-Platform PTY Terminal (`axvel-exec`):** Native PTY session management (`portable-pty`) with OS process isolation, bounded output ring buffers, and live xterm.js streaming in the desktop shell.
- **LSP Self-Heal Loop (`axvel-lsp`):** Lightweight async Language Server Protocol client pool that collects post-edit compiler/linter diagnostics and supports go-to-definition for automated agent self-repair.
- **Embedded Browser & On-Demand CDP Telemetry (`axvel-browser`):** Native WebView2 / WebKit inspection pane inside Tauri alongside on-demand headless Chromium DevTools Protocol (`chromiumoxide`) console, network, and DOM telemetry with URL safety policies.
- **Local-First Inference & Hardware Telemetry (`axvel-inference`):** Live 1 Hz CPU/GPU/VRAM telemetry (`sysinfo`, `nvml-wrapper`), local runtime sidecar supervision, GGUF model hub, and hybrid local/cloud provider routing.
- **Tree-Sitter Code Engine & Artifacts (`axvel-code`, `axvel-artifacts`, `axvel-hooks`):** Multi-grammar tree-sitter repo map, ripgrep search, fuzzy `SEARCH/REPLACE` patching, BLAKE3-deduplicated artifact versioning with anchored review comments, and JSON stdin/stdout lifecycle hooks.

## Workspace Architecture

### Crates

| Crate | Responsibility |
| --- | --- |
| `axvel-protocol` | JSON-RPC 2.0 wire envelopes, typed method traits, event topics, prefixed IDs, and hardware/browser DTOs |
| `axvel-ipc` | Cross-platform UDS / Named Pipe transport, NDJSON framing, token auth, and RPC server/client |
| `axvel-core` | Platform paths, layered TOML config, structured `tracing` logs, SQLite store actor, BLAKE3 blob store, and event log |
| `axvel-inference` | Hardware probing, live 1 Hz telemetry, inference providers, sidecar supervisor, and GGUF model hub |
| `axvel-code` | Tree-sitter repo map, ripgrep search, and forgiving `SEARCH/REPLACE` editor |
| `axvel-agent` | Policy rules, fixed tools, progressive skills, MCP host, 3-tier context engine, and multi-turn agent loop |
| `axvel-exec` | Cross-platform PTY management (`portable-pty`), ring buffer capture, and OS process isolation |
| `axvel-lsp` | Lightweight async LSP client pool, post-edit diagnostics collector, and go-to-definition |
| `axvel-orchestrator` | Persistent Task DAG engine, role-specialized agents, inference slot semaphore, and worktree merges |
| `axvel-artifacts` | Versioned BLAKE3-deduplicated artifact storage and anchored inline review comments |
| `axvel-hooks` | External lifecycle hooks configuration and JSON stdin/stdout runner |
| `axvel-browser` | Headless CDP (`chromiumoxide`) automation, system browser discovery, URL safety policy, and telemetry |
| `axvel-daemon` | Embeddable daemon service wiring, catalog, git helpers, and JSON-RPC 2.0 dispatch |

### Applications

| Path | Binary / App | Description |
| --- | --- | --- |
| `apps/axveld` | `axveld` | Persistent local daemon serving authenticated JSON-RPC 2.0 over UDS / Named Pipes |
| `apps/axvel` | `axvel` | Thin local CLI client (supports `--ephemeral` in-process daemon mode) |
| `apps/desktop` | `Axvel` | Tauri v2 (`src-tauri`) + Svelte 5 (`ui/`) desktop IDE shell |

## Quick Start

### Prerequisites

- **Rust:** Toolchain pinned via `rust-toolchain.toml` (`1.100.1` / `stable` with `rustfmt` and `clippy`).
- **Node.js:** Node 22+ with `npm`.
- **Ubuntu Linux system libraries (required for Tauri v2):**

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

### Development (Windows & Ubuntu Linux)

1. Install desktop UI dependencies:

```bash
npm --prefix apps/desktop/ui ci
```

2. Run frontend type-checks and build (required before `cargo` workspace checks on a clean checkout):

```bash
npm --prefix apps/desktop/ui run check
npm --prefix apps/desktop/ui run build
```

3. Launch the Tauri desktop app in development mode:

```bash
npm --prefix apps/desktop run dev
```

Or run the Rust daemon/CLI directly:

```bash
cargo run -p axveld
cargo run -p axvel -- --help
```

### Verification & Release Builds

Run the full workspace lint, format, and test suite:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Build native release installers and binaries:

```bash
# Desktop bundles (.msi / .exe NSIS on Windows; .deb / .AppImage on Ubuntu)
npm --prefix apps/desktop run build

# Standalone Rust daemon & CLI release binaries
cargo build --release -p axveld -p axvel
```

See [docs/blueprint.md](docs/blueprint.md) for the architecture decisions, IPC schemas, and phased implementation plan.

## License

Dual-licensed under [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT).
