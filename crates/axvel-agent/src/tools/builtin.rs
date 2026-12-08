//! Built-in tools wired to `axvel-code`, `axvel-core`, `SkillRegistry`, and `McpHost`.

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use axvel_code::{
    EditBlock, LineAnchor, RepoMapIndex, SearchOptions, edit_file, resolve_contained_path,
    search_workspace,
};
use axvel_inference::providers::ToolSpec;
use ignore::WalkBuilder;
use serde::Deserialize;
use serde_json::{Value, json};
use similar::TextDiff;
use tempfile::NamedTempFile;
use tokio::process::Command;

use crate::error::ToolError;
use crate::mcp::compact_tool_schema;
use crate::policy::Effects;
use crate::tools::{Tool, ToolCtx, ToolOutput, spill_if_needed};

fn resolve_target_path(workspace_root: &Path, raw: &Path) -> PathBuf {
    if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        workspace_root.join(raw)
    }
}

/// Resolve a possibly non-existent write target path inside `workspace_root`, rejecting `..`
/// escapes and symlinks pointing outside `workspace_root`.
fn resolve_contained_write_path(workspace_root: &Path, raw: &Path) -> Result<PathBuf, ToolError> {
    let canon_root = fs::canonicalize(workspace_root)?;
    let candidate = resolve_target_path(workspace_root, raw);

    let rel_check = candidate.strip_prefix(workspace_root).unwrap_or(raw);
    let mut depth: isize = 0;
    for comp in rel_check.components() {
        match comp {
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return Err(ToolError::Execution(format!(
                        "path escapes workspace root: {}",
                        raw.display()
                    )));
                }
            }
            Component::Normal(_) => depth += 1,
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }

    // Walk up until an existing ancestor is found and canonicalize it to catch symlink escapes.
    let mut probe = candidate.clone();
    let mut missing_suffix = Vec::new();
    while !probe.exists() {
        let Some(name) = probe.file_name() else {
            break;
        };
        missing_suffix.push(name.to_os_string());
        let Some(parent) = probe.parent() else {
            break;
        };
        probe = parent.to_path_buf();
    }

    let canon_ancestor = fs::canonicalize(&probe)?;
    if !canon_ancestor.starts_with(&canon_root) {
        return Err(ToolError::Execution(format!(
            "path escapes workspace root via symlink: {}",
            raw.display()
        )));
    }

    let mut out = canon_ancestor;
    for seg in missing_suffix.into_iter().rev() {
        out.push(seg);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 1. read_file
// ---------------------------------------------------------------------------

/// Read a workspace file with line numbers and turn-level deduplication.
pub struct ReadFileTool {
    spec: ToolSpec,
}

impl ReadFileTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "read_file".to_owned(),
                description: "Read a workspace file (with optional 1-based line range).".to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "start_line": { "type": "integer", "minimum": 1 },
                        "end_line": { "type": "integer", "minimum": 1 }
                    },
                    "required": ["path"],
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for ReadFileTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct ReadFileArgs {
    path: PathBuf,
    #[serde(default)]
    start_line: Option<usize>,
    #[serde(default)]
    end_line: Option<usize>,
}

#[async_trait]
impl Tool for ReadFileTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, workspace_root: &Path, args: &Value) -> Effects {
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .map(|p| resolve_target_path(workspace_root, Path::new(p)))
            .into_iter()
            .collect();
        Effects::Read(path)
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: ReadFileArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let resolved = resolve_contained_path(ctx.workspace_root, &parsed.path)?;
        let raw_bytes = fs::read(&resolved)?;
        let hash = *blake3::hash(&raw_bytes).as_bytes();

