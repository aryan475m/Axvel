//! Error types for `axvel-code`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Candidate snippet returned when a `SEARCH/REPLACE` block fails or is ambiguous.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateSnippet {
    /// 1-based starting line number in the target file.
    pub start_line: usize,
    /// Similarity score (`0.0..=1.0`, scaled or informative).
    pub preview: String,
}

/// Errors produced by `axvel-code` repo mapping, search, or patch editing.
#[derive(Debug, Error)]
pub enum CodeError {
    /// Filesystem or atomic write I/O error.
    #[error("code I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Regex compilation or search error.
    #[error("search pattern error: {0}")]
    Regex(String),

    /// Tree-sitter language or parse error.
    #[error("tree-sitter error: {0}")]
    TreeSitter(String),

    /// Target file resolved outside the allowed workspace root.
    #[error("path '{path}' escapes workspace root")]
    PathTraversal {
        /// Offending path.
        path: PathBuf,
    },

    /// `SEARCH` block matched nothing in the file.
    #[error("edit block #{block_index} did not match any location in file")]
    EditNotFound {
        /// Zero-based index of the failing edit block.
        block_index: usize,
        /// Top candidate snippets with 1-based line numbers.
        candidates: Vec<CandidateSnippet>,
    },

    /// `SEARCH` block matched multiple locations ambiguously.
    #[error("edit block #{block_index} matched {matches} locations ambiguously")]
    EditAmbiguous {
        /// Zero-based index of the ambiguous edit block.
        block_index: usize,
        /// Number of conflicting matches.
        matches: usize,
        /// Top candidate snippets with 1-based line numbers.
        candidates: Vec<CandidateSnippet>,
    },

    /// Invalid edit block (e.g. empty search without anchor).
    #[error("invalid edit block #{block_index}: {reason}")]
    InvalidEdit {
        /// Zero-based block index.
        block_index: usize,
        /// Details.
        reason: String,
    },
}
