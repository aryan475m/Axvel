//! Fixed tool registry, spill-over blob paging, file read deduplication,
//! and lazy nested `AGENTS.md` discovery.

pub mod browser;
pub mod builtin;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use async_trait::async_trait;
use axvel_browser::BrowserManager;
use axvel_core::{BlobStore, Store};
use axvel_inference::providers::ToolSpec;
use axvel_protocol::ids::SessionId;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::error::ToolError;
use crate::mcp::McpHost;
use crate::policy::Effects;
use crate::skills::SkillRegistry;

/// Runtime execution context passed to every [`Tool::call`].
pub struct ToolCtx<'a> {
    /// Active session identifier.
    pub session_id: &'a SessionId,
    /// Current 1-based turn index.
    pub turn_idx: u32,
    /// Workspace root directory.
    pub workspace_root: &'a Path,
    /// Persistent SQLite store.
    pub store: &'a Store,
    /// Content-addressed blob store for oversized output spill-over.
    pub blobs: &'a BlobStore,
    /// Byte threshold above which tool output is spilled to `blobs`.
    pub spill_threshold_bytes: usize,
    /// Per-session file read deduplication cache.
    pub read_tracker: &'a Mutex<ReadTracker>,
    /// Per-session deduplication set of skill slugs already disclosed into context.
    pub loaded_skills: &'a Mutex<HashSet<String>>,
    /// Shared skill registry.
    pub skills: &'a RwLock<SkillRegistry>,
    /// Supervised MCP host.
    pub mcp: &'a McpHost,
    /// Optional headless browser manager.
    pub browser: Option<&'a BrowserManager>,
    /// Cancellation token for the active turn.
    pub cancel: &'a CancellationToken,
}

/// Structured output returned by a [`Tool`].
#[derive(Debug, Clone)]
pub struct ToolOutput {
    /// Textual result fed back to the model (may be head+tail+handle if spilled).
    pub content: String,
    /// Whether the tool completed without logical failure.
    pub ok: bool,
    /// Concise 1-line summary emitted on `tool.finished`.
    pub summary: String,
    /// Optional BLAKE3 hash if output spilled to the blob store.
    pub output_blob: Option<String>,
    /// Workspace paths modified by this call (triggers repo delta & nested AGENTS.md checks).
    pub mutated_paths: Vec<PathBuf>,
    /// Workspace paths read/inspected by this call (triggers nested AGENTS.md & file slice tracking).
    pub accessed_paths: Vec<PathBuf>,
    /// Newly disclosed `(skill_name, body)` pairs from `load_skill`.
    pub disclosed_skills: Vec<(String, String)>,
    /// Newly described `(server.tool, schema)` pairs from `describe_tool`.
    pub described_tools: Vec<(String, Value)>,
}

impl ToolOutput {
    /// Construct a successful plain-text tool output.
    #[must_use]
    pub fn success(content: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            ok: true,
            summary: summary.into(),
            output_blob: None,
            mutated_paths: Vec::new(),
            accessed_paths: Vec::new(),
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        }
    }
}

/// Unified tool contract implemented by all built-in tools.
#[async_trait]
pub trait Tool: Send + Sync {
    /// Tool specification (name, 1-line description, JSON Schema parameters).
    fn spec(&self) -> &ToolSpec;

    /// Declare side effects for policy inspection before executing.
    fn effects(&self, workspace_root: &Path, args: &Value) -> Effects;

    /// Execute the tool with parsed JSON `args`.
    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError>;
}

type ReadCacheKey = (PathBuf, Option<usize>, Option<usize>);
type ReadCacheValue = ([u8; 32], u32);

/// Tracks previously read file slices `(path, start_line, end_line) -> (blake3, turn_idx)`
/// to avoid flooding the prompt with unchanged re-reads.
#[derive(Debug, Default)]
pub struct ReadTracker {
    entries: HashMap<ReadCacheKey, ReadCacheValue>,
}

impl ReadTracker {
    /// Create an empty read tracker.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Check if `(path, start_line, end_line)` already matches `hash`.
    #[must_use]
    pub fn check_unchanged(
        &self,
        path: &Path,
        start_line: Option<usize>,
        end_line: Option<usize>,
        hash: &[u8; 32],
    ) -> Option<u32> {
        self.entries
            .get(&(path.to_path_buf(), start_line, end_line))
            .and_then(|(prev_hash, turn)| if prev_hash == hash { Some(*turn) } else { None })
    }

    /// Record a completed file read at `turn_idx`.
    pub fn record(
        &mut self,
        path: PathBuf,
        start_line: Option<usize>,
        end_line: Option<usize>,
        hash: [u8; 32],
        turn_idx: u32,
    ) {
        self.entries
            .insert((path, start_line, end_line), (hash, turn_idx));
    }

    /// Invalidate cached entries for `path` after a write/edit.
    pub fn invalidate(&mut self, path: &Path) {
        self.entries.retain(|(p, _, _), _| p != path);
    }
}