        if let Ok(tracker) = ctx.read_tracker.lock()
            && let Some(prev_turn) =
                tracker.check_unchanged(&resolved, parsed.start_line, parsed.end_line, &hash)
        {
            let rel = resolved
                .strip_prefix(ctx.workspace_root)
                .unwrap_or(&resolved);
            let msg = format!("unchanged since turn {prev_turn}: {}", rel.display());
            return Ok(ToolOutput {
                content: msg.clone(),
                ok: true,
                summary: msg,
                output_blob: None,
                mutated_paths: Vec::new(),
                accessed_paths: vec![resolved],
                disclosed_skills: Vec::new(),
                described_tools: Vec::new(),
            });
        }

        let text = String::from_utf8_lossy(&raw_bytes);
        let lines: Vec<&str> = text.lines().collect();
        let start = parsed.start_line.unwrap_or(1).max(1);
        let end = parsed.end_line.unwrap_or(lines.len()).min(lines.len());

        let mut numbered = String::new();
        if start <= end {
            for idx in start..=end {
                if let Some(line) = lines.get(idx - 1) {
                    numbered.push_str(&format!("{idx:>4} | {line}\n"));
                }
            }
        }

        if let Ok(mut tracker) = ctx.read_tracker.lock() {
            tracker.record(
                resolved.clone(),
                parsed.start_line,
                parsed.end_line,
                hash,
                ctx.turn_idx,
            );
        }

        let (content, output_blob) =
            spill_if_needed(numbered, ctx.spill_threshold_bytes, ctx.blobs, ctx.store).await?;

        Ok(ToolOutput {
            content,
            ok: true,
            summary: format!("read {}", parsed.path.display()),
            output_blob,
            mutated_paths: Vec::new(),
            accessed_paths: vec![resolved],
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------
// 2. list_dir
// ---------------------------------------------------------------------------

/// List files and directories inside the workspace respecting `.gitignore`.
pub struct ListDirTool {
    spec: ToolSpec,
}

impl ListDirTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "list_dir".to_owned(),
                description: "List workspace files/directories respecting .gitignore.".to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "max_depth": { "type": "integer", "minimum": 1, "maximum": 10 }
                    },
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for ListDirTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize, Default)]
struct ListDirArgs {
    #[serde(default)]
    path: Option<PathBuf>,
    #[serde(default)]
    max_depth: Option<usize>,
}

#[async_trait]
impl Tool for ListDirTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, workspace_root: &Path, args: &Value) -> Effects {
        let target = args
            .get("path")
            .and_then(Value::as_str)
            .map(|p| resolve_target_path(workspace_root, Path::new(p)))
            .unwrap_or_else(|| workspace_root.to_path_buf());
        Effects::Read(vec![target])
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: ListDirArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let target = match parsed.path {
            Some(ref rel) => resolve_contained_path(ctx.workspace_root, rel)?,
            None => fs::canonicalize(ctx.workspace_root)?,
        };
        let depth = parsed.max_depth.unwrap_or(2).clamp(1, 10);

