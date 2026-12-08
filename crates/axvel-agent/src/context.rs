//! 3-tier prefix-cache-friendly context builder, token budgeting, LRU file-slice eviction,
//! and schema-validated structured compaction with lossless SQLite `recall` pointers.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axvel_code::RepoMapIndex;
use axvel_core::config::ContextConfig;
use axvel_core::{CompactionRecord, Store};
use axvel_inference::providers::{
    CacheBreakpoint, ChatEvent, ChatRequest, Constraint, Message, MessagePart, Provider, Role,
    ToolSpec, estimate_tokens_heuristic,
};
use axvel_protocol::ids::SessionId;
use axvel_protocol::methods::SessionMode;
use futures_util::StreamExt;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::error::AgentError;
use crate::mcp::McpServerDirectoryEntry;
use crate::skills::SkillPointer;

const SYSTEM_PROMPT_MD: &str = include_str!("../../../assets/prompts/system.md");
const COMPACTION_PROMPT_MD: &str = include_str!("../../../assets/prompts/compaction.md");

/// Architectural decision captured during compaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CompactionDecision {
    /// Chosen approach or decision.
    pub decision: String,
    /// Rationale explaining why.
    pub why: String,
}

/// Compacted file state entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CompactedFileState {
    /// Workspace-relative file path.
    pub path: String,
    /// Status (`"read"`, `"modified"`, `"created"`).
    pub status: String,
    /// Short summary of contents or changes.
    pub summary: String,
}

/// Pointer into SQLite `messages` enabling lossless `recall(from_seq, to_seq)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RecallPointer {
    /// Inclusive starting `seq`.
    pub from_seq: u64,
    /// Inclusive ending `seq`.
    pub to_seq: u64,
    /// Concise topic label for this archived span.
    pub topic: String,
}

/// Structured Tier 2 compaction checkpoint validated against its JSON Schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CompactionSummary {
    /// User and engineering goals.
    pub goals: Vec<String>,
    /// Constraints and user preferences.
    pub constraints: Vec<String>,
    /// Key architectural or implementation decisions.
    pub decisions: Vec<CompactionDecision>,
    /// Touched or inspected file states.
    pub files: Vec<CompactedFileState>,
    /// Remaining open tasks.
    pub open_tasks: Vec<String>,
    /// Latest test/build status.
    pub test_status: String,
    /// Known unresolved errors or blockers.
    pub known_errors: Vec<String>,
    /// Lossless SQLite message sequence pointers for `recall`.
    pub recall_pointers: Vec<RecallPointer>,
}

/// Calibrated token estimator adapting from provider-reported `prompt_tokens`.
#[derive(Debug, Clone)]
pub struct TokenCalibrator {
    chars_per_token: f64,
}

impl Default for TokenCalibrator {
    fn default() -> Self {
        Self {
            chars_per_token: 4.0,
        }
    }
}

impl TokenCalibrator {
    /// Estimate token count for `text`.
    #[must_use]
    pub fn estimate_str(&self, text: &str) -> u32 {
        if text.is_empty() {
            return 0;
        }
        let chars = text.chars().count() as f64;
        let est = (chars / self.chars_per_token).ceil().max(1.0);
        u32::try_from(est as u64).unwrap_or(u32::MAX)
    }

    /// Estimate token count for a [`Message`].
    #[must_use]
    pub fn estimate_message(&self, msg: &Message) -> u32 {
        let mut total = 4_u32;
        for part in &msg.parts {
            match part {
                MessagePart::Text { text } => {
                    total = total.saturating_add(self.estimate_str(text));
                }
                MessagePart::ToolCall {
                    name, arguments, ..
                } => {
                    total = total.saturating_add(self.estimate_str(name));
                    total = total.saturating_add(self.estimate_str(&arguments.to_string()));
                }
                MessagePart::ToolResult { content, .. } => {
                    total = total.saturating_add(self.estimate_str(content));
                }
                MessagePart::ImageBase64 { .. } => {
                    total = total.saturating_add(256);
                }
            }
        }
        total
    }

