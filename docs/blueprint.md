# Axvel — Milestone 0: Architecture Review, ADRs & Implementation Plan

> Status: **Approved 2026-12-05 (with adjustments)** · Date: 2026-12-05 · Target workspace: `c:\work\Axvel`

---

## 1. Critical review of the spec (what changes and why)

The spec holds up well overall. Below are the places where following it literally would cause bugs, slowness, or legal or ToS risk, and what I recommend doing instead.

| # | Spec item | Problem | Recommendation |
|---|---|---|---|
| R1 | "Manifest of Pointers + AST Repo Map in the frozen prefix" | The repo map changes every time a file changes. If the map sits in the prefix, every edit **invalidates the KV cache**, which is exactly what the 3-tier layout is meant to avoid. | **Snapshot the repo map** at session start and again at each compaction. Changes made in between go into the *tail* as a short "Repo delta since snapshot" note. The Skills/MCP manifest is snapshotted the same way. |
| R2 | "Load MCP tool schemas on demand" | With native function calling, the `tools[]` array is rendered **before** the system prompt in nearly every chat template, so changing it also breaks the cache. | A **fixed, stable tool set**: about 12 core tools plus 3 meta-tools (`load_skill`, `describe_tool`, `call_tool`). An MCP tool's schema enters the *tail* through `describe_tool`, and the tool runs through `call_tool{name,args}`. On local backends, a **per-request grammar** (which does not affect the KV cache) constrains `args` to the schema that was just described. |
| R3 | "OpenVINO GenAI sidecar" | OpenVINO GenAI is a *library* and has no OpenAI-compatible server of its own. | Use **OpenVINO Model Server (OVMS)** as the sidecar. It is built on GenAI, provides an OpenAI-compatible `/v3/chat/completions` with continuous batching, and supports Arc iGPU/dGPU/NPU. Its grammar and tool-call support is weaker than llama.cpp's, so it gets the tolerant tool-call parser plus a bounded repair-retry. |
| R4 | "Embedded Chromium preview" in Tauri | The Tauri webview is WebView2 on Windows but WebKit on macOS and Linux, so it is not Chromium everywhere. | The preview pane shows a **CDP screencast** (`Page.startScreencast`) from the managed Chromium, drawn on a canvas with input forwarded back. It looks and behaves the same on every OS, and it is exactly what the agent sees. |
| R5 | "Download Chromium" | Chrome-for-Testing is Google-branded. | Order of preference: (1) attach to a Chromium-based browser **the user has already installed**, (2) do a managed, user-confirmed download of **open-source Chromium snapshot builds**. Axvel never bundles a browser in its installer. |
| R6 | Per-turn snapshots "with lightweight Git refs" | Writing refs into the user's repo pollutes their `.git` and index, and the approach fails for folders that aren't git repos. | Use a **shadow git repo** per workspace at `~/.axvel/checkpoints/<ws-hash>.git` (separate `GIT_DIR`, work-tree = workspace, the workspace's `.gitignore` respected, size caps). It works without git, never touches the user's index, and snapshots are incremental through the stat cache. |
| R7 | Colab companion | Colab's terms limit some proxy and remote-use patterns. | Ship it only as an opt-in, clearly labeled **user-run notebook template** with a disclaimer, off by default. The docs point first to Modal, RunPod, or Kaggle-style endpoints. Axvel never automates a login or a tunnel. |
| R8 | "One persistent server + shared KV slots" *or* two-tier | You need both, and the scheduler has to be aware of slots. | One `llama-server` with `--parallel N --kv-unified --cache-reuse`, plus `id_slot` pinning per agent so every sub-agent reuses its own prefix. A **global inference semaphore** equal to the slot count, so the DAG scheduler cannot overcommit RAM. The optional second tier is a small router model (a 1.5–4B model in its own small server or a CPU slot) for compaction, search triage, and titles. |
| R9 | Quantized KV / TurboQuant | In llama.cpp, quantizing the V cache requires flash attention, and TurboQuant cache types exist only in forks. | The runtime **feature-probes** the binary (`--help` lists the `--cache-type-*` values) and test-launches it. If the requested profile isn't supported, it falls back in order `turbo* → q8_0/q4_0 → f16` and records the reason in the HUD. TurboQuant is an "experimental channel" in the runtime manifest. |
| R10 | Windows sandboxing | Restricting filesystem access on Windows (AppContainer / restricted tokens) is much harder and weaker than Landlock or Seatbelt. | M2 delivers **Job Objects** (kill-on-close plus CPU/memory limits) and a policy layer that checks paths, with **AppContainer** as opt-in. **WSL2 and Docker** backends cover strong isolation. The HUD states the actual isolation level honestly. |
| R11 | `sqlx` | `sqlx` compile-time checks need a live DB at build time, and it is a heavy dependency. | **`rusqlite` (bundled, WAL)** on a dedicated DB actor thread, with `rusqlite_migration`. Smaller, faster to start, and no async overhead. |
| R12 | Monaco | Monaco is about 5 MB+, and running many diff instances is expensive. | **CodeMirror 6** with `@codemirror/merge`, which handles dozens of light diff views. |

### High-value additions (beyond the spec)
1. **`AGENTS.md` hierarchy.** The root file goes in the frozen prefix. Nested `AGENTS.md` files are disclosed lazily when the agent touches files in that subtree.
2. **Lifecycle hooks.** `SessionStart`, `PreToolUse`, `PostToolUse`, `PreCompact`, `PostEdit`, `Stop`. A hook is an external command that receives JSON on stdin and can return a decision (allow/deny/modify), which allows custom policy, formatting, and notifications.
3. **Headless mode.** `axvel exec "<prompt>" --json --mode direct --approve-policy ci` for CI pipelines and scripting, with NDJSON event output.
4. **Background agent queue.** Persistent task queue. Tasks survive a daemon restart and resume from their last checkpoint.
5. **Lossless event log + reconnect.** Every event has a monotonic `seq`. Clients `subscribe{since_seq}`, so a UI restart loses nothing.
6. **Mock "scripted LLM" provider.** Deterministic, replayable agent-loop tests. This is what makes it possible to test the orchestrator.
7. **Tool-output spill-over.** Large outputs are stored as blobs. The context gets head + tail + a handle, and `read_output(id, range)` pages through the rest, which stops terminal output from flooding the context.
8. **Recall tool.** Compaction keeps the full transcript in SQLite. The summary includes turn-range pointers that `recall` can expand, so compaction is lossy in the prompt but lossless on disk.
9. **OS keychain for secrets** (`keyring` crate). API keys never go into config files.
10. **Signed manifests (deferred to M3).** Minisign manifest signing is deferred to M3 release prep. M1 enforces strict SHA-256 verification on every runtime and model download.
11. **Later (M4):** a local semantic index (llama-server `--embedding`), voice input (whisper.cpp sidecar), a `ratatui` TUI, and screenshot/vision context from the clipboard.

---

## 2. Architecture Decision Records

| ADR | Decision | Alternatives rejected |
|---|---|---|
| 001 Process model | **Daemon-first.** `axveld` owns all state. `axvel` (CLI) and the desktop app are thin clients. `axvel-daemon` is also a library, so `axvel --ephemeral` can run it in-process. | Logic in the GUI process (no headless mode); one daemon per window (duplicate model servers that OOM the machine). |
| 002 IPC | **JSON-RPC 2.0, NDJSON framing**, over Unix domain sockets (Linux/macOS) and Named Pipes (Windows) via the `interprocess` crate (tokio). The socket is user-only (0600 / pipe ACL to the current user SID), and each connection is authenticated with a token from `~/.axvel/run/auth`. | gRPC (heavy codegen and binary size); WebSocket on localhost (exposed to the browser, CSRF risk); Tauri IPC alone (no CLI or headless). |
| 003 Schema source of truth | Rust types in `axvel-protocol` → `schemars` (JSON Schema, also reused for tool schemas) + **`ts-rs`** → generated `ui/src/gen/*.ts`. `ts-rs` generation lands in M3; until then DTOs derive `serde` + `schemars` only. A CI check fails if the generated files are stale. | Hand-written TS (drifts from Rust); OpenAPI. |
| 004 Desktop shell | **Tauri v2.** Rust side = IPC client + event relay into Tauri Channels. UI = **Svelte 5 (runes) + Vite + TypeScript strict**, CodeMirror 6, xterm.js (WebGL addon), and a virtualized message list. | Electron (~3–5× the RAM); **GPUI** (excellent performance, but no embeddable webview, a young third-party ecosystem, and slower UI development, so revisit for v2); React (rejected). |
| 005 Storage | `rusqlite` (bundled), WAL, single writer actor + read pool; **content-addressed blob store** (`blake3`) for tool outputs, screenshots, and artifacts. | `sqlx`, sled, or redb for relational data. |
| 006 Inference | One `Provider` trait with three adapters: **OpenAI-compatible** (llama-server, OVMS, vLLM, mlx_lm.server, Ollama, LM Studio, OpenRouter, DeepSeek, Modal/RunPod), **Anthropic Messages** (prompt-cache breakpoints), and **Gemini native** (context caching). `reqwest` with rustls + SSE. | Per-vendor SDKs; `async-openai` (doesn't cover llama.cpp extras such as `grammar`, `id_slot`, `cache_prompt`, `timings`). |
| 007 Runtimes | Supervised child processes from a **`runtimes.toml`** manifest (minisign signing deferred to M3 release prep; M1 enforces SHA-256 on every runtime/model download) that pins release URLs and SHA-256 per OS, arch, and backend (CUDA / Vulkan / SYCL / ROCm / Metal / CPU / OVMS / MLX). Health check on `/health`, restart with exponential backoff, logs in a ring buffer, ports allocated dynamically, and Job Object / process group so children die with the daemon. "Bring your own binary" is supported. | Linking llama.cpp through FFI (one crash takes down the daemon, and a binary per backend explodes build size). |
| 008 Code intel | `tree-sitter` with lean default grammars (`rs`, `py`, `ts`/`tsx`, `js`, `c`, `cpp`) to keep MSVC compile times fast; remaining languages (`lang-go`, `lang-java`, `lang-csharp`, `lang-ruby`, `lang-php`, `lang-bash`, umbrella `all-langs`) are behind optional Cargo features. Tags queries → symbol graph → **personalized PageRank** (seeded by the files in focus) → a repo map that fits a token budget. Cached per file by blake3 hash, with `notify` for incremental updates. Search uses `ignore` + `grep-searcher` / `grep-regex`. | ctags; dumping whole files into context; compiling all grammars by default. |
| 009 Edit format | `edit_file{path, blocks:[{search, replace}]}`. Matching cascade: **exact → line-ending/trailing-whitespace normalized → indentation-relative → fuzzy** (`similar`/Levenshtein, ≥ 0.92 similarity *and* a unique best match with margin ≥ 0.05) → **line-anchored** fallback `{anchor_line, expected_prefix}`. Preserves CRLF/LF, BOM, and final newline, and writes atomically (temp + rename). On failure, returns the top 3 candidate snippets with line numbers. | Unified diffs (line numbers drift); whole-file rewrites (slow, and they truncate). |
| 010 Tool calling | Uses native tool calling when the provider supports it. On llama.cpp: `--jinja` + a per-request `json_schema`/`grammar`. Otherwise, a tolerant parser (JSON5-ish repair, fenced blocks, XML-ish tags) with **at most 2 repair retries**, followed by a structured error to the model. | Free-form parsing only. |
| 011 MCP | **`rmcp`** (official Rust SDK) in client mode: `stdio` + Streamable HTTP (SSE as legacy). Each server is supervised and health-pinged. Schemas are fetched on first `describe_tool` and cached by version. | Custom MCP implementation. |
| 012 VCS | **`git2`** (vendored libgit2) behind a `Vcs` trait for worktrees, the shadow checkpoint repo, and 3-way merges. It is wrapped so `gix` can replace it once gix has full worktree and merge support. | Shelling out to `git` (brittle parsing; git may not be installed). |
| 013 Sandbox | `Sandbox` trait. **Linux:** bubblewrap if present, otherwise Landlock (`landlock`) + seccomp network deny. **macOS:** `sandbox-exec` with a generated SBPL profile. **Windows:** Job Objects (+ opt-in AppContainer). **Any OS:** Docker/WSL2 backend. The permission engine sits *above* the sandbox and runs regardless of platform. | Relying on the sandbox alone. |
| 014 Browser | **`chromiumoxide`** (pure Rust CDP, no Node dependency). The agent gets a compact accessibility tree with stable `ref` ids, click/type/navigate, console and network error capture, and screenshots stored as artifacts. | A Playwright sidecar (adds the Node runtime and ~100 MB). |
| 015 Config | Layered TOML: built-in < `~/.axvel/config.toml` < `<ws>/.axvel/config.toml` < env `AXVEL_*` < CLI flags (`figment`). Secrets are stored in the keychain. | JSON or YAML config. |
| 016 Errors/logging | `thiserror` in library crates, `anyhow` only in binaries. `tracing` + `tracing-subscriber` (JSON) + `tracing-appender` daily rolling logs. Task-level `catch_unwind`, so one bad session cannot crash the daemon. | — |
| 017 License | **Apache-2.0 OR MIT.** `cargo-deny` gates licenses (grammar crates are checked). All prompts are original and live in `assets/prompts/*.md` as reviewable files. | — |
| 018 Crate consolidation | M1 consolidates into **7 cohesive crates** (`axvel-protocol`, `axvel-ipc`, `axvel-core`, `axvel-inference`, `axvel-code`, `axvel-agent`, `axvel-daemon`), keeping each internal module extractable (no cross-module reach-ins, dedicated `error.rs` and public API per module). M2/M3 crates (`vcs`, `exec`, `lsp`, `hooks`, `artifacts`, `orchestrator`, `browser`) remain separate. | 16+ tiny crates in M1 (excessive boilerplate and slower iteration). |

### Performance budgets (enforced in CI where measurable)
- `axveld` cold start to ready: **< 150 ms**. Idle RSS without a model: **< 40 MB**.
- `axvel` CLI connect + first RPC: **< 30 ms**.
- Desktop idle RSS (including webview): **< 180 MB**. UI bundle: **< 1.5 MB gzipped** (CodeMirror languages lazy-loaded).
- Repo map for a 5k-file repo: cold **< 3 s**, incremental **< 50 ms**. Search p50 on the same repo: **< 30 ms**.
- Release profile: `lto="thin"`, `codegen-units=1`, `strip=true`, `opt-level=3` (`"s"` for the CLI).

---

## 3. System architecture

```mermaid
flowchart LR
  subgraph Clients
    CLI["axvel CLI / exec"]
    DESK["Desktop (Tauri v2 + Svelte)"]
  end
  CLI -- "JSON-RPC (UDS / Named Pipe)" --> D
  DESK -- "JSON-RPC" --> D
  subgraph D["axveld daemon"]
    RPC["RPC router + event bus (seq log)"]
    AG["Agent loop / Orchestrator DAG"]
    CTX["Context engine (3-tier, compaction)"]
    TOOLS["Tool registry + Policy + Hooks"]
    CODE["Code intel (tree-sitter, ripgrep, LSP)"]
    EDIT["Patch engine"]
    VCS["git2: worktrees + shadow checkpoints"]
    EXEC["PTY + Sandbox"]
    MCP["MCP host (rmcp)"]
    SK["Skills loader"]
    PROV["Provider router"]
    RT["Runtime supervisor + HW probe"]
    STORE[("SQLite + blob store")]
    BR["Browser (chromiumoxide)"]
  end
  RPC --> AG --> CTX --> PROV
  AG --> TOOLS --> CODE & EDIT & EXEC & MCP & SK & BR
  AG --> VCS
  PROV --> RT
  RT --> LS["llama-server / OVMS / MLX"]
  PROV --> CLOUD["Cloud APIs / Remote GPU endpoints"]
  BR --> CHR["Chromium (user-installed or snapshot)"]
  AG & CTX & VCS --> STORE
```

### Agent turn lifecycle
```mermaid
sequenceDiagram
  participant C as Client
  participant A as Agent loop
  participant V as Checkpoints
  participant X as Context
  participant P as Provider
  participant T as Tools/Policy
  C->>A: turn.submit
  A->>V: snapshot (shadow repo tree + chat seq)
  A->>X: build prompt (frozen prefix | compaction | tail)
  X-->>A: messages + budget (compact first if > threshold)
  loop until final answer or step cap
    A->>P: stream(messages, tools, grammar?, slot)
    P-->>C: message.delta events
    P-->>A: tool_call
    A->>T: policy check (+PreToolUse hook)
    T-->>C: approval.requested (if Ask)
    C->>T: approval.respond
    T-->>A: result (spilled to blob if large)
    A->>A: PostEdit -> LSP diagnostics + harness (bounded self-heal)
  end
  A-->>C: turn.completed
```

---

## 4. Context engine (detail)

```
┌────────────────────────── FROZEN PREFIX (byte-stable for the whole session segment) ──────┐
│ system.md (original) · AGENTS.md (root) · tool usage contract · fixed tool set           │
│ Manifest of Pointers snapshot: skills[name — trigger], mcp[server.tool — 1 line]         │
│ Repo Map snapshot (PageRank, budget ≈ 1–4k tokens, scaled to the context window)         │
├────────────────────────── COMPACTION CHECKPOINT (replaced, never edited) ─────────────────┤
│ { goals, constraints/user prefs, decisions(+why), files{path,status,summary},            │
│   open_tasks, test_status, known_errors, recall_pointers[turn ranges] }                  │
├────────────────────────── ACTIVE TAIL (append-only between compactions) ──────────────────┤
│ repo/manifest deltas · disclosed skill bodies · described tool schemas · file slices     │
│ user turns · assistant turns · tool results (truncated + blob handles) · diffs           │
└───────────────────────────────────────────────────────────────────────────────────────────┘
```
- **Prefix stability invariant:** the serialized bytes of tiers 1–2 are hashed. A unit test asserts that the hash stays the same across turns until compaction. The HUD shows `cache_n / prompt_n` (llama-server `timings`) or the provider's cached-token count.
- **Compaction:** triggered at `compact_at = 0.75 × ctx`, with a hard ceiling at 0.9. It runs on the router-tier model if one is configured. Output is validated against a JSON Schema, and the summary is retried once if validation fails. The last K turns (default 4) are always kept verbatim.
- **Token counting:** `/tokenize` on local llama-server, otherwise a calibrated estimate (chars/token per model family, corrected from the `usage` each response reports).
- **Budgeting:** each tier gets a share of the context. Tail file slices are evicted LRU-first, and file reads are deduplicated (re-reading an unchanged file returns "unchanged since turn N").

## 5. Hardware & model hub (detail)
- **Probe** (< 50 ms, cached): `sysinfo` (CPU and RAM), `std::arch` / `raw-cpuid` (AVX2 / AVX-512 / AMX), NVML via dynamic load (`nvml-wrapper`), DXGI/DXCore on Windows (`windows` crate: adapters, dedicated and shared memory, NPUs), Metal `recommendedMaxWorkingSetSize` (`objc2-metal`), Linux sysfs `/sys/class/drm/*` and `/dev/accel/*` (Intel NPU). *Note: Vulkan loader presence/budget probing lands in Batch B with runtime selection.*
- **Live telemetry** at 1 Hz, only while a client is subscribed: RAM/VRAM usage, plus the llama-server `/metrics` and `/slots` endpoints (KV usage, tokens/s, cache hit rate).
- **Backend selection:** NVIDIA → llama.cpp CUDA · Intel Arc/NPU → OVMS (preferred) or llama.cpp SYCL/Vulkan · Apple → llama.cpp Metal (MLX optional) · AMD → ROCm if detected, otherwise Vulkan · otherwise CPU (AVX2/AVX-512 build).
- **Fit scoring:** `need = weights_bytes(quant) + KV + overhead`, where
  $$KV = 2 \cdot n_{layers} \cdot n_{kv\_heads} \cdot d_{head} \cdot ctx \cdot b_{cache}$$
  The values come from the GGUF header, which is read through an HTTP **Range** request (the first ~4 MB) with a small native GGUF parser. Models are ranked by role, then by quality tier, then by the headroom left over.
- **Downloader:** HF `resolve` URLs, N parallel range chunks (default 4), `.part` file + JSON state for resuming, SHA-256 checked against the HF LFS `oid`, then an atomic rename. Throttled progress events.
- **Remote endpoints:** `{kind: openai|anthropic|gemini, base_url, key_ref, models}`, probed with `/v1/models`, EWMA latency, and policies (`prefer_local`, `lowest_latency`, `cost_cap`, `role→endpoint`). An SSH helper can spawn the user's own `ssh -N -L` from their configuration.

## 6. Safety model
- **Policy rules** (TOML) evaluated as **deny > ask > allow**:
  ```toml
  [[policy.rule]] tool="shell"  match.cmd_prefix=["cargo test","cargo check","npm test"]  decision="allow"
  [[policy.rule]] tool="*"      match.path_glob=["**/.env*","~/.ssh/**","**/*.pem"]        decision="deny"
  [[policy.rule]] tool="net"    decision="ask"
  ```
  Approval scopes: `once | session | project` (project-scope approvals are saved to `.axvel/policy.local.toml`).
- Every write goes through the patch engine, which follows symlinks and checks the target path stays inside the workspace or worktree (no traversal).
- Rewind: before restoring anything, a "pre-rewind" safety checkpoint is taken, so a rewind can itself be undone.

---

## 7. Monorepo directory tree

```
Axvel/
├─ Cargo.toml                 # [workspace], shared deps, release profiles
├─ rust-toolchain.toml        # pinned stable
├─ deny.toml · rustfmt.toml · clippy.toml · .editorconfig
├─ LICENSE-APACHE · LICENSE-MIT · README.md · AGENTS.md
├─ docs/
│  ├─ adr/0001-process-model.md … 0017-license.md
│  └─ protocol.md             # generated from axvel-protocol
├─ assets/
│  ├─ prompts/                # system.md, compaction.md, planner.md, coder.md, reviewer.md … (original)
│  └─ queries/                # tree-sitter tags.scm per language (original)
├─ registry/
│  ├─ runtimes.toml (+ .minisig in M3)
│  └─ models.toml   (+ .minisig in M3)
├─ templates/colab/axvel_remote_endpoint.ipynb   # user-run, disclaimer
├─ crates/
│  ├─ axvel-protocol/         # RPC methods, events, DTOs (serde, schemars; ts-rs in M3) [M1]
│  ├─ axvel-ipc/              # UDS/NamedPipe transport, NDJSON framing, auth, client     [M1]
│  ├─ axvel-core/             # paths, config, logging, SQLite store, blobs, event log   [M1]
│  ├─ axvel-inference/        # hw probe, runtime supervisor, models/GGUF, providers     [M1]
│  ├─ axvel-code/             # tree-sitter repo map, ripgrep search, SEARCH/REPLACE     [M1]
│  ├─ axvel-agent/            # policy, tools, skills, mcp, 3-tier context, agent loop   [M1]
│  ├─ axvel-vcs/              # git2 worktrees, shadow checkpoints, merges                [M2]
│  ├─ axvel-exec/             # portable-pty, Sandbox trait + OS backends                 [M2]
│  ├─ axvel-lsp/              # LSP client pool, diagnostics, definitions                 [M2]
│  ├─ axvel-hooks/            # lifecycle hooks runner                                    [M2]
│  ├─ axvel-artifacts/        # artifact model, comments, versions                        [M2]
│  ├─ axvel-orchestrator/     # task DAG, scheduler, inference semaphore, harness loop    [M2]
│  ├─ axvel-browser/          # chromiumoxide, AX tree, screencast                        [M3]
│  └─ axvel-daemon/           # service wiring + RPC handlers (lib, embeddable)           [M1+]
├─ apps/
│  ├─ axveld/                 # daemon binary
│  ├─ axvel/                  # CLI: repl, exec, models, runtime, doctor
│  └─ desktop/
│     ├─ src-tauri/           # Tauri v2 (IPC client + event relay)                       [M3]
│     └─ ui/                  # Svelte 5 + Vite + TS strict; src/gen/ (ts-rs output)      [M3]
├─ xtask/                     # codegen (ts types, protocol.md), manifest signing, release
└─ .github/workflows/ci.yml   # fmt, clippy -D warnings, test (linux/win/mac), deny, codegen-check
```

---

## 8. IPC & data schemas

### 8.1 Envelope
```jsonc
// request
{"jsonrpc":"2.0","id":7,"method":"turn.submit","params":{...}}
// event notification (server → client)
{"jsonrpc":"2.0","method":"event","params":{"seq":1042,"ts":"…","session_id":"s_…","topic":"message.delta","data":{...}}}
```
Handshake: `daemon.hello {protocol: 1, client: "cli|desktop|exec", token}` → `{daemon_version, protocol, capabilities[]}`. Error codes: JSON-RPC standard codes plus `-32010 NotFound`, `-32011 PolicyDenied`, `-32012 Busy`, `-32013 ProviderError`, `-32014 Cancelled`, `-32015 VersionMismatch`, `-32016 Unauthorized`.

### 8.2 Methods
| Namespace | Methods |
|---|---|
| daemon | `hello`, `shutdown`, `doctor` |
| events | `subscribe{topics[], session_id?, since_seq?}`, `unsubscribe` |
| session | `create{workspace, mode: plan\|direct\|orchestrate, profile?}`, `list`, `get`, `rename`, `delete`, `fork{from_checkpoint}` |
| turn | `submit{session_id, input: ContentPart[]}`→`{turn_id}`, `cancel`, `rewind{checkpoint_id, scope: code\|chat\|both}` |
| approval | `respond{request_id, decision: allow\|deny, scope: once\|session\|project, edited_args?}` |
| checkpoint | `list{session_id}`, `diff{checkpoint_id, against?}` |
| artifact | `list`, `get`, `comment{artifact_id, anchor, body}`, `approve{artifact_id}` (M2) |
| task | `list`, `get`, `graph{root_id}`, `merge{task_id}`, `discard{task_id}` (M2) |
| hw | `snapshot` |
| runtime | `list`, `install{id}`, `start{id, model_id, profile}`, `stop`, `status`, `logs` |
| model | `recommend{role?, ctx?}`, `list_installed`, `download{repo, file}`, `cancel_download`, `activate{model_id, runtime_id, kv_profile}` |
| provider | `list`, `upsert{endpoint}`, `remove`, `test{id}`, `set_routing{policy}` |
| skills / mcp | `skills.list`, `skills.reload`, `mcp.list`, `mcp.restart{server}`, `mcp.add` |
| code | `search{pattern, glob?}`, `repo_map{focus[]?, budget}` (debug/inspection) |

### 8.3 Event topics
`turn.started|completed|failed` · `message.delta{text}` · `reasoning.delta` · `tool.started{call_id, name, args}` · `tool.finished{call_id, ok, summary, blob?}` · `approval.requested{request_id, tool, args, reason, risk}` · `context.usage{prefix, compaction, tail, limit, cache_hit_ratio}` · `compaction.completed` · `checkpoint.created` · `artifact.updated` · `task.updated` · `hw.telemetry` · `download.progress{bytes, total, rate}` · `runtime.state|log` · `diagnostics.updated`.

### 8.4 Core Rust contracts (sketch)
```rust
#[async_trait] pub trait Provider: Send + Sync {
    fn caps(&self) -> ProviderCaps;                 // tools, grammar, vision, prompt_cache, slots
    async fn stream(&self, req: ChatRequest, cancel: CancellationToken)
        -> Result<BoxStream<'static, Result<ChatEvent, ProviderError>>, ProviderError>;
    async fn count_tokens(&self, text: &str) -> Result<usize, ProviderError>;
}
pub struct ChatRequest { model: String, messages: Vec<Message>, tools: Arc<[ToolSpec]>,
    constraint: Option<Constraint /* JsonSchema | Gbnf */>, slot: Option<u32>,
    cache_hints: Vec<CacheBreakpoint>, max_tokens: u32, temperature: f32 }

#[async_trait] pub trait Tool: Send + Sync {
    fn spec(&self) -> &ToolSpec;                    // name, 1-line, JSON schema, effects
    fn effects(&self, args: &Value) -> Effects;     // Read | Write(paths) | Exec(cmd) | Net(host)
    async fn call(&self, ctx: &ToolCtx, args: Value) -> Result<ToolOutput, ToolError>;
}

pub trait Sandbox: Send + Sync {                    // M2
    fn level(&self) -> IsolationLevel;
    fn spawn(&self, cmd: CommandSpec, policy: &FsNetPolicy) -> Result<SandboxedChild, SandboxError>;
}
```

### 8.5 SQLite schema (v1)
```sql
workspaces(id PK, root TEXT UNIQUE, created_at)
sessions(id PK, workspace_id FK, title, mode, profile, status, created_at, updated_at)
turns(id PK, session_id FK, idx, checkpoint_id, status, usage_json, started_at, ended_at)
messages(id PK, session_id FK, turn_id FK, seq, role, content_json, tokens, tier)  -- tier: prefix|compaction|tail
tool_calls(id PK, turn_id FK, name, args_json, decision, ok, output_blob, duration_ms)
compactions(id PK, session_id FK, upto_seq, summary_json, tokens_before, tokens_after, created_at)
checkpoints(id PK, session_id FK, turn_id, git_oid, msg_seq, kind, created_at)      -- kind: turn|pre_rewind|manual
artifacts(id PK, session_id FK, kind, title, version, body_blob, meta_json, status, created_at)
artifact_comments(id PK, artifact_id FK, anchor_json, body, author, resolved, created_at)
tasks(id PK, session_id FK, parent_id, role, title, status, worktree_path, branch, result_json)
task_edges(from_id, to_id, PRIMARY KEY(from_id,to_id))
approvals(id PK, session_id, tool, pattern, decision, scope, created_at)
endpoints(id PK, kind, base_url, key_ref, models_json, routing_json, health_json)
installed_models(id PK, repo, file, path, sha256, bytes, format, quant, meta_json)
downloads(id PK, url, path, bytes_done, total, sha256, state_json, status)
events(seq PK AUTOINCREMENT, session_id, topic, data_json, ts)                      -- ring-trimmed
blobs(hash PK, bytes, mime, created_at)                                             -- files in ~/.axvel/blobs/
```

---

## 9. Phased implementation plan

### Milestone 1: Core engine + local inference (headless MVP, 3 verified batches)

> **Batch Gate:** Every batch ends with `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` passing, followed by a pause for user review. Step 1.0 additionally gates on a `rusqlite` (bundled) C/C++ smoke test before advancing.

#### Batch A — Foundation, IPC, Core Store & Hardware Probe
| Step | Deliverable | Acceptance tests |
|---|---|---|
| 1.0 | Toolchain, git init, workspace skeleton, CI, `cargo-deny`, release profiles, `axvel-core` `rusqlite` gate | `cargo build`, `clippy -D warnings`, and `rusqlite` bundled WAL + JSON1 smoke test pass |
| 1.1 | `axvel-protocol`, `axvel-ipc`, `axvel-core` (paths, config, logging, SQLite store, blobs, event log) | Round-trip RPC over pipe/UDS; auth rejection; migrations; event log `since_seq` replay |
| 1.2 | `axvel-inference::hw` (hardware probe + live telemetry) | Snapshot on dev machine is correct; mocked/sysfs probe fixtures; live telemetry stream |

#### Batch B — Providers, Runtimes, Models, Code Intel & Editing
| Step | Deliverable | Acceptance tests |
|---|---|---|
| 1.3 | `axvel-inference::providers` (OpenAI-compatible, Anthropic, Gemini, **mock scripted**) + router | `wiremock` SSE fixtures: deltas, tool calls, usage, errors, cancellation |
| 1.4 | `axvel-inference::{runtime, models}` (llama-server first, OVMS second; GGUF parser, fit scorer, resumable downloader, Vulkan loader probe) | SHA-256 mismatch rejected; resume after forced kill; capability probe fallback chain; KV formula unit tests |
| 1.5 | `axvel-code` (`repo_map` + `search`; lean default grammars `rs, py, ts/tsx, js, c, cpp`) | `insta` snapshots on fixture repos; incremental update timing |
| 1.6 | `axvel-code::edit` (`SEARCH/REPLACE` patch engine + atomic writes) | Unit + `proptest` coverage: CRLF/BOM preservation, ambiguity rejection, fuzzy thresholds, anchored fallback |

#### Batch C — Agent Loop, Tools, Skills, MCP, Context & CLI
| Step | Deliverable | Acceptance tests |
|---|---|---|
| 1.7 | `axvel-agent::{policy, tools}` (read, list, search, repo_map, edit, write, shell non-PTY, read_output, recall, load_skill, describe_tool, call_tool) | Policy precedence table tests; output spill-over |
| 1.8 | `axvel-agent::{skills, mcp}` | Hot reload; lazy schema fetch against test stdio/HTTP MCP servers; dispatch errors |
| 1.9 | `axvel-agent::context` (3-tier builder, budget, compaction, recall) | **Prefix byte-stability test**; compaction trigger and schema validation; budget eviction |
| 1.10 | `axvel-agent::loop` (direct + plan mode), `axvel-daemon`, `axveld`, `axvel` CLI (`repl`, `exec --json`, `models`, `runtime`, `doctor`) | End-to-end with mock provider editing a fixture repo; manual run against local `llama-server` |

### Milestone 2: Orchestration, isolation, safety
`axvel-vcs` (shadow checkpoints, rewind code/chat/both, worktrees, 3-way merge) → `axvel-exec` (portable-pty, bwrap/Landlock, Seatbelt, Job Objects, Docker) → `axvel-hooks` → `axvel-lsp` (diagnostics after each edit) → `axvel-artifacts` (versions + inline comments that feed back into the tail) → `axvel-orchestrator` (DAG: Planner/Coder/Reviewer/Debugger roles, slot-aware scheduler, harness self-heal loop capped at N=3) → background queue.
Tests: worktree create/merge/conflict lifecycle, rewind round-trip property tests, sandbox escape tests per OS (writes outside the root fail), DAG scheduling with mock providers.

### Milestone 3: Desktop IDE, model hub, browser agent
Tauri shell + typed client → Mission Control (agent inbox, DAG graph, parallel status) → Editor/Diff (CodeMirror merge, accept/reject per hunk) → Artifacts pane (comments) → Context & Hardware HUD → Terminal (xterm.js ↔ PTY) → Model Hub (hardware-matched cards, "Download & Activate") → `axvel-browser` + screencast preview pane + Browser Verifier role.
Tests: Playwright-for-Tauri smoke tests (WebDriver), Vitest for stores, browser-agent tests against a local fixture site.

### Milestone 4 (optional): semantic index, voice, TUI, plugin packaging, auto-update.

---

## 10. Resolved decisions
1. **UI framework:** Svelte 5 (runes) + Vite + TypeScript strict (Milestone 3).
2. **License:** `Apache-2.0 OR MIT`.
3. **Toolchain:** Approved installing `rustup` (`x86_64-pc-windows-msvc`) and VS 2022 Build Tools (`Microsoft.VisualStudio.Workload.VCTools`) via `winget`.
4. **Execution cadence:** Milestone 1 delivered in 3 verified batches (**Batch A**, **Batch B**, **Batch C**), pausing after each batch for review.