        let mut entries = Vec::new();
        let walker = WalkBuilder::new(&target)
            .max_depth(Some(depth))
            .hidden(true)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true)
            .require_git(false)
            .sort_by_file_name(std::cmp::Ord::cmp)
            .build();

        for entry_res in walker {
            let Ok(entry) = entry_res else {
                continue;
            };
            let p = entry.path();
            if p == target {
                continue;
            }
            let rel = p.strip_prefix(&target).unwrap_or(p);
            let mut label = rel.to_string_lossy().replace('\\', "/");
            if entry.file_type().is_some_and(|ft| ft.is_dir()) {
                label.push('/');
            }
            entries.push(label);
            if entries.len() >= 500 {
                entries.push("... (truncated at 500 entries)".to_owned());
                break;
            }
        }

        let body = if entries.is_empty() {
            "(empty directory)".to_owned()
        } else {
            entries.join("\n")
        };
        let (content, output_blob) =
            spill_if_needed(body, ctx.spill_threshold_bytes, ctx.blobs, ctx.store).await?;

        Ok(ToolOutput {
            content,
            ok: true,
            summary: format!("listed {} entries", entries.len()),
            output_blob,
            mutated_paths: Vec::new(),
            accessed_paths: vec![target],
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------
// 3. search
// ---------------------------------------------------------------------------

/// Ripgrep regex search across the workspace via `axvel_code::search_workspace`.
pub struct SearchTool {
    spec: ToolSpec,
}

impl SearchTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "search".to_owned(),
                description: "Search workspace files with ripgrep regex and optional glob."
                    .to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "pattern": { "type": "string" },
                        "glob": { "type": "string" },
                        "case_insensitive": { "type": "boolean" },
                        "max_matches": { "type": "integer", "minimum": 1, "maximum": 500 }
                    },
                    "required": ["pattern"],
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for SearchTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct SearchArgs {
    pattern: String,
    #[serde(default)]
    glob: Option<String>,
    #[serde(default)]
    case_insensitive: bool,
    #[serde(default)]
    max_matches: Option<usize>,
}

#[async_trait]
impl Tool for SearchTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, workspace_root: &Path, _args: &Value) -> Effects {
        Effects::Read(vec![workspace_root.to_path_buf()])
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: SearchArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let mut opts = SearchOptions::new(parsed.pattern);
        opts.glob = parsed.glob;
        opts.case_insensitive = parsed.case_insensitive;
        opts.max_matches = parsed.max_matches.unwrap_or(100).clamp(1, 500);