    /// Refine `chars_per_token` using an observed `(total_chars, actual_prompt_tokens)` pair.
    pub fn observe(&mut self, total_chars: usize, actual_prompt_tokens: u32) {
        if total_chars < 64 || actual_prompt_tokens < 16 {
            return;
        }
        let observed = (total_chars as f64 / f64::from(actual_prompt_tokens)).clamp(1.5, 8.0);
        self.chars_per_token = (0.3 * observed + 0.7 * self.chars_per_token).clamp(1.5, 8.0);
    }
}

/// Byte-stable Tier 1 prefix snapshot (rebuilt only at session start and compaction).
#[derive(Debug, Clone)]
pub struct FrozenPrefixSnapshot {
    /// Rendered Tier 1 system message.
    pub system_message: Message,
    /// Fixed session tool specifications.
    pub tools: Arc<[ToolSpec]>,
    /// BLAKE3 digest of serialized `system_message` + `tools`.
    pub prefix_hash: [u8; 32],
    /// Estimated tokens consumed by Tier 1.
    pub tokens: u32,
}

/// Active tail file slice subject to LRU eviction before compaction.
#[derive(Debug, Clone)]
pub struct TailFileSlice {
    /// Workspace-relative file path.
    pub path: PathBuf,
    /// Rendered slice text.
    pub content: String,
    /// Last turn index that referenced this slice.
    pub last_used_turn: u32,
    /// Estimated token cost.
    pub tokens: u32,
}

/// Single conversational turn stored in Tier 3 active tail.
#[derive(Debug, Clone)]
pub struct TailTurn {
    /// Turn index.
    pub turn_idx: u32,
    /// Minimum SQLite message `seq` in this turn.
    pub min_seq: u64,
    /// Maximum SQLite message `seq` in this turn.
    pub max_seq: u64,
    /// Ordered messages belonging to this turn (`User`, `Assistant`, `Tool`, ...).
    pub messages: Vec<Message>,
    /// Estimated tokens across `messages`.
    pub tokens: u32,
}

/// Current token budget breakdown across all 3 context tiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextBudgetStatus {
    /// Tier 1 (frozen prefix) tokens.
    pub prefix_tokens: u32,
    /// Tier 2 (compaction checkpoint) tokens.
    pub compaction_tokens: u32,
    /// Tier 3 (active tail) tokens.
    pub tail_tokens: u32,
    /// Configured context limit.
    pub limit: u32,
    /// Whether total tokens reached `compact_at_pct`%.
    pub needs_compaction: bool,
    /// Whether total tokens reached `hard_ceiling_pct`%.
    pub over_ceiling: bool,
}

impl ContextBudgetStatus {
    /// Total tokens across all 3 tiers.
    #[must_use]
    pub const fn total_tokens(&self) -> u32 {
        self.prefix_tokens
            .saturating_add(self.compaction_tokens)
            .saturating_add(self.tail_tokens)
    }
}

/// 3-tier prefix-cache-friendly context builder.
pub struct ContextEngine {
    workspace_root: PathBuf,
    mode: SessionMode,
    config: ContextConfig,
    calibrator: TokenCalibrator,
    frozen_prefix: FrozenPrefixSnapshot,
    compaction: Option<CompactionSummary>,
    compaction_message: Option<Message>,
    compaction_tokens: u32,
    tail_deltas: Vec<String>,
    file_slices: Vec<TailFileSlice>,
    turns: Vec<TailTurn>,
    changed_files_since_snapshot: BTreeSet<String>,
}

impl ContextEngine {
    /// Build an initial 3-tier context engine with a fresh Tier 1 frozen prefix snapshot.
    pub fn initialize(
        workspace_root: &Path,
        mode: SessionMode,
        config: ContextConfig,
        tools: Arc<[ToolSpec]>,
        skills: &[SkillPointer],
        mcp_directory: &[McpServerDirectoryEntry],
    ) -> Self {
        let calibrator = TokenCalibrator::default();
        let frozen_prefix = build_frozen_prefix(
            workspace_root,
            mode,
            &config,
            tools,
            skills,
            mcp_directory,
            &calibrator,
        );

        Self {
            workspace_root: workspace_root.to_path_buf(),
            mode,
            config,
            calibrator,
            frozen_prefix,
            compaction: None,
            compaction_message: None,
            compaction_tokens: 0,
            tail_deltas: Vec::new(),
            file_slices: Vec::new(),
            turns: Vec::new(),
            changed_files_since_snapshot: BTreeSet::new(),
        }
    }

