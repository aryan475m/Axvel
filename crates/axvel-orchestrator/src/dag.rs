//! Task DAG validation (strict cycle & unknown-dependency detection) and topological staging.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::error::OrchestratorError;
use crate::model::{NodeStatus, TaskNode};

/// Validate a slice of [`TaskNode`]s as a strict Directed Acyclic Graph and return a valid
/// topological ordering of node IDs.
pub fn validate_dag(nodes: &[TaskNode]) -> Result<Vec<String>, OrchestratorError> {
    if nodes.is_empty() {
        return Err(OrchestratorError::InvalidGraph(
            "task DAG must contain at least one node".into(),
        ));
    }

    let mut id_set = HashSet::with_capacity(nodes.len());
    for node in nodes {
        let trimmed = node.id.trim();
        if trimmed.is_empty() {
            return Err(OrchestratorError::InvalidGraph(
                "task node ID must not be empty".into(),
            ));
        }
        if trimmed != node.id {
            return Err(OrchestratorError::InvalidGraph(format!(
                "task node ID '{}' must not contain leading/trailing whitespace",
                node.id
            )));
        }
        if !id_set.insert(node.id.as_str()) {
            return Err(OrchestratorError::InvalidGraph(format!(
                "duplicate task node ID '{}'",
                node.id
            )));
        }
    }

    let mut in_degree: HashMap<&str, usize> = HashMap::with_capacity(nodes.len());
    let mut dependents: HashMap<&str, Vec<&str>> = HashMap::with_capacity(nodes.len());
    for node in nodes {
        in_degree.insert(node.id.as_str(), 0);
        dependents.insert(node.id.as_str(), Vec::new());
    }

    for node in nodes {
        let mut seen_deps = HashSet::new();
        for dep in &node.deps {
            if dep == &node.id {
                return Err(OrchestratorError::InvalidGraph(format!(
                    "task node '{}' cannot depend on itself",
                    node.id
                )));
            }
            if !id_set.contains(dep.as_str()) {
                return Err(OrchestratorError::InvalidGraph(format!(
                    "task node '{}' references unknown dependency '{}'",
                    node.id, dep
                )));
            }
            if seen_deps.insert(dep.as_str()) {
                if let Some(list) = dependents.get_mut(dep.as_str()) {
                    list.push(node.id.as_str());
                }
                if let Some(deg) = in_degree.get_mut(node.id.as_str()) {
                    *deg += 1;
                }
            }
        }
    }

    let mut queue: VecDeque<&str> = nodes
        .iter()
        .filter(|n| in_degree.get(n.id.as_str()).copied().unwrap_or(0) == 0)
        .map(|n| n.id.as_str())
        .collect();

    let mut order = Vec::with_capacity(nodes.len());
    while let Some(curr) = queue.pop_front() {
        order.push(curr.to_owned());
        if let Some(children) = dependents.get(curr) {
            for &child in children {
                if let Some(deg) = in_degree.get_mut(child) {
                    *deg -= 1;
                    if *deg == 0 {
                        queue.push_back(child);
                    }
                }
            }
        }
    }

    if order.len() != nodes.len() {
        let cycle_nodes: Vec<&str> = in_degree
            .into_iter()
            .filter_map(|(id, deg)| (deg > 0).then_some(id))
            .collect();
        return Err(OrchestratorError::InvalidGraph(format!(
            "cycle detected involving task node(s): {}",
            cycle_nodes.join(", ")
        )));
    }

    Ok(order)
}

/// Group nodes into topological dependency depth stages (`Stage 0`, `Stage 1`, ...).
pub fn compute_stages(nodes: &[TaskNode]) -> Result<Vec<Vec<String>>, OrchestratorError> {
    let topo = validate_dag(nodes)?;
    let by_id: HashMap<&str, &TaskNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut depth_map: HashMap<String, usize> = HashMap::with_capacity(nodes.len());

    let mut max_depth = 0_usize;
    for id in &topo {
        let Some(node) = by_id.get(id.as_str()) else {
            continue;
        };
        let depth = node
            .deps
            .iter()
            .filter_map(|d| depth_map.get(d.as_str()).copied())
            .map(|d| d + 1)
            .max()
            .unwrap_or(0);
        max_depth = max_depth.max(depth);
        depth_map.insert(id.clone(), depth);
    }

    let mut stages = vec![Vec::new(); max_depth + 1];
    for id in topo {
        let d = depth_map.get(id.as_str()).copied().unwrap_or(0);
        if let Some(bucket) = stages.get_mut(d) {
            bucket.push(id);
        }
    }
    Ok(stages)
}

/// Return IDs of nodes whose status is `Pending` or `Ready` and all upstream dependencies are `Completed`.
#[must_use]
pub fn ready_nodes(nodes: &[TaskNode]) -> Vec<String> {
    let status_by_id: HashMap<&str, NodeStatus> =
        nodes.iter().map(|n| (n.id.as_str(), n.status)).collect();

    nodes
        .iter()
        .filter(|n| matches!(n.status, NodeStatus::Pending | NodeStatus::Ready))
        .filter(|n| {
            n.deps
                .iter()
                .all(|dep| status_by_id.get(dep.as_str()).copied() == Some(NodeStatus::Completed))
        })
        .map(|n| n.id.clone())
        .collect()
}
