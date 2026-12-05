//! Tree-sitter repo map, ripgrep search, and forgiving `SEARCH/REPLACE` editor for Axvel.

pub mod edit;
pub mod error;
pub mod repo_map;
pub mod search;

pub use edit::{
    EditBlock, EditResult, LineAnchor, LineEnding, MatchStrategy, apply_edits_in_memory, edit_file,
    resolve_contained_path,
};
pub use error::{CandidateSnippet, CodeError};
pub use repo_map::{RefreshStats, RepoMapIndex};
pub use search::{SearchMatch, SearchOptions, search_workspace};