    /// Active execution mode.
    #[must_use]
    pub const fn mode(&self) -> SessionMode {
        self.mode
    }

    /// Update the active session mode (e.g. `Plan` -> `Auto`) and rebuild prefix if needed.
    pub fn set_mode(
        &mut self,
        mode: SessionMode,
        skills: &[SkillPointer],
        mcp_directory: &[McpServerDirectoryEntry],
    ) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.frozen_prefix = build_frozen_prefix(
            &self.workspace_root,
            self.mode,
            &self.config,
            Arc::clone(&self.frozen_prefix.tools),
            skills,
            mcp_directory,
            &self.calibrator,
        );
    }

    /// Return the BLAKE3 hash covering Tier 1 + Tier 2 + `tools[]`.
    /// Remains byte-identical across turns until compaction runs.
    #[must_use]
    pub fn stable_prefix_hash(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&self.frozen_prefix.prefix_hash);
        if let Some(ref cmp_msg) = self.compaction_message
            && let Ok(bytes) = serde_json::to_vec(cmp_msg)
        {
            hasher.update(&bytes);
        }
        *hasher.finalize().as_bytes()
    }

    /// Return the Tier 1 frozen prefix snapshot.
    #[must_use]
    pub fn frozen_prefix(&self) -> &FrozenPrefixSnapshot {
        &self.frozen_prefix
    }

    /// Return the active Tier 2 compaction summary, if any.
    #[must_use]
    pub fn compaction(&self) -> Option<&CompactionSummary> {
        self.compaction.as_ref()
    }

    /// Return the number of verbatim turns currently retained in Tier 3.
    #[must_use]
    pub fn tail_turn_count(&self) -> usize {
        self.turns.len()
    }

    /// Return a reference to retained Tier 3 turns.
    #[must_use]
    pub fn tail_turns(&self) -> &[TailTurn] {
        &self.turns
    }

    /// Append a new turn container into Tier 3.
    pub fn begin_turn(&mut self, turn_idx: u32) {
        self.turns.push(TailTurn {
            turn_idx,
            min_seq: u64::MAX,
            max_seq: 0,
            messages: Vec::new(),
            tokens: 0,
        });
    }

    /// Append a message to the current Tier 3 turn and update its SQLite sequence span.
    pub fn push_turn_message(&mut self, seq: u64, msg: Message) {
        let tokens = self.calibrator.estimate_message(&msg);
        if self.turns.is_empty() {
            self.begin_turn(1);
        }
        if let Some(turn) = self.turns.last_mut() {
            if seq > 0 {
                turn.min_seq = turn.min_seq.min(seq);
                turn.max_seq = turn.max_seq.max(seq);
            }
            turn.tokens = turn.tokens.saturating_add(tokens);
            turn.messages.push(msg);
        }
    }

    /// Record a mutated file in Tier 3 ("Repo delta since snapshot") without touching Tier 1.
    pub fn record_repo_delta(&mut self, path: &Path) {
        let rel = path
            .strip_prefix(&self.workspace_root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        if self.changed_files_since_snapshot.insert(rel.clone()) {
            self.tail_deltas
                .push(format!("[Repo delta since snapshot] modified: {rel}"));
        }
    }

    /// Record a lazily disclosed skill, MCP schema, or nested `AGENTS.md` in Tier 3.
    pub fn push_tail_disclosure(&mut self, note: String) {
        self.tail_deltas.push(note);
    }

    /// Insert or refresh a Tier 3 file slice for LRU eviction tracking.
    pub fn upsert_file_slice(&mut self, path: PathBuf, content: String, turn_idx: u32) {
        let tokens = self.calibrator.estimate_str(&content);
        if let Some(existing) = self.file_slices.iter_mut().find(|s| s.path == path) {
            existing.content = content;
            existing.last_used_turn = turn_idx;
            existing.tokens = tokens;
        } else {
            self.file_slices.push(TailFileSlice {
                path,
                content,
                last_used_turn: turn_idx,
                tokens,
            });
        }
    }

    /// Calibrate token density using the prompt token count reported by the provider.
    pub fn observe_prompt_usage(&mut self, req: &ChatRequest, prompt_tokens: u32) {
        let total_chars: usize = req
            .messages
            .iter()
            .map(|m| m.joined_text().chars().count())
            .sum();
        self.calibrator.observe(total_chars, prompt_tokens);
    }

    /// Evict least-recently-used Tier 3 file slices until tail tokens fit within the soft tail
    /// allowance (returns number of evicted slices).
    pub fn enforce_tail_budget(&mut self) -> usize {
        let soft_total =
            (u64::from(self.config.context_window) * u64::from(self.config.compact_at_pct)) / 100;
        let fixed = u64::from(self.frozen_prefix.tokens) + u64::from(self.compaction_tokens);
        let tail_limit = soft_total.saturating_sub(fixed) as u32;

        let mut evicted = 0;
        while self.tail_tokens() > tail_limit && !self.file_slices.is_empty() {
            if let Some((lru_idx, _)) = self
                .file_slices
                .iter()
                .enumerate()
                .min_by_key(|(_, s)| s.last_used_turn)
            {
                self.file_slices.remove(lru_idx);
                evicted += 1;
            } else {
                break;
            }
        }
        evicted
    }

    /// Compute current token usage and compaction thresholds across all 3 tiers.
    #[must_use]
    pub fn usage(&self) -> ContextBudgetStatus {
        let prefix_tokens = self.frozen_prefix.tokens;
        let compaction_tokens = self.compaction_tokens;
        let tail_tokens = self.tail_tokens();
        let limit = self.config.context_window.max(1);
        let total = prefix_tokens
            .saturating_add(compaction_tokens)
            .saturating_add(tail_tokens);

        let compact_threshold =
            ((u64::from(limit) * u64::from(self.config.compact_at_pct)) / 100) as u32;
        let ceiling_threshold =
            ((u64::from(limit) * u64::from(self.config.hard_ceiling_pct)) / 100) as u32;

        ContextBudgetStatus {
            prefix_tokens,
            compaction_tokens,
            tail_tokens,
            limit,
            needs_compaction: total >= compact_threshold,
            over_ceiling: total >= ceiling_threshold,
        }
    }

    /// Assemble a [`ChatRequest`] in strict Tier 1 -> Tier 2 -> Tier 3 order with cache breakpoints.
    #[must_use]
    pub fn build_request(
        &self,
        model: impl Into<String>,
        slot: Option<u32>,
        max_tokens: u32,
        temperature: f32,
    ) -> ChatRequest {
        let mut messages = Vec::new();
        let mut cache_hints = Vec::new();

        // Tier 1: Frozen Prefix.
        messages.push(self.frozen_prefix.system_message.clone());
        cache_hints.push(CacheBreakpoint { message_index: 0 });

        // Tier 2: Compaction Checkpoint (if present).
        if let Some(ref cmp_msg) = self.compaction_message {
            cache_hints.push(CacheBreakpoint {
                message_index: messages.len(),
            });
            messages.push(cmp_msg.clone());
        }

        // Tier 3: Active Tail (deltas + active file slices + turns).
        if !self.tail_deltas.is_empty() || !self.file_slices.is_empty() {
            let mut note = String::new();
            if !self.tail_deltas.is_empty() {
                note.push_str(&self.tail_deltas.join("\n"));
            }
            if !self.file_slices.is_empty() {
                if !note.is_empty() {
                    note.push_str("\n\n");
                }
                for slice in &self.file_slices {
                    note.push_str(&format!(
                        "--- Active file slice: {} ---\n{}\n",
                        slice.path.to_string_lossy().replace('\\', "/"),
                        slice.content
                    ));
                }
            }
            messages.push(Message::text(Role::User, note));
        }

        for turn in &self.turns {
            messages.extend(turn.messages.iter().cloned());
        }

        ChatRequest {
            model: model.into(),
            messages,
            tools: Arc::clone(&self.frozen_prefix.tools),
            constraint: None,
            slot,
            cache_hints,
            max_tokens,
            temperature,
        }
    }

    /// Reset Tier 3 turns after a `turn.rewind` to `max_seq`.
    pub fn restore_after_rewind(
        &mut self,
        retained_messages: Vec<MessageRecordLite>,
        latest_compaction: Option<CompactionSummary>,
        skills: &[SkillPointer],
        mcp_directory: &[McpServerDirectoryEntry],
    ) {
        self.frozen_prefix = build_frozen_prefix(
            &self.workspace_root,
            self.mode,
            &self.config,
            Arc::clone(&self.frozen_prefix.tools),
            skills,
            mcp_directory,
            &self.calibrator,
        );
        self.apply_compaction_summary(latest_compaction);
        self.tail_deltas.clear();
        self.file_slices.clear();
        self.changed_files_since_snapshot.clear();
        self.turns.clear();

        if !retained_messages.is_empty() {
            self.begin_turn(1);
            for m in retained_messages {
                self.push_turn_message(m.seq, m.message);
            }
        }
    }

    /// Compact older Tier 3 turns into a schema-validated Tier 2 [`CompactionSummary`],
    /// preserving the last `keep_recent_turns` verbatim and re-snapshotting Tier 1.
    #[allow(clippy::too_many_arguments)]
    pub async fn compact(
        &mut self,
        provider: &dyn Provider,
        model: &str,
        store: &Store,
        session_id: &SessionId,
        skills: &[SkillPointer],
        mcp_directory: &[McpServerDirectoryEntry],
        cancel: &CancellationToken,
    ) -> Result<CompactionRecord, AgentError> {
        let tokens_before = self.usage().total_tokens();
        let keep_k = self.config.keep_recent_turns.min(self.turns.len());
        let split_at = self.turns.len().saturating_sub(keep_k);

        // If even `keep_recent_turns` leaves nothing to compact, compact all but the latest turn.
        let effective_split = if split_at == 0 && self.turns.len() > 1 {
            self.turns.len() - 1
        } else {
            split_at
        };

        let to_compact: Vec<TailTurn> = self.turns.drain(..effective_split).collect();
        let upto_seq = to_compact
            .iter()
            .filter(|t| t.max_seq > 0)
            .map(|t| t.max_seq)
            .max()
            .unwrap_or(0);

        let schema_val = serde_json::to_value(schemars::schema_for!(CompactionSummary))?;
        let transcript = format_turns_for_compaction(self.compaction.as_ref(), &to_compact);

        let mut summary =
            match request_compaction_summary(provider, model, &transcript, &schema_val, cancel)
                .await
            {
                Ok(s) => s,
                Err(_) => fallback_compaction_summary(self.compaction.as_ref(), &to_compact),
            };

        // Ensure recall_pointers always reference the exact compacted span even if omitted.
        if summary.recall_pointers.is_empty() && upto_seq > 0 {
            let min_seq = to_compact
                .iter()
                .filter(|t| t.min_seq != u64::MAX)
                .map(|t| t.min_seq)
                .min()
                .unwrap_or(1);
            summary.recall_pointers.push(RecallPointer {
                from_seq: min_seq,
                to_seq: upto_seq,
                topic: format!("compacted turns ({} turn(s))", to_compact.len()),
            });
        }

        let summary_json = serde_json::to_value(&summary)?;
        self.apply_compaction_summary(Some(summary));
        self.tail_deltas.clear();
        self.file_slices.clear();
        self.changed_files_since_snapshot.clear();
        self.frozen_prefix = build_frozen_prefix(
            &self.workspace_root,
            self.mode,
            &self.config,
            Arc::clone(&self.frozen_prefix.tools),
            skills,
            mcp_directory,
            &self.calibrator,
        );

        let tokens_after = self.usage().total_tokens();
        let rec = store
            .record_compaction(
                session_id,
                upto_seq,
                summary_json,
                tokens_before,
                tokens_after,
            )
            .await?;

        Ok(rec)
    }

    fn apply_compaction_summary(&mut self, summary: Option<CompactionSummary>) {
        match summary {
            Some(s) => {
                let json = serde_json::to_string_pretty(&s).unwrap_or_else(|_| "{}".to_owned());
                let text = format!(
                    "## Compaction Checkpoint\nUse `recall(from_seq, to_seq)` if you need exact earlier details.\n```json\n{json}\n```"
                );
                let msg = Message::text(Role::System, text);
                self.compaction_tokens = self.calibrator.estimate_message(&msg);
                self.compaction_message = Some(msg);
                self.compaction = Some(s);
            }
            None => {
                self.compaction = None;
                self.compaction_message = None;
                self.compaction_tokens = 0;
            }
        }
    }

    fn tail_tokens(&self) -> u32 {
        let delta_tokens: u32 = self
            .tail_deltas
            .iter()
            .map(|d| self.calibrator.estimate_str(d))
            .sum();
        let slice_tokens: u32 = self.file_slices.iter().map(|s| s.tokens).sum();
        let turn_tokens: u32 = self.turns.iter().map(|t| t.tokens).sum();
        delta_tokens
            .saturating_add(slice_tokens)
            .saturating_add(turn_tokens)
    }
}