/// Spill `content` into the BLAKE3 [`BlobStore`] and SQLite `blobs` index if its byte length
/// exceeds `threshold_bytes`. Returns `(inline_or_truncated_text, Some(blob_hash))`.
pub async fn spill_if_needed(
    content: String,
    threshold_bytes: usize,
    blobs: &BlobStore,
    store: &Store,
) -> Result<(String, Option<String>), ToolError> {
    if threshold_bytes == 0 || content.len() <= threshold_bytes {
        return Ok((content, None));
    }

    let entry = blobs.put_bytes(content.as_bytes(), "text/plain; charset=utf-8")?;
    store
        .record_blob(&entry.hash, entry.bytes, &entry.mime)
        .await?;

    let head_budget = (threshold_bytes / 3).max(512);
    let tail_budget = (threshold_bytes / 3).max(512);
    let head = take_prefix_chars(&content, head_budget);
    let tail = take_suffix_chars(&content, tail_budget);

    let truncated = format!(
        "{head}\n\n... [output spilled: {} bytes total; blob_id=\"{}\" — call `read_output` with blob_id, offset, limit to inspect] ...\n\n{tail}",
        content.len(),
        entry.hash
    );
    Ok((truncated, Some(entry.hash)))
}

fn take_prefix_chars(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn take_suffix_chars(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut start = s.len().saturating_sub(max_bytes);
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    &s[start..]
}

/// Discover nested `AGENTS.md` files along ancestor directories strictly inside `workspace_root`
/// up to `touched_path`, skipping any paths already in `already_disclosed`.
pub fn discover_nested_agents_md(
    workspace_root: &Path,
    touched_path: &Path,
    already_disclosed: &mut HashSet<PathBuf>,
) -> Vec<(PathBuf, String)> {
    let Ok(canon_root) = fs::canonicalize(workspace_root) else {
        return Vec::new();
    };
    let candidate = if touched_path.is_absolute() {
        touched_path.to_path_buf()
    } else {
        workspace_root.join(touched_path)
    };
    let start_dir = if candidate.is_dir() {
        candidate
    } else {
        candidate
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| workspace_root.to_path_buf())
    };
    let Ok(canon_dir) = fs::canonicalize(&start_dir) else {
        return Vec::new();
    };
    if !canon_dir.starts_with(&canon_root) {
        return Vec::new();
    }

    let mut dirs = Vec::new();
    let mut cur = canon_dir.as_path();
    while cur != canon_root && cur.starts_with(&canon_root) {
        dirs.push(cur.to_path_buf());
        match cur.parent() {
            Some(p) => cur = p,
            None => break,
        }
    }
    dirs.reverse();

    let mut discovered = Vec::new();
    for dir in dirs {
        let agents_file = dir.join("AGENTS.md");
        if agents_file.is_file()
            && !already_disclosed.contains(&agents_file)
            && let Ok(body) = fs::read_to_string(&agents_file)
        {
            already_disclosed.insert(agents_file.clone());
            let rel = agents_file
                .strip_prefix(&canon_root)
                .unwrap_or(&agents_file)
                .to_path_buf();
            discovered.push((rel, body));
        }
    }
    discovered
}

/// Fixed registry holding the 19 core, browser, and meta tools in deterministic order.
pub struct ToolRegistry {
    tools: BTreeMap<String, Arc<dyn Tool>>,
    specs: Arc<[ToolSpec]>,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::standard()
    }
}

impl ToolRegistry {
    /// Construct the fixed tool registry with default browser URL rules.
    #[must_use]
    pub fn standard() -> Self {
        Self::with_browser_allow_file_urls(false)
    }

    /// Construct the fixed tool registry configuring whether `file://` URLs are allowed.
    #[must_use]
    pub fn with_browser_allow_file_urls(allow_file_urls: bool) -> Self {
        let items: Vec<Arc<dyn Tool>> = vec![
            Arc::new(builtin::ReadFileTool::new()),
            Arc::new(builtin::ListDirTool::new()),
            Arc::new(builtin::SearchTool::new()),
            Arc::new(builtin::RepoMapTool::new()),
            Arc::new(builtin::EditFileTool::new()),
            Arc::new(builtin::WriteFileTool::new()),
            Arc::new(builtin::ShellTool::new()),
            Arc::new(builtin::ReadOutputTool::new()),
            Arc::new(builtin::RecallTool::new()),
            Arc::new(builtin::LoadSkillTool::new()),
            Arc::new(builtin::McpSearchToolsTool::new()),
            Arc::new(builtin::McpCallTool::new()),
            Arc::new(browser::BrowserNavigateTool::new(allow_file_urls)),
            Arc::new(browser::BrowserSnapshotTool::new()),
            Arc::new(browser::BrowserClickTool::new()),
            Arc::new(browser::BrowserTypeTool::new()),
            Arc::new(browser::BrowserConsoleTool::new()),
            Arc::new(browser::BrowserScreenshotTool::new()),
            Arc::new(browser::BrowserEvalTool::new()),
        ];

        let mut tools = BTreeMap::new();
        for t in items {
            tools.insert(t.spec().name.clone(), t);
        }
        let specs: Arc<[ToolSpec]> = tools
            .values()
            .map(|t| t.spec().clone())
            .collect::<Vec<_>>()
            .into();

        Self { tools, specs }
    }

    /// Return the fixed, sorted tool schema slice for `ChatRequest::tools`.
    #[must_use]
    pub fn specs(&self) -> Arc<[ToolSpec]> {
        Arc::clone(&self.specs)
    }

    /// Look up a registered tool by name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }
}
