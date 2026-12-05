//! Forgiving `SEARCH/REPLACE` patch engine with 5-stage matching cascade,
//! CRLF/LF & BOM preservation, workspace containment, and atomic writes.

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use similar::TextDiff;
use tempfile::NamedTempFile;

use crate::error::{CandidateSnippet, CodeError};

const FUZZY_MIN_SIMILARITY: f32 = 0.92;
const FUZZY_MIN_MARGIN: f32 = 0.05;

/// Optional line-anchored fallback hint when text matching fails.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineAnchor {
    /// 1-based line number where the search block starts.
    pub anchor_line: usize,
    /// Expected trimmed prefix at `anchor_line`.
    pub expected_prefix: String,
}

/// Single `SEARCH/REPLACE` edit operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditBlock {
    /// Original snippet to locate.
    pub search: String,
    /// Replacement text.
    pub replace: String,
    /// Optional line-anchored fallback metadata.
    #[serde(default)]
    pub anchor: Option<LineAnchor>,
}

/// Matching stage that succeeded for an [`EditBlock`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchStrategy {
    /// Byte-for-byte exact match.
    Exact,
    /// Normalized line endings (`\r\n` -> `\n`) and trailing whitespace per line.
    NormalizedWhitespace,
    /// Uniform base-indentation shift across lines.
    IndentRelative,
    /// Fuzzy similarity match (`>= 0.92` with `>= 0.05` margin over runner-up).
    Fuzzy,
    /// Explicit 1-based line anchor + expected prefix fallback.
    LineAnchored,
}

/// Detected dominant line ending style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineEnding {
    /// Unix LF (`\n`).
    Lf,
    /// Windows CRLF (`\r\n`).
    CrLf,
}

/// Outcome returned by [`edit_file`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditResult {
    /// Canonicalized target path inside the workspace.
    pub path: PathBuf,
    /// Strategy used for each applied [`EditBlock`].
    pub strategies: Vec<MatchStrategy>,
    /// Preserved line ending format.
    pub line_ending: LineEnding,
    /// Whether UTF-8 BOM (`\u{FEFF}`) was preserved.
    pub had_bom: bool,
}

/// Apply `blocks` sequentially to `file_path`, verifying containment within `workspace_root`
/// and writing atomically while preserving BOM, CRLF/LF, and final newline.
pub fn edit_file(
    workspace_root: &Path,
    file_path: &Path,
    blocks: &[EditBlock],
) -> Result<EditResult, CodeError> {
    let resolved = resolve_contained_path(workspace_root, file_path)?;
    let raw_bytes = fs::read(&resolved)?;
    let raw_str = String::from_utf8(raw_bytes)
        .map_err(|err| CodeError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, err)))?;

    let (updated, strategies, line_ending, had_bom) = apply_edits_in_memory(&raw_str, blocks)?;

    let parent = resolved
        .parent()
        .ok_or_else(|| CodeError::Io(std::io::Error::other("target file has no parent dir")))?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(updated.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(&resolved)
        .map_err(|err| CodeError::Io(err.error))?;

    Ok(EditResult {
        path: resolved,
        strategies,
        line_ending,
        had_bom,
    })
}