/// Lightweight message wrapper used when restoring tail state after rewind.
#[derive(Debug, Clone)]
pub struct MessageRecordLite {
    /// Persisted sequence number.
    pub seq: u64,
    /// Reconstructed message.
    pub message: Message,
}

/// Detect the default host shell string deterministically for system prompt injection.
#[must_use]
pub fn detect_host_shell() -> String {
    #[cfg(windows)]
    {
        "PowerShell (pwsh.exe / powershell.exe)".to_owned()
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/sh".to_owned())
    }
}

/// Format a deterministic `## Host Environment` prompt block for `(os, arch, shell)`.
#[must_use]
pub fn format_host_environment_block(os: &str, arch: &str, shell: &str) -> String {
    let shell_guidance = if os.eq_ignore_ascii_case("windows") {
        "- When `shell` is required on Windows, use native PowerShell / Windows syntax (the `shell` tool invokes `cmd /C`, so wrap multi-step scripts with `powershell -NoProfile -Command \"...\"` or use native Windows commands). Avoid Unix-only commands, flags, or redirects (`find ... 2>/dev/null`, `ls -la`, `head`, `tail`, `cat`, `grep`, `rm -rf`, or `/dev/null`; use `NUL` in `cmd` or `$null` in PowerShell)."
    } else {
        "- When `shell` is required, use POSIX-compatible syntax matching the configured host shell."
    };

    format!(
        "## Host Environment\n\
         - OS: `{os}`\n\
         - Architecture: `{arch}`\n\
         - Shell: `{shell}`\n\
         - Prefer built-in workspace tools (`read_file`, `edit_file`, `write_file`, `list_dir`, `search`, `repo_map`) over spawning `shell` commands for file discovery, directory listing, content search, and inspection.\n\
         {shell_guidance}"
    )
}

