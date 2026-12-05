//! Read-only workspace file listing and path-contained file reading for `axvel-daemon`.

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path};

use axvel_code::{CodeError, resolve_contained_path};
use axvel_protocol::methods::{
    WorkspaceFileEntry, WorkspaceListFilesResult, WorkspaceReadFileResult,
};
use ignore::WalkBuilder;

use crate::error::DaemonError;

const DEFAULT_LIST_LIMIT: usize = 2_000;
const MAX_LIST_LIMIT: usize = 5_000;
const MAX_WALK_ENTRIES: usize = 25_000;
const MAX_READ_BYTES: usize = 1_048_576;

/// List non-ignored files inside `workspace`, bounded by `limit` and optionally ranked by `query`.
pub fn list_workspace_files(
    workspace: &Path,
    query: Option<&str>,
    limit: Option<usize>,
) -> Result<WorkspaceListFilesResult, DaemonError> {
    let canon_root = std::fs::canonicalize(workspace)?;
    if !canon_root.is_dir() {
        return Err(DaemonError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("workspace directory not found: {}", workspace.display()),
        )));
    }

    let max_results = limit.unwrap_or(DEFAULT_LIST_LIMIT).clamp(1, MAX_LIST_LIMIT);
    let clean_query = query
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(str::to_ascii_lowercase);

    let mut builder = WalkBuilder::new(&canon_root);
    builder
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .ignore(true)
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            !matches!(
                name.as_ref(),
                ".git" | ".axvel" | "target" | "node_modules" | ".svelte-kit" | "dist"
            )
        });

    let mut walked = 0_usize;
    let mut walk_truncated = false;
    let mut collected: Vec<(i32, WorkspaceFileEntry)> = Vec::new();

    for entry in builder.build().flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        walked += 1;
        if walked > MAX_WALK_ENTRIES {
            walk_truncated = true;
            break;
        }
        let Ok(rel) = path.strip_prefix(&canon_root) else {
            continue;
        };
        let norm_path = rel.to_string_lossy().replace('\\', "/");
        if norm_path.is_empty() {
            continue;
        }

        let score = match clean_query.as_deref() {
            Some(q) => {
                let Some(s) = score_file_match(&norm_path, q) else {
                    continue;
                };
                s
            }
            None => 0,
        };

        let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());

        collected.push((
            score,
            WorkspaceFileEntry {
                path: norm_path,
                size_bytes,
                extension,
            },
        ));
    }

    if clean_query.is_some() {
        collected.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.path.cmp(&b.1.path)));
    } else {
        collected.sort_by(|a, b| a.1.path.cmp(&b.1.path));
    }

    let truncated = walk_truncated || collected.len() > max_results;
    let files = collected
        .into_iter()
        .take(max_results)
        .map(|(_, entry)| entry)
        .collect();

    Ok(WorkspaceListFilesResult { files, truncated })
}

/// Read a bounded UTF-8 slice of `path` inside `workspace`, rejecting path traversal and symlinks
/// escaping `workspace`.
pub fn read_workspace_file(
    workspace: &Path,
    path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<WorkspaceReadFileResult, DaemonError> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(DaemonError::Code(CodeError::PathTraversal {
            path: Path::new(path).to_path_buf(),
        }));
    }

    let req_path = Path::new(trimmed);
    for comp in req_path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(DaemonError::Code(CodeError::PathTraversal {
                path: req_path.to_path_buf(),
            }));
        }
    }

    let canon_root = std::fs::canonicalize(workspace)?;
    let resolved = resolve_contained_path(&canon_root, req_path)?;
    if !resolved.is_file() {
        return Err(DaemonError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("path is not a regular file: {trimmed}"),
        )));
    }

    let meta = std::fs::metadata(&resolved)?;
    let size_bytes = meta.len();

    let file = File::open(&resolved)?;
    let mut buf = Vec::with_capacity(size_bytes.min(MAX_READ_BYTES as u64) as usize + 1);
    file.take((MAX_READ_BYTES + 1) as u64)
        .read_to_end(&mut buf)?;

    let truncated = buf.len() > MAX_READ_BYTES;
    if truncated {
        buf.truncate(MAX_READ_BYTES);
    }

    let rel_norm = resolved
        .strip_prefix(&canon_root)
        .unwrap_or(req_path)
        .to_string_lossy()
        .replace('\\', "/");

    let language = detect_language(&resolved);

    let binary = buf[..buf.len().min(8192)].contains(&0);
    if binary {
        return Ok(WorkspaceReadFileResult {
            path: rel_norm,
            content: String::new(),
            total_lines: 0,
            size_bytes,
            truncated,
            binary: true,
            language,
        });
    }

    let full_text = String::from_utf8_lossy(&buf);
    let all_lines: Vec<&str> = full_text.lines().collect();
    let total_lines = all_lines.len();

    let content = if start_line.is_some() || end_line.is_some() {
        if total_lines == 0 {
            String::new()
        } else {
            let start = start_line.unwrap_or(1).max(1).min(total_lines);
            let end = end_line.unwrap_or(total_lines).max(start).min(total_lines);
            all_lines[(start - 1)..end].join("\n")
        }
    } else {
        full_text.into_owned()
    };

    Ok(WorkspaceReadFileResult {
        path: rel_norm,
        content,
        total_lines,
        size_bytes,
        truncated,
        binary: false,
        language,
    })
}