/// Resolve `file_path` relative to `workspace_root` and ensure it does not escape via `..`
/// or symlinks.
pub fn resolve_contained_path(
    workspace_root: &Path,
    file_path: &Path,
) -> Result<PathBuf, CodeError> {
    let canon_root = fs::canonicalize(workspace_root)?;
    let candidate = if file_path.is_absolute() {
        file_path.to_path_buf()
    } else {
        workspace_root.join(file_path)
    };

    // Reject explicit `..` components before canonicalization in case path doesn't exist yet.
    let mut clean_depth: isize = 0;
    let rel_check = candidate.strip_prefix(workspace_root).unwrap_or(file_path);
    for comp in rel_check.components() {
        match comp {
            Component::ParentDir => {
                clean_depth -= 1;
                if clean_depth < 0 {
                    return Err(CodeError::PathTraversal {
                        path: file_path.to_path_buf(),
                    });
                }
            }
            Component::Normal(_) => clean_depth += 1,
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }

    let canon_target = fs::canonicalize(&candidate)?;
    if !canon_target.starts_with(&canon_root) {
        return Err(CodeError::PathTraversal {
            path: file_path.to_path_buf(),
        });
    }

    Ok(canon_target)
}

/// Apply `blocks` in memory, returning `(edited_text, strategies, line_ending, had_bom)`.
pub fn apply_edits_in_memory(
    original: &str,
    blocks: &[EditBlock],
) -> Result<(String, Vec<MatchStrategy>, LineEnding, bool), CodeError> {
    let had_bom = original.starts_with('\u{FEFF}');
    let without_bom = original.strip_prefix('\u{FEFF}').unwrap_or(original);
    let line_ending = detect_line_ending(without_bom);
    let had_final_newline = without_bom.ends_with('\n');

    let mut working = normalize_newlines(without_bom);
    let mut strategies = Vec::with_capacity(blocks.len());

    for (idx, block) in blocks.iter().enumerate() {
        let search_norm = normalize_newlines(&block.search);
        let replace_norm = normalize_newlines(&block.replace);
        if search_norm.is_empty() && block.anchor.is_none() {
            return Err(CodeError::InvalidEdit {
                block_index: idx,
                reason: "empty search block requires a line anchor".into(),
            });
        }

        let (next, strategy) = apply_single_block(
            &working,
            &search_norm,
            &replace_norm,
            block.anchor.as_ref(),
            idx,
        )?;
        working = next;
        strategies.push(strategy);
    }

    // Preserve absence/presence of final newline if the original lacked one and blocks didn't
    // explicitly change it beyond LF normalization.
    if !had_final_newline
        && working.ends_with('\n')
        && !blocks.iter().any(|b| b.replace.ends_with('\n'))
    {
        working.pop();
    }

    let mut final_text = match line_ending {
        LineEnding::Lf => working,
        LineEnding::CrLf => working.replace('\n', "\r\n"),
    };
    if had_bom {
        final_text.insert(0, '\u{FEFF}');
    }

    Ok((final_text, strategies, line_ending, had_bom))
}

fn apply_single_block(
    doc: &str,
    search: &str,
    replace: &str,
    anchor: Option<&LineAnchor>,
    block_index: usize,
) -> Result<(String, MatchStrategy), CodeError> {
    // Stage 1: Exact substring match (reject ambiguity).
    if !search.is_empty() {
        let exact_hits: Vec<usize> = doc.match_indices(search).map(|(pos, _)| pos).collect();
        if exact_hits.len() == 1 {
            let pos = exact_hits[0];
            let mut out = String::with_capacity(doc.len() + replace.len());
            out.push_str(&doc[..pos]);
            out.push_str(replace);
            out.push_str(&doc[pos + search.len()..]);
            return Ok((out, MatchStrategy::Exact));
        }
        if exact_hits.len() > 1 {
            return Err(CodeError::EditAmbiguous {
                block_index,
                matches: exact_hits.len(),
                candidates: exact_hits
                    .iter()
                    .take(3)
                    .map(|&pos| snippet_at_byte(doc, pos, search.lines().count().max(1)))
                    .collect(),
            });
        }
    }

    let doc_lines = split_lines(doc);
    let search_lines = split_lines(search);
    if search_lines.is_empty() {
        if let Some(anc) = anchor {
            return apply_line_anchor(doc, &doc_lines, 1, replace, anc, block_index);
        }
        return Err(CodeError::EditNotFound {
            block_index,
            candidates: Vec::new(),
        });
    }

    // Stage 2: Line-ending / trailing-whitespace normalized line window match.
    let norm_hits = find_normalized_ws_matches(&doc_lines, &search_lines);
    if norm_hits.len() == 1 {
        let start = norm_hits[0];
        return Ok((
            replace_line_window(doc, &doc_lines, start, search_lines.len(), replace),
            MatchStrategy::NormalizedWhitespace,
        ));
    }
    if norm_hits.len() > 1 {
        return Err(CodeError::EditAmbiguous {
            block_index,
            matches: norm_hits.len(),
            candidates: norm_hits
                .iter()
                .take(3)
                .map(|&l| snippet_at_line(&doc_lines, l, search_lines.len()))
                .collect(),
        });
    }

    // Stage 3: Indentation-relative match (re-indents replacement by matched base indent).
    let indent_hits = find_indent_relative_matches(&doc_lines, &search_lines);
    if indent_hits.len() == 1 {
        let (start, target_indent) = &indent_hits[0];
        let reindented = reindent_replacement(replace, search, target_indent);
        return Ok((
            replace_line_window(doc, &doc_lines, *start, search_lines.len(), &reindented),
            MatchStrategy::IndentRelative,
        ));
    }
    if indent_hits.len() > 1 {
        return Err(CodeError::EditAmbiguous {
            block_index,
            matches: indent_hits.len(),
            candidates: indent_hits
                .iter()
                .take(3)
                .map(|(l, _)| snippet_at_line(&doc_lines, *l, search_lines.len()))
                .collect(),
        });
    }

    // Stage 4: Fuzzy match (`similar` ratio >= 0.92 AND unique margin >= 0.05).
    let scored = rank_fuzzy_windows(&doc_lines, &search_lines);
    if let Some((best_line, best_score)) = scored.first().copied() {
        let second_score = scored.get(1).map_or(0.0, |(_, s)| *s);
        if best_score >= FUZZY_MIN_SIMILARITY && (best_score - second_score) >= FUZZY_MIN_MARGIN {
            return Ok((
                replace_line_window(doc, &doc_lines, best_line, search_lines.len(), replace),
                MatchStrategy::Fuzzy,
            ));
        }
    }

    // Stage 5: Line-anchored fallback.
    if let Some(anc) = anchor {
        return apply_line_anchor(
            doc,
            &doc_lines,
            search_lines.len(),
            replace,
            anc,
            block_index,
        );
    }

    let candidates = scored
        .into_iter()
        .take(3)
        .map(|(l, _)| snippet_at_line(&doc_lines, l, search_lines.len()))
        .collect();

    Err(CodeError::EditNotFound {
        block_index,
        candidates,
    })
}

fn apply_line_anchor(
    doc: &str,
    doc_lines: &[&str],
    window_len: usize,
    replace: &str,
    anchor: &LineAnchor,
    block_index: usize,
) -> Result<(String, MatchStrategy), CodeError> {
    let idx = anchor.anchor_line.saturating_sub(1);
    if anchor.anchor_line == 0 || idx + window_len > doc_lines.len() {
        return Err(CodeError::EditNotFound {
            block_index,
            candidates: top_prefix_candidates(doc_lines, &anchor.expected_prefix, window_len),
        });
    }
    let line_trimmed = doc_lines[idx].trim_start();
    if !line_trimmed.starts_with(anchor.expected_prefix.trim_start()) {
        return Err(CodeError::EditNotFound {
            block_index,
            candidates: top_prefix_candidates(doc_lines, &anchor.expected_prefix, window_len),
        });
    }
    Ok((
        replace_line_window(doc, doc_lines, idx, window_len, replace),
        MatchStrategy::LineAnchored,
    ))
}

fn find_normalized_ws_matches(doc_lines: &[&str], search_lines: &[&str]) -> Vec<usize> {
    if search_lines.len() > doc_lines.len() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for start in 0..=(doc_lines.len() - search_lines.len()) {
        let matched = (0..search_lines.len())
            .all(|i| doc_lines[start + i].trim_end() == search_lines[i].trim_end());
        if matched {
            hits.push(start);
        }
    }
    hits
}

fn find_indent_relative_matches(doc_lines: &[&str], search_lines: &[&str]) -> Vec<(usize, String)> {
    if search_lines.len() > doc_lines.len() {
        return Vec::new();
    }
    let search_base = min_indent(search_lines);
    let stripped_search: Vec<&str> = search_lines
        .iter()
        .map(|l| strip_indent_prefix(l, search_base).trim_end())
        .collect();

    let mut hits = Vec::new();
    for start in 0..=(doc_lines.len() - search_lines.len()) {
        let window = &doc_lines[start..start + search_lines.len()];
        let doc_base_str = min_indent_str(window);
        let doc_base = doc_base_str.len();
        let matched = (0..search_lines.len())
            .all(|i| strip_indent_prefix(window[i], doc_base).trim_end() == stripped_search[i]);
        if matched {
            hits.push((start, doc_base_str.to_owned()));
        }
    }
    hits
}

fn rank_fuzzy_windows(doc_lines: &[&str], search_lines: &[&str]) -> Vec<(usize, f32)> {
    if search_lines.is_empty() || search_lines.len() > doc_lines.len() {
        return Vec::new();
    }
    let target = search_lines.join("\n");
    let mut scored = Vec::new();
    for start in 0..=(doc_lines.len() - search_lines.len()) {
        let candidate = doc_lines[start..start + search_lines.len()].join("\n");
        let ratio = TextDiff::from_chars(&candidate, &target).ratio();
        scored.push((start, ratio));
    }
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    scored
}

fn top_prefix_candidates(
    doc_lines: &[&str],
    prefix: &str,
    window_len: usize,
) -> Vec<CandidateSnippet> {
    let target = prefix.trim();
    let mut scored: Vec<(usize, f32)> = doc_lines
        .iter()
        .enumerate()
        .map(|(i, line)| (i, TextDiff::from_chars(line.trim(), target).ratio()))
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    scored
        .into_iter()
        .take(3)
        .map(|(l, _)| snippet_at_line(doc_lines, l, window_len))
        .collect()
}

fn reindent_replacement(replace: &str, search: &str, target_indent: &str) -> String {
    let search_lines = split_lines(search);
    let search_base = min_indent(&search_lines);
    let replace_lines = split_lines(replace);

    let reindented: Vec<String> = replace_lines
        .into_iter()
        .map(|line| {
            if line.trim().is_empty() {
                String::new()
            } else {
                let rel = strip_indent_prefix(line, search_base);
                format!("{target_indent}{rel}")
            }
        })
        .collect();
    let mut joined = reindented.join("\n");
    if replace.ends_with('\n') && !joined.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

fn replace_line_window(
    doc: &str,
    doc_lines: &[&str],
    start_line: usize,
    line_count: usize,
    replace: &str,
) -> String {
    let mut out_lines: Vec<String> = Vec::with_capacity(doc_lines.len() + 4);
    for l in &doc_lines[..start_line] {
        out_lines.push((*l).to_owned());
    }
    let replace_trimmed = replace.strip_suffix('\n').unwrap_or(replace);
    if !replace_trimmed.is_empty() || !replace.is_empty() {
        for l in replace_trimmed.split('\n') {
            out_lines.push(l.to_owned());
        }
    }
    for l in &doc_lines[start_line + line_count..] {
        out_lines.push((*l).to_owned());
    }
    let mut joined = out_lines.join("\n");
    if doc.ends_with('\n') && !joined.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

fn detect_line_ending(s: &str) -> LineEnding {
    let crlf = s.matches("\r\n").count();
    let lf = s.matches('\n').count();
    if crlf > 0 && crlf * 2 >= lf {
        LineEnding::CrLf
    } else {
        LineEnding::Lf
    }
}

fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n")
}

fn split_lines(s: &str) -> Vec<&str> {
    let stripped = s.strip_suffix('\n').unwrap_or(s);
    if stripped.is_empty() {
        Vec::new()
    } else {
        stripped.split('\n').collect()
    }
}

fn min_indent(lines: &[&str]) -> usize {
    lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start_matches([' ', '\t']).len())
        .min()
        .unwrap_or(0)
}

fn min_indent_str<'a>(lines: &[&'a str]) -> &'a str {
    let min_len = min_indent(lines);
    lines
        .iter()
        .find(|l| !l.trim().is_empty())
        .map(|l| &l[..min_len.min(l.len())])
        .unwrap_or("")
}

fn strip_indent_prefix(line: &str, count: usize) -> &str {
    let ws = line.len() - line.trim_start_matches([' ', '\t']).len();
    let drop = ws.min(count);
    &line[drop..]
}

fn snippet_at_byte(doc: &str, byte_pos: usize, line_count: usize) -> CandidateSnippet {
    let start_line = doc[..byte_pos.min(doc.len())]
        .bytes()
        .filter(|&b| b == b'\n')
        .count();
    let lines = split_lines(doc);
    snippet_at_line(&lines, start_line, line_count)
}

fn snippet_at_line(lines: &[&str], start_idx: usize, line_count: usize) -> CandidateSnippet {
    let end = (start_idx + line_count.max(1)).min(lines.len());
    let preview = if start_idx < end {
        lines[start_idx..end].join("\n")
    } else {
        String::new()
    };
    CandidateSnippet {
        start_line: start_idx + 1,
        preview,
    }
}