/// Render the host environment block for the current host OS, architecture, and shell.
#[must_use]
pub fn host_environment_block() -> String {
    format_host_environment_block(
        std::env::consts::OS,
        std::env::consts::ARCH,
        &detect_host_shell(),
    )
}

fn build_frozen_prefix(
    workspace_root: &Path,
    mode: SessionMode,
    config: &ContextConfig,
    tools: Arc<[ToolSpec]>,
    skills: &[SkillPointer],
    mcp_directory: &[McpServerDirectoryEntry],
    calibrator: &TokenCalibrator,
) -> FrozenPrefixSnapshot {
    let mut parts = Vec::new();
    parts.push(SYSTEM_PROMPT_MD.trim().to_owned());
    parts.push(host_environment_block());
    let mode_instruction = match mode {
        SessionMode::Auto => {
            "`Auto` — Handle simple localized edits immediately. For complex multi-file changes, inspect first and write a concise `## Execution Plan` before applying edits."
        }
        SessionMode::Plan => {
            "`Plan` — Read-only lock. Explore and produce a concrete implementation plan; do not mutate files or run mutating shell commands."
        }
        SessionMode::Direct => {
            "`Direct` — Single-agent execution mode. Inspect, edit, and verify directly."
        }
        SessionMode::Orchestrate => "`Orchestrate` — Multi-role planning and execution mode.",
    };
    parts.push(format!("## Active Mode\n{mode_instruction}"));

    let root_agents = workspace_root.join("AGENTS.md");
    if root_agents.is_file()
        && let Ok(body) = fs::read_to_string(&root_agents)
    {
        parts.push(format!("## Workspace AGENTS.md\n{}", body.trim()));
    }

    // Progressive Disclosure Tier 1 Catalog: compact, deterministically sorted 1-line entries only.
    if !skills.is_empty() {
        let mut sorted_skills = skills.to_vec();
        sorted_skills.sort_by(|a, b| {
            let ka = if a.id.is_empty() { &a.name } else { &a.id };
            let kb = if b.id.is_empty() { &b.name } else { &b.id };
            ka.cmp(kb).then_with(|| a.name.cmp(&b.name))
        });
        let skill_lines: Vec<String> = sorted_skills
            .into_iter()
            .map(|sk| {
                let slug = if sk.id.is_empty() {
                    sk.name.as_str()
                } else {
                    sk.id.as_str()
                };
                format!("- {slug}: {}", sk.trigger)
            })
            .collect();
        parts.push(format!(
            "## Available Skills (call `load_skill(slug)` when relevant)\n{}",
            skill_lines.join("\n")
        ));
    }

    if !mcp_directory.is_empty() {
        let mut sorted_mcp = mcp_directory.to_vec();
        sorted_mcp.sort_by(|a, b| a.server.cmp(&b.server));
        let mcp_lines: Vec<String> = sorted_mcp
            .into_iter()
            .map(|entry| {
                if entry.tool_count == 0 {
                    format!(
                        "- {}: 0 tools (call mcp_search_tools to discover)",
                        entry.server
                    )
                } else {
                    let mut preview = entry.top_tools.join(", ");
                    if entry.tool_count > entry.top_tools.len() {
                        preview.push_str(", ...");
                    }
                    format!("- {}: {} tools ({preview})", entry.server, entry.tool_count)
                }
            })
            .collect();
        parts.push(format!(
            "## MCP Servers (use `mcp_search_tools(query, server?)` then `mcp_call(server, tool, arguments)`)\n{}",
            mcp_lines.join("\n")
        ));
    }

    // Snapshot Repo Map scaled to at most 20% of context_window.
    let max_map_budget = (usize::try_from(config.context_window).unwrap_or(32_768) / 5).max(256);
    let map_budget = config.repo_map_budget_tokens.min(max_map_budget);
    if let Ok((index, _)) = RepoMapIndex::build(workspace_root) {
        let rendered = index.render(&[], map_budget);
        if !rendered.is_empty() {
            parts.push(format!("## Repo Map Snapshot\n{rendered}"));
        }
    }

    let system_message = Message::text(Role::System, parts.join("\n\n"));
    let mut hasher = blake3::Hasher::new();
    if let Ok(msg_bytes) = serde_json::to_vec(&system_message) {
        hasher.update(&msg_bytes);
    }
    if let Ok(tool_bytes) = serde_json::to_vec(&*tools) {
        hasher.update(&tool_bytes);
    }
    let prefix_hash = *hasher.finalize().as_bytes();
    let tokens = calibrator.estimate_message(&system_message);

    FrozenPrefixSnapshot {
        system_message,
        tools,
        prefix_hash,
        tokens,
    }
}

