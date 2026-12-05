//! Personalized PageRank over the cross-file symbol reference graph.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::repo_map::tags::FileSymbols;

/// Compute personalized PageRank scores in `[0.0, 1.0]` for each indexed file.
///
/// Files listed in `focus` receive boosted teleportation mass, propagating rank along
/// symbol-reference edges (`caller -> definer`).
#[must_use]
pub fn personalized_pagerank(
    files: &[(PathBuf, FileSymbols)],
    focus: &[PathBuf],
) -> HashMap<PathBuf, f64> {
    let n = files.len();
    if n == 0 {
        return HashMap::new();
    }

    let mut path_to_idx: HashMap<&PathBuf, usize> = HashMap::with_capacity(n);
    let mut def_map: HashMap<&str, Vec<usize>> = HashMap::new();

    for (idx, (path, syms)) in files.iter().enumerate() {
        path_to_idx.insert(path, idx);
        for def in &syms.definitions {
            def_map.entry(def.name.as_str()).or_default().push(idx);
        }
    }

    // Build weighted directed edges `src -> dst` for symbol references.
    let mut adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    for (src, (_, syms)) in files.iter().enumerate() {
        let mut edge_weights: HashMap<usize, f64> = HashMap::new();
        for ident in &syms.references {
            if let Some(definers) = def_map.get(ident.as_str()) {
                let share = 1.0 / (definers.len() as f64);
                for &dst in definers {
                    if dst != src {
                        *edge_weights.entry(dst).or_insert(0.0) += share;
                    }
                }
            }
        }
        let total: f64 = edge_weights.values().sum();
        if total > 0.0 {
            adj[src] = edge_weights
                .into_iter()
                .map(|(dst, w)| (dst, w / total))
                .collect();
        }
    }

    // Personalization vector: boost focus files strongly when present.
    let focus_set: HashSet<&PathBuf> = focus.iter().collect();
    let mut personal = vec![1.0; n];
    if !focus_set.is_empty() {
        for (idx, (path, _)) in files.iter().enumerate() {
            personal[idx] = if focus_set.contains(path) { 20.0 } else { 0.5 };
        }
    }
    let p_sum: f64 = personal.iter().sum();
    for v in &mut personal {
        *v /= p_sum;
    }

    let mut rank = personal.clone();
    const DAMPING: f64 = 0.85;
    const ITERS: usize = 20;

    for _ in 0..ITERS {
        let mut next = vec![0.0; n];
        let mut dangling_mass = 0.0;

        for (src, edges) in adj.iter().enumerate() {
            if edges.is_empty() {
                dangling_mass += rank[src];
            } else {
                for &(dst, w) in edges {
                    next[dst] += DAMPING * rank[src] * w;
                }
            }
        }

        for i in 0..n {
            next[i] += (1.0 - DAMPING) * personal[i] + DAMPING * dangling_mass * personal[i];
        }
        rank = next;
    }

    files
        .iter()
        .enumerate()
        .map(|(idx, (p, _))| (p.clone(), rank[idx]))
        .collect()
}