fn score_file_match(norm_path: &str, query_lower: &str) -> Option<i32> {
    let lower = norm_path.to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);

    if base == query_lower {
        return Some(10_000);
    }
    if base.starts_with(query_lower) {
        return Some(8_000 - base.len() as i32);
    }
    if let Some(pos) = base.find(query_lower) {
        return Some(6_000 - (pos as i32 * 4) - base.len() as i32);
    }
    if let Some(pos) = lower.find(query_lower) {
        return Some(4_000 - (pos as i32 * 2) - lower.len() as i32);
    }
    if is_subsequence(query_lower, base) {
        return Some(2_000 - base.len() as i32);
    }
    if is_subsequence(query_lower, &lower) {
        return Some(1_000 - lower.len() as i32);
    }
    None
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut needle_chars = needle.chars();
    let Some(mut cur) = needle_chars.next() else {
        return true;
    };
    for ch in haystack.chars() {
        if ch == cur {
            if let Some(next) = needle_chars.next() {
                cur = next;
            } else {
                return true;
            }
        }
    }
    false
}

fn detect_language(path: &Path) -> Option<String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    let lang = match ext.as_str() {
        "rs" => "rust",
        "ts" | "tsx" | "mts" | "cts" => "typescript",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "svelte" => "svelte",
        "py" | "pyi" => "python",
        "json" | "jsonc" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "md" | "mdx" => "markdown",
        "css" | "scss" => "css",
        "html" | "htm" | "xml" | "svg" => "html",
        "sql" => "sql",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" => "cpp",
        "sh" | "bash" | "zsh" | "ps1" => "shell",
        _ => return None,
    };
    Some(lang.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn list_workspace_files_respects_gitignore_and_bounds() {
        let tmp = TempDir::new().expect("tempdir");
        let ws = tmp.path();
        fs::create_dir_all(ws.join(".git")).expect("mkdir .git");
        fs::create_dir_all(ws.join("src")).expect("mkdir src");
        fs::create_dir_all(ws.join("target/debug")).expect("mkdir target");
        fs::write(ws.join(".gitignore"), "*.log\nsecret/\n").expect("write gitignore");
        fs::create_dir_all(ws.join("secret")).expect("mkdir secret");
        fs::write(ws.join("secret/key.txt"), "nope").expect("write secret");
        fs::write(ws.join("debug.log"), "ignored").expect("write log");
        fs::write(ws.join("target/debug/app.exe"), "bin").expect("write target");
        fs::write(ws.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");
        fs::write(ws.join("src/lib.rs"), "pub fn a() {}\n").expect("write lib.rs");
        fs::write(ws.join("README.md"), "# Hi\n").expect("write readme");

        let all = list_workspace_files(ws, None, None).expect("list all");
        let paths: Vec<&str> = all.files.iter().map(|f| f.path.as_str()).collect();
        assert!(paths.contains(&"src/main.rs"));
        assert!(paths.contains(&"src/lib.rs"));
        assert!(paths.contains(&"README.md"));
        assert!(!paths.iter().any(|p| p.contains("target/")));
        assert!(!paths.iter().any(|p| p.contains("secret/")));
        assert!(!paths.iter().any(|p| p.ends_with(".log")));

        let bounded = list_workspace_files(ws, None, Some(2)).expect("bounded");
        assert_eq!(bounded.files.len(), 2);
        assert!(bounded.truncated);

        let searched = list_workspace_files(ws, Some("main"), None).expect("query");
        assert_eq!(searched.files[0].path, "src/main.rs");
    }

    #[test]
    fn read_workspace_file_rejects_traversal_and_handles_slices_and_binary() {
        let tmp = TempDir::new().expect("tempdir");
        let ws = tmp.path().join("ws");
        let outside = tmp.path().join("outside.txt");
        fs::create_dir_all(ws.join("src")).expect("mkdir");
        fs::write(&outside, "top secret").expect("write outside");
        fs::write(ws.join("src/app.ts"), "line1\nline2\nline3\nline4\n").expect("write app.ts");
        fs::write(ws.join("blob.bin"), [0_u8, 1, 2, 3, 0, 4]).expect("write bin");

        // Relative traversal rejected
        assert!(matches!(
            read_workspace_file(&ws, "../outside.txt", None, None),
            Err(DaemonError::Code(CodeError::PathTraversal { .. }))
        ));
        assert!(matches!(
            read_workspace_file(&ws, "src/../../outside.txt", None, None),
            Err(DaemonError::Code(CodeError::PathTraversal { .. }))
        ));

        // Absolute path outside workspace rejected
        let outside_str = outside.to_string_lossy().into_owned();
        assert!(matches!(
            read_workspace_file(&ws, &outside_str, None, None),
            Err(DaemonError::Code(CodeError::PathTraversal { .. }))
        ));

        // Normal read & line slice
        let full = read_workspace_file(&ws, "src/app.ts", None, None).expect("read full");
        assert_eq!(full.path, "src/app.ts");
        assert_eq!(full.language.as_deref(), Some("typescript"));
        assert_eq!(full.total_lines, 4);
        assert!(!full.binary);

        let sliced = read_workspace_file(&ws, "src/app.ts", Some(2), Some(3)).expect("slice");
        assert_eq!(sliced.content, "line2\nline3");

        // Binary detection
        let bin = read_workspace_file(&ws, "blob.bin", None, None).expect("read bin");
        assert!(bin.binary);
        assert!(bin.content.is_empty());
    }
}