fn format_turns_for_compaction(existing: Option<&CompactionSummary>, turns: &[TailTurn]) -> String {
    let mut out = String::new();
    if let Some(prev) = existing
        && let Ok(prev_json) = serde_json::to_string_pretty(prev)
    {
        out.push_str("### Previous Compaction Summary\n");
        out.push_str(&prev_json);
        out.push_str("\n\n");
    }
    out.push_str("### Turns to Compact\n");
    for t in turns {
        out.push_str(&format!(
            "Turn {} (seq {}..={}):\n",
            t.turn_idx, t.min_seq, t.max_seq
        ));
        for m in &t.messages {
            let text = serde_json::to_string(&m.parts).unwrap_or_default();
            out.push_str(&format!("  [{:?}] {}\n", m.role, text));
        }
    }
    out
}

async fn request_compaction_summary(
    provider: &dyn Provider,
    model: &str,
    transcript: &str,
    schema: &Value,
    cancel: &CancellationToken,
) -> Result<CompactionSummary, AgentError> {
    let mut messages = vec![
        Message::text(Role::System, COMPACTION_PROMPT_MD),
        Message::text(Role::User, transcript),
    ];

    for attempt in 0..=1 {
        let mut req = ChatRequest::new(model, messages.clone());
        req.temperature = 0.0;
        req.max_tokens = 2048;
        req.constraint = Some(Constraint::JsonSchema {
            name: "compaction_summary".to_owned(),
            schema: schema.clone(),
        });

        let mut stream = provider.stream(req, cancel.clone()).await?;
        let mut raw_text = String::new();
        while let Some(ev_res) = stream.next().await {
            match ev_res? {
                ChatEvent::TextDelta(delta) => raw_text.push_str(&delta),
                ChatEvent::Done { .. } => break,
                _ => {}
            }
        }

        let cleaned = strip_json_fences(&raw_text);
        match parse_and_validate_compaction(&cleaned) {
            Ok(summary) => return Ok(summary),
            Err(err_msg) if attempt == 0 => {
                messages.push(Message::text(Role::Assistant, raw_text));
                messages.push(Message::text(
                    Role::User,
                    format!(
                        "Your JSON failed schema validation: {err_msg}. Return ONLY valid JSON matching compaction_summary."
                    ),
                ));
            }
            Err(err_msg) => {
                return Err(AgentError::Context(format!(
                    "compaction summary failed validation after retry: {err_msg}"
                )));
            }
        }
    }

    Err(AgentError::Context("compaction exhausted retries".into()))
}