        let matches = search_workspace(ctx.workspace_root, &opts)?;
        let count = matches.len();
        let formatted = if matches.is_empty() {
            "No matches found.".to_owned()
        } else {
            matches
                .into_iter()
                .map(|m| {
                    format!(
                        "{}:{}: {}",
                        m.path.to_string_lossy().replace('\\', "/"),
                        m.line,
                        m.text
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        let (content, output_blob) =
            spill_if_needed(formatted, ctx.spill_threshold_bytes, ctx.blobs, ctx.store).await?;

        Ok(ToolOutput {
            content,
            ok: true,
            summary: format!("{count} search match(es)"),
            output_blob,
            mutated_paths: Vec::new(),
            accessed_paths: Vec::new(),
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------
// 4. repo_map
// ---------------------------------------------------------------------------

/// Render a personalized PageRank repository map within a token budget.
pub struct RepoMapTool {
    spec: ToolSpec,
}

impl RepoMapTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "repo_map".to_owned(),
                description: "Generate a PageRank-ranked symbol map of the repository.".to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "focus": {
                            "type": "array",
                            "items": { "type": "string" }
                        },
                        "budget": { "type": "integer", "minimum": 100, "maximum": 16000 }
                    },
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for RepoMapTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize, Default)]
struct RepoMapArgs {
    #[serde(default)]
    focus: Vec<PathBuf>,
    #[serde(default)]
    budget: Option<usize>,
}

#[async_trait]
impl Tool for RepoMapTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, workspace_root: &Path, _args: &Value) -> Effects {
        Effects::Read(vec![workspace_root.to_path_buf()])
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: RepoMapArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let (index, stats) = RepoMapIndex::build(ctx.workspace_root)?;
        let budget = parsed.budget.unwrap_or(2048).clamp(100, 16_000);
        let rendered = index.render(&parsed.focus, budget);
        let body = if rendered.is_empty() {
            "(no supported source files indexed)".to_owned()
        } else {
            rendered
        };
        let (content, output_blob) =
            spill_if_needed(body, ctx.spill_threshold_bytes, ctx.blobs, ctx.store).await?;

        Ok(ToolOutput {
            content,
            ok: true,
            summary: format!("repo map ({} files)", stats.total_files),
            output_blob,
            mutated_paths: Vec::new(),
            accessed_paths: Vec::new(),
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------
// 5. edit_file
// ---------------------------------------------------------------------------

/// Patch a workspace file using `axvel_code::edit_file` (`SEARCH/REPLACE` blocks).
pub struct EditFileTool {
    spec: ToolSpec,
}

impl EditFileTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "edit_file".to_owned(),
                description: "Apply targeted SEARCH/REPLACE edit blocks to an existing file."
                    .to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "blocks": {
                            "type": "array",
                            "minItems": 1,
                            "items": {
                                "type": "object",
                                "properties": {
                                    "search": { "type": "string" },
                                    "replace": { "type": "string" },
                                    "anchor": {
                                        "type": "object",
                                        "properties": {
                                            "anchor_line": { "type": "integer", "minimum": 1 },
                                            "expected_prefix": { "type": "string" }
                                        },
                                        "required": ["anchor_line", "expected_prefix"]
                                    }
                                },
                                "required": ["search", "replace"]
                            }
                        }
                    },
                    "required": ["path", "blocks"],
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for EditFileTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct EditBlockArg {
    search: String,
    replace: String,
    #[serde(default)]
    anchor: Option<LineAnchor>,
}

#[derive(Deserialize)]
struct EditFileArgs {
    path: PathBuf,
    blocks: Vec<EditBlockArg>,
}

#[async_trait]
impl Tool for EditFileTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, workspace_root: &Path, args: &Value) -> Effects {
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .map(|p| resolve_target_path(workspace_root, Path::new(p)))
            .into_iter()
            .collect();
        Effects::Write(path)
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: EditFileArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        if parsed.blocks.is_empty() {
            return Err(ToolError::InvalidArgs(
                "blocks array must contain at least one edit block".into(),
            ));
        }

        let resolved = resolve_contained_path(ctx.workspace_root, &parsed.path)?;
        let before = fs::read_to_string(&resolved).unwrap_or_default();

        let blocks: Vec<EditBlock> = parsed
            .blocks
            .into_iter()
            .map(|b| EditBlock {
                search: b.search,
                replace: b.replace,
                anchor: b.anchor,
            })
            .collect();

        let result = edit_file(ctx.workspace_root, &parsed.path, &blocks)?;
        let after = fs::read_to_string(&result.path).unwrap_or_default();

        if let Ok(mut tracker) = ctx.read_tracker.lock() {
            tracker.invalidate(&result.path);
        }

        let diff = TextDiff::from_lines(&before, &after)
            .unified_diff()
            .context_radius(2)
            .header(
                &parsed.path.to_string_lossy(),
                &parsed.path.to_string_lossy(),
            )
            .to_string();

        let body = format!(
            "Applied {} block(s) to {} (strategies: {:?})\n{}",
            result.strategies.len(),
            parsed.path.display(),
            result.strategies,
            diff
        );
        let (content, output_blob) =
            spill_if_needed(body, ctx.spill_threshold_bytes, ctx.blobs, ctx.store).await?;

        Ok(ToolOutput {
            content,
            ok: true,
            summary: format!("edited {}", parsed.path.display()),
            output_blob,
            mutated_paths: vec![result.path],
            accessed_paths: Vec::new(),
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------
// 6. write_file
// ---------------------------------------------------------------------------

/// Atomically create or overwrite a file inside the workspace.
pub struct WriteFileTool {
    spec: ToolSpec,
}

impl WriteFileTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "write_file".to_owned(),
                description: "Atomically create or overwrite a workspace file.".to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "content": { "type": "string" }
                    },
                    "required": ["path", "content"],
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for WriteFileTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct WriteFileArgs {
    path: PathBuf,
    content: String,
}

#[async_trait]
impl Tool for WriteFileTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, workspace_root: &Path, args: &Value) -> Effects {
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .map(|p| resolve_target_path(workspace_root, Path::new(p)))
            .into_iter()
            .collect();
        Effects::Write(path)
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: WriteFileArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let target = resolve_contained_write_path(ctx.workspace_root, &parsed.path)?;

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let parent = target
            .parent()
            .ok_or_else(|| ToolError::Execution("target path has no parent directory".into()))?;
        let mut tmp = NamedTempFile::new_in(parent)?;
        tmp.write_all(parsed.content.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(&target).map_err(|e| ToolError::Io(e.error))?;

        if let Ok(mut tracker) = ctx.read_tracker.lock() {
            tracker.invalidate(&target);
        }

        let summary = format!(
            "wrote {} ({} bytes)",
            parsed.path.display(),
            parsed.content.len()
        );
        Ok(ToolOutput {
            content: summary.clone(),
            ok: true,
            summary,
            output_blob: None,
            mutated_paths: vec![target],
            accessed_paths: Vec::new(),
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------
// 7. shell
// ---------------------------------------------------------------------------

/// Scoped non-PTY command execution inside the workspace with timeout and spill-over.
pub struct ShellTool {
    spec: ToolSpec,
}

impl ShellTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "shell".to_owned(),
                description: "Execute a non-interactive shell command inside the workspace."
                    .to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "command": { "type": "string" },
                        "cwd": { "type": "string" },
                        "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 300 }
                    },
                    "required": ["command"],
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for ShellTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct ShellArgs {
    command: String,
    #[serde(default)]
    cwd: Option<PathBuf>,
    #[serde(default)]
    timeout_secs: Option<u64>,
}

#[async_trait]
impl Tool for ShellTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, workspace_root: &Path, args: &Value) -> Effects {
        let cmd = args
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let cwd = args
            .get("cwd")
            .and_then(Value::as_str)
            .map(|p| resolve_target_path(workspace_root, Path::new(p)))
            .or_else(|| Some(workspace_root.to_path_buf()));
        Effects::Exec { cmd, cwd }
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: ShellArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        if parsed.command.trim().is_empty() {
            return Err(ToolError::InvalidArgs("command cannot be empty".into()));
        }

        let workdir = match parsed.cwd {
            Some(ref rel) => resolve_contained_path(ctx.workspace_root, rel)?,
            None => fs::canonicalize(ctx.workspace_root)?,
        };
        if !workdir.is_dir() {
            return Err(ToolError::InvalidArgs(format!(
                "cwd is not a directory: {}",
                workdir.display()
            )));
        }

        let timeout_secs = parsed.timeout_secs.unwrap_or(60).clamp(1, 300);

        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("cmd");
            c.arg("/C").arg(&parsed.command);
            c
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = Command::new("sh");
            c.arg("-c").arg(&parsed.command);
            c
        };

        cmd.current_dir(&workdir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let child = cmd.spawn()?;
        let output = tokio::select! {
            () = ctx.cancel.cancelled() => {
                return Err(ToolError::Execution("command cancelled".into()));
            }
            res = tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait_with_output()) => {
                match res {
                    Ok(io_res) => io_res?,
                    Err(_) => return Err(ToolError::Timeout(timeout_secs)),
                }
            }
        };

        let exit_code = output.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let combined =
            format!("exit_code: {exit_code}\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}");

        let (content, output_blob) =
            spill_if_needed(combined, ctx.spill_threshold_bytes, ctx.blobs, ctx.store).await?;

        Ok(ToolOutput {
            content,
            ok: output.status.success(),
            summary: format!("shell exited {exit_code}"),
            output_blob,
            mutated_paths: Vec::new(),
            accessed_paths: vec![workdir],
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------
// 8. read_output
// ---------------------------------------------------------------------------

/// Page through an oversized tool output spilled to the BLAKE3 [`BlobStore`].
pub struct ReadOutputTool {
    spec: ToolSpec,
}

impl ReadOutputTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "read_output".to_owned(),
                description: "Page through a spilled tool output blob by byte offset and limit."
                    .to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "blob_id": { "type": "string" },
                        "offset": { "type": "integer", "minimum": 0 },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 65536 }
                    },
                    "required": ["blob_id"],
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for ReadOutputTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct ReadOutputArgs {
    blob_id: String,
    #[serde(default)]
    offset: Option<u64>,
    #[serde(default)]
    limit: Option<usize>,
}

#[async_trait]
impl Tool for ReadOutputTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, _workspace_root: &Path, _args: &Value) -> Effects {
        Effects::None
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: ReadOutputArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let offset = parsed.offset.unwrap_or(0);
        let limit = parsed.limit.unwrap_or(4096).clamp(1, 65_536);

        let chunk = ctx.blobs.read_range(&parsed.blob_id, offset, limit)?;
        let len = chunk.len();
        let text = String::from_utf8_lossy(&chunk).into_owned();
        let body = format!(
            "[blob {} offset={} len={}]\n{}",
            parsed.blob_id, offset, len, text
        );

        Ok(ToolOutput::success(
            body,
            format!("read {len} bytes from blob"),
        ))
    }
}

// ---------------------------------------------------------------------------
// 9. recall
// ---------------------------------------------------------------------------

/// Recall archived conversation messages from SQLite by sequence range after compaction.
pub struct RecallTool {
    spec: ToolSpec,
}

impl RecallTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "recall".to_owned(),
                description: "Expand archived conversation turns from SQLite by message seq range."
                    .to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "from_seq": { "type": "integer", "minimum": 1 },
                        "to_seq": { "type": "integer", "minimum": 1 }
                    },
                    "required": ["from_seq", "to_seq"],
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for RecallTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct RecallArgs {
    from_seq: u64,
    to_seq: u64,
}

#[async_trait]
impl Tool for RecallTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, _workspace_root: &Path, _args: &Value) -> Effects {
        Effects::None
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: RecallArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        if parsed.to_seq < parsed.from_seq {
            return Err(ToolError::InvalidArgs("to_seq must be >= from_seq".into()));
        }

        let msgs = ctx
            .store
            .list_messages_in_range(ctx.session_id, parsed.from_seq, parsed.to_seq)
            .await?;

        let count = msgs.len();
        let formatted = if msgs.is_empty() {
            format!(
                "No messages found in seq range {}..={}.",
                parsed.from_seq, parsed.to_seq
            )
        } else {
            msgs.into_iter()
                .map(|m| {
                    let body =
                        serde_json::to_string(&m.content_json).unwrap_or_else(|_| "{}".to_owned());
                    format!("[seq={} role={}] {}", m.seq, m.role, body)
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        let (content, output_blob) =
            spill_if_needed(formatted, ctx.spill_threshold_bytes, ctx.blobs, ctx.store).await?;

        Ok(ToolOutput {
            content,
            ok: true,
            summary: format!("recalled {count} message(s)"),
            output_blob,
            mutated_paths: Vec::new(),
            accessed_paths: Vec::new(),
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------
// 10. load_skill
// ---------------------------------------------------------------------------

/// Lazily load a skill body from `SkillRegistry` with per-session deduplication.
pub struct LoadSkillTool {
    spec: ToolSpec,
}

impl LoadSkillTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "load_skill".to_owned(),
                description: "Load the full SKILL.md instructions for an enabled skill slug."
                    .to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "slug": { "type": "string", "description": "Skill slug listed in Available Skills" }
                    },
                    "required": ["slug"],
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for LoadSkillTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct LoadSkillArgs {
    #[serde(alias = "name")]
    slug: String,
}

#[async_trait]
impl Tool for LoadSkillTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, _workspace_root: &Path, _args: &Value) -> Effects {
        Effects::None
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: LoadSkillArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let doc = {
            let guard = ctx
                .skills
                .read()
                .map_err(|_| ToolError::Execution("skill registry lock poisoned".into()))?;
            guard
                .load_body(&parsed.slug)
                .map_err(|e| ToolError::NotFound(e.to_string()))?
                .clone()
        };

        let already_loaded = {
            let mut loaded = ctx
                .loaded_skills
                .lock()
                .map_err(|_| ToolError::Execution("loaded_skills lock poisoned".into()))?;
            !loaded.insert(doc.id.clone())
        };

        if already_loaded {
            return Ok(ToolOutput::success(
                format!(
                    "Skill '{}' is already loaded in this session. Refer to the previously disclosed instructions above.",
                    doc.id
                ),
                format!("skill '{}' already loaded (deduplicated)", doc.id),
            ));
        }

        let content = format!("[Skill: {}]\n{}", doc.id, doc.body);
        Ok(ToolOutput {
            content,
            ok: true,
            summary: format!("loaded skill '{}'", doc.id),
            output_blob: None,
            mutated_paths: Vec::new(),
            accessed_paths: Vec::new(),
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------
// 11. mcp_search_tools
// ---------------------------------------------------------------------------

/// Lazily search MCP tools and return concise, boilerplate-stripped JSON schemas (max 5 by default).
pub struct McpSearchToolsTool {
    spec: ToolSpec,
}

impl McpSearchToolsTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "mcp_search_tools".to_owned(),
                description:
                    "Search enabled MCP servers for matching tools and return concise argument schemas."
                        .to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Keyword(s) describing the capability or tool name" },
                        "server": { "type": "string", "description": "Optional MCP server name to restrict search" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 10, "description": "Maximum results to return (default 5)" }
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for McpSearchToolsTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct McpSearchToolsArgs {
    query: String,
    #[serde(default)]
    server: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[async_trait]
impl Tool for McpSearchToolsTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, _workspace_root: &Path, _args: &Value) -> Effects {
        Effects::None
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: McpSearchToolsArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let limit = parsed.limit.unwrap_or(5).clamp(1, 10);
        let matches = ctx
            .mcp
            .search_tools(&parsed.query, parsed.server.as_deref(), limit)
            .await
            .map_err(|e| ToolError::Execution(e.to_string()))?;

        if matches.is_empty() {
            return Ok(ToolOutput::success(
                "No matching MCP tools found.",
                "0 matching MCP tools",
            ));
        }

        let compact: Vec<Value> = matches.iter().map(compact_tool_schema).collect();
        let serialized = serde_json::to_string_pretty(&compact).unwrap_or_else(|_| "[]".to_owned());
        let (content, output_blob) =
            spill_if_needed(serialized, ctx.spill_threshold_bytes, ctx.blobs, ctx.store).await?;

        Ok(ToolOutput {
            content,
            ok: true,
            summary: format!("found {} matching MCP tool(s)", matches.len()),
            output_blob,
            mutated_paths: Vec::new(),
            accessed_paths: Vec::new(),
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------
// 12. mcp_call
// ---------------------------------------------------------------------------

/// Invoke an MCP server tool via [`McpHost`] through policy/approval gating.
pub struct McpCallTool {
    spec: ToolSpec,
}

impl McpCallTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "mcp_call".to_owned(),
                description: "Invoke an MCP server tool by server, tool name, and arguments."
                    .to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "server": { "type": "string" },
                        "tool": { "type": "string" },
                        "arguments": { "type": "object" }
                    },
                    "required": ["server", "tool"],
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for McpCallTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct McpCallArgs {
    server: String,
    tool: String,
    #[serde(default)]
    arguments: Option<Value>,
}

#[async_trait]
impl Tool for McpCallTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, _workspace_root: &Path, args: &Value) -> Effects {
        let server = args.get("server").and_then(Value::as_str).unwrap_or("mcp");
        let tool = args
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        Effects::Net(format!("mcp://{server}/{tool}"))
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: McpCallArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let arguments = parsed.arguments.unwrap_or_else(|| json!({}));
        let raw_output = ctx
            .mcp
            .call_tool(&parsed.server, &parsed.tool, arguments)
            .await
            .map_err(|e| ToolError::Execution(e.to_string()))?;

        let (content, output_blob) =
            spill_if_needed(raw_output, ctx.spill_threshold_bytes, ctx.blobs, ctx.store).await?;

        Ok(ToolOutput {
            content,
            ok: true,
            summary: format!("called MCP {}.{}", parsed.server, parsed.tool),
            output_blob,
            mutated_paths: Vec::new(),
            accessed_paths: Vec::new(),
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}
