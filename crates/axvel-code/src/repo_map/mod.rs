//! Incremental `blake3`-cached repository map with PageRank ranking and token budgeting.

pub mod languages;
pub mod pagerank;
pub mod tags;

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;

use crate::error::CodeError;
use crate::repo_map::languages::SupportedLanguage;
use crate::repo_map::pagerank::personalized_pagerank;
use crate::repo_map::tags::{FileSymbols, extract_file_symbols};

#[derive(Debug, Clone)]
struct CachedFile {
    blake3: [u8; 32],
    symbols: FileSymbols,
}

/// Statistics describing the most recent incremental refresh.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RefreshStats {
    /// Total indexed source files.
    pub total_files: usize,
    /// Files skipped because their BLAKE3 content hash matched the cache.
    pub cache_hits: usize,
    /// Files parsed during this refresh.
    pub reparsed: usize,
}

/// Incremental tree-sitter repository map cached per file by BLAKE3 hash.
pub struct RepoMapIndex {
    root: PathBuf,
    entries: BTreeMap<PathBuf, CachedFile>,
}

impl RepoMapIndex {
    /// Create a new empty index for workspace `root`.
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            entries: BTreeMap::new(),
        }
    }

    /// Build and populate an index by scanning `root`.
    pub fn build(root: &Path) -> Result<(Self, RefreshStats), CodeError> {
        let mut index = Self::new(root.to_path_buf());
        let stats = index.refresh()?;
        Ok((index, stats))
    }

    /// Incrementally refresh the index, skipping unchanged files via BLAKE3 hash comparison.
    pub fn refresh(&mut self) -> Result<RefreshStats, CodeError> {
        let mut stats = RefreshStats::default();
        let mut seen = HashSet::new();

        let walker = WalkBuilder::new(&self.root)
            .hidden(true)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true)
            .require_git(false)
            .sort_by_file_name(std::cmp::Ord::cmp)
            .build();

        for entry_res in walker {
            let entry = match entry_res {
                Ok(e) => e,
                Err(_) => continue,
            };
            if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                continue;
            }
            let path = entry.path();
            let Some(lang) = SupportedLanguage::from_path(path) else {
                continue;
            };

            let rel = path.strip_prefix(&self.root).unwrap_or(path).to_path_buf();
            seen.insert(rel.clone());

            let Ok(bytes) = fs::read(path) else {
                continue;
            };
            let hash = *blake3::hash(&bytes).as_bytes();

            if let Some(existing) = self.entries.get(&rel)
                && existing.blake3 == hash
            {
                stats.cache_hits += 1;
                stats.total_files += 1;
                continue;
            }

            let source = String::from_utf8_lossy(&bytes);
            if let Ok(symbols) = extract_file_symbols(lang, &source) {
                self.entries.insert(
                    rel,
                    CachedFile {
                        blake3: hash,
                        symbols,
                    },
                );
                stats.reparsed += 1;
                stats.total_files += 1;
            }
        }

        self.entries.retain(|path, _| seen.contains(path));
        Ok(stats)
    }

    /// Number of indexed source files.
    #[must_use]
    pub fn file_count(&self) -> usize {
        self.entries.len()
    }

    /// Compute PageRank scores for every indexed file given normalized relative `focus` paths.
    #[must_use]
    pub fn rank_files(&self, focus: &[PathBuf]) -> Vec<(PathBuf, f64)> {
        let files: Vec<(PathBuf, FileSymbols)> = self
            .entries
            .iter()
            .map(|(p, c)| (p.clone(), c.symbols.clone()))
            .collect();
        let normalized_focus: Vec<PathBuf> = focus
            .iter()
            .map(|p| p.strip_prefix(&self.root).unwrap_or(p).to_path_buf())
            .collect();

        let scores = personalized_pagerank(&files, &normalized_focus);
        let mut ranked: Vec<(PathBuf, f64)> = scores.into_iter().collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ranked
    }

    /// Render a deterministic repo map ranked by personalized PageRank within `token_budget` (~4 chars/token).
    #[must_use]
    pub fn render(&self, focus: &[PathBuf], token_budget: usize) -> String {
        if self.entries.is_empty() || token_budget == 0 {
            return String::new();
        }

        let char_budget = token_budget.saturating_mul(4);
        let ranked = self.rank_files(focus);

        let mut out = String::new();
        for (rel_path, _score) in ranked {
            let Some(cached) = self.entries.get(&rel_path) else {
                continue;
            };
            if cached.symbols.definitions.is_empty() {
                continue;
            }

            let display_path = rel_path.to_string_lossy().replace('\\', "/");
            let mut section = format!("{display_path}:\n");
            for sym in &cached.symbols.definitions {
                section.push_str(&format!("  L{}: {}\n", sym.line, sym.signature));
            }

            if out.len() + section.len() > char_budget {
                if out.is_empty() {
                    // Emit at least the header + top lines truncated to budget.
                    let truncated: String = section.chars().take(char_budget).collect();
                    out.push_str(&truncated);
                }
                break;
            }
            out.push_str(&section);
        }

        out
    }
}