/// Parse and validate JSON output against the `CompactionSummary` contract.
pub fn parse_and_validate_compaction(raw: &str) -> Result<CompactionSummary, String> {
    let val: Value = serde_json::from_str(raw).map_err(|e| format!("invalid JSON: {e}"))?;
    let required = [
        "goals",
        "constraints",
        "decisions",
        "files",
        "open_tasks",
        "test_status",
        "known_errors",
        "recall_pointers",
    ];
    for key in required {
        if val.get(key).is_none() {
            return Err(format!("missing required field '{key}'"));
        }
    }
    serde_json::from_value(val).map_err(|e| format!("schema mismatch: {e}"))
}

fn strip_json_fences(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```json") {
        return rest.trim_end_matches("```").trim().to_owned();
    }
    if let Some(rest) = trimmed.strip_prefix("```") {
        return rest.trim_end_matches("```").trim().to_owned();
    }
    trimmed.to_owned()
}

fn fallback_compaction_summary(
    existing: Option<&CompactionSummary>,
    turns: &[TailTurn],
) -> CompactionSummary {
    let mut summary = existing.cloned().unwrap_or(CompactionSummary {
        goals: Vec::new(),
        constraints: Vec::new(),
        decisions: Vec::new(),
        files: Vec::new(),
        open_tasks: Vec::new(),
        test_status: "unknown".to_owned(),
        known_errors: Vec::new(),
        recall_pointers: Vec::new(),
    });

    for t in turns {
        if t.min_seq != u64::MAX && t.max_seq >= t.min_seq {
            let topic = t
                .messages
                .first()
                .map(|m| m.joined_text().chars().take(64).collect::<String>())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("turn {}", t.turn_idx));
            summary.recall_pointers.push(RecallPointer {
                from_seq: t.min_seq,
                to_seq: t.max_seq,
                topic,
            });
        }
    }

    if summary.goals.is_empty() {
        summary
            .goals
            .push("Continue active workspace session".to_owned());
    }
    let _ = estimate_tokens_heuristic("");
    summary
}
