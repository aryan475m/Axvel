//! `.gitignore`-aware ripgrep search engine (`ignore` + `grep-searcher` + `grep-regex`).

use std::path::{Path, PathBuf};

use grep_regex::RegexMatcherBuilder;
use grep_searcher::sinks::UTF8;
use grep_searcher::{BinaryDetection, SearcherBuilder};
use ignore::WalkBuilder;
use ignore::overrides::OverrideBuilder;
use serde::{Deserialize, Serialize};

use crate::error::CodeError;

/// Options controlling [`search_workspace`].
#[derive(Debug, Clone)]
pub struct SearchOptions {
    /// Regex (or literal) pattern to search for.
    pub pattern: String,
    /// Case-insensitive matching.
    pub case_insensitive: bool,
    /// Optional glob filter (e.g. `"*.rs"` or `"src/**/*.ts"`).
    pub glob: Option<String>,
    /// Maximum number of matches returned before stopping.
    pub max_matches: usize,
}

impl SearchOptions {
    /// Create search options with sensible defaults (`max_matches = 200`).
    #[must_use]
    pub fn new(pattern: impl Into<String>) -> Self {
        Self {
            pattern: pattern.into(),
            case_insensitive: false,
            glob: None,
            max_matches: 200,
        }
    }
}

/// Single line match returned by [`search_workspace`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMatch {
    /// Workspace-relative file path (normalized with forward slashes on display if desired).
    pub path: PathBuf,
    /// 1-based matching line number.
    pub line: u64,
    /// Matching line text (trailing newline trimmed).
    pub text: String,
}

/// Search files under `root` respecting `.gitignore`, skipping binary files, and applying `opts`.
pub fn search_workspace(root: &Path, opts: &SearchOptions) -> Result<Vec<SearchMatch>, CodeError> {
    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(opts.case_insensitive)
        .build(&opts.pattern)
        .map_err(|err| CodeError::Regex(err.to_string()))?;

    let mut walk = WalkBuilder::new(root);
    walk.hidden(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .require_git(false)
        .sort_by_file_name(std::cmp::Ord::cmp);

    if let Some(glob) = &opts.glob {
        let mut overrides = OverrideBuilder::new(root);
        overrides
            .add(glob)
            .map_err(|err| CodeError::Regex(format!("invalid glob '{glob}': {err}")))?;
        let built = overrides
            .build()
            .map_err(|err| CodeError::Regex(format!("invalid glob '{glob}': {err}")))?;
        walk.overrides(built);
    }

    let mut searcher = SearcherBuilder::new()
        .binary_detection(BinaryDetection::quit(b'\x00'))
        .line_number(true)
        .build();

    let max_matches = opts.max_matches.max(1);
    let mut matches = Vec::new();

    for entry_res in walk.build() {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let abs_path = entry.path();
        let rel_path = abs_path
            .strip_prefix(root)
            .unwrap_or(abs_path)
            .to_path_buf();

        let _ = searcher.search_path(
            &matcher,
            abs_path,
            UTF8(|line_num, line_text| {
                matches.push(SearchMatch {
                    path: rel_path.clone(),
                    line: line_num,
                    text: line_text.trim_end_matches(['\r', '\n']).to_owned(),
                });
                Ok(matches.len() < max_matches)
            }),
        );

        if matches.len() >= max_matches {
            break;
        }
    }

    Ok(matches)
}
