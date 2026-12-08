//! Progressive skill discovery (`SKILL.md`), lazy body disclosure, and hot reload.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::AgentError;

/// Discovery scope for a progressive skill.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillScope {
    /// User-global skill under `~/.axvel/skills/<id>/SKILL.md`.
    #[default]
    Global,
    /// Workspace-local skill under `<workspace>/.axvel/skills/<id>/SKILL.md`.
    Workspace,
}

/// Compact 1-line skill pointer embedded into the Tier 1 Manifest of Pointers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillPointer {
    /// Stable directory slug identifier (e.g. `"building-data-apps"`).
    #[serde(default)]
    pub id: String,
    /// Unique skill display name.
    pub name: String,
    /// Short trigger condition / description.
    pub trigger: String,
    /// Filesystem path to the underlying `SKILL.md`.
    pub source_path: PathBuf,
}

/// Full skill document loaded into memory for lazy disclosure via `load_skill`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDoc {
    /// Stable directory slug identifier (e.g. `"rust-lint"`).
    pub id: String,
    /// Discovery scope (`Global` or `Workspace`).
    pub scope: SkillScope,
    /// Whether this skill is currently enabled.
    pub enabled: bool,
    /// Trigger keywords / tags from frontmatter.
    pub triggers: Vec<String>,
    /// Header pointer metadata.
    pub pointer: SkillPointer,
    /// Markdown body (excluding frontmatter).
    pub body: String,
    /// BLAKE3 digest of the source file for hot-reload change detection.
    pub blake3: [u8; 32],
}

/// Summary of changes detected during [`SkillRegistry::reload`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillReloadDiff {
    /// Newly discovered skill names.
    pub added: Vec<String>,
    /// Existing skills whose content changed.
    pub updated: Vec<String>,
    /// Skills removed from disk.
    pub removed: Vec<String>,
}

/// Registry scanning `<global_root>/skills/*/SKILL.md` and `<workspace>/.axvel/skills/*/SKILL.md`.
#[derive(Debug, Clone)]
pub struct SkillRegistry {
    global_root: Option<PathBuf>,
    workspace_root: Option<PathBuf>,
    extra_roots: Vec<PathBuf>,
    global_disabled: BTreeSet<String>,
    workspace_disabled: BTreeSet<String>,
    catalog: Vec<SkillDoc>,
    skills: BTreeMap<String, SkillDoc>,
}

impl SkillRegistry {
    /// Create a skill registry scanning `roots` in increasing precedence order (later roots override earlier).
    pub fn load_from_roots(roots: Vec<PathBuf>) -> Result<Self, AgentError> {
        let mut reg = Self {
            global_root: None,
            workspace_root: None,
            extra_roots: roots,
            global_disabled: BTreeSet::new(),
            workspace_disabled: BTreeSet::new(),
            catalog: Vec::new(),
            skills: BTreeMap::new(),
        };
        let _ = reg.reload()?;
        Ok(reg)
    }

    /// Convenience constructor scanning optional global `~/.axvel/skills` and workspace `.axvel/skills`.
    pub fn discover(
        global_root: Option<&Path>,
        workspace_root: Option<&Path>,
    ) -> Result<Self, AgentError> {
        let mut reg = Self {
            global_root: global_root.map(|g| g.join("skills")),
            workspace_root: workspace_root.map(|ws| ws.join(".axvel").join("skills")),
            extra_roots: Vec::new(),
            global_disabled: BTreeSet::new(),
            workspace_disabled: BTreeSet::new(),
            catalog: Vec::new(),
            skills: BTreeMap::new(),
        };
        let _ = reg.reload()?;
        Ok(reg)
    }

    /// Update the active workspace root directory (`<workspace>` — appends `.axvel/skills`).
    pub fn set_workspace_root(&mut self, workspace_root: Option<&Path>) {
        self.workspace_root = workspace_root.map(|ws| ws.join(".axvel").join("skills"));
    }

    /// Update the disabled skill ID sets for global and workspace scopes.
    pub fn set_disabled(
        &mut self,
        global_disabled: BTreeSet<String>,
        workspace_disabled: BTreeSet<String>,
    ) {
        self.global_disabled = global_disabled;
        self.workspace_disabled = workspace_disabled;
    }

    /// Re-scan configured roots and return a diff of added, updated, and removed active skills.
    pub fn reload(&mut self) -> Result<SkillReloadDiff, AgentError> {
        let mut scoped_roots: Vec<(SkillScope, PathBuf)> = Vec::new();
        if let Some(ref g) = self.global_root {
            scoped_roots.push((SkillScope::Global, g.clone()));
        }
        for root in &self.extra_roots {
            let scope = if root.components().any(|c| c.as_os_str() == ".axvel") {
                SkillScope::Workspace
            } else {
                SkillScope::Global
            };
            scoped_roots.push((scope, root.clone()));
        }
        if let Some(ref ws) = self.workspace_root {
            scoped_roots.push((SkillScope::Workspace, ws.clone()));
        }

        let mut catalog = Vec::new();
        let mut fresh = BTreeMap::new();
        for (scope, root) in scoped_roots {
            if !root.exists() {
                continue;
            }
            let entries = fs::read_dir(&root)?;
            let mut subdirs: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            subdirs.sort();

            let disabled_set = match scope {
                SkillScope::Global => &self.global_disabled,
                SkillScope::Workspace => &self.workspace_disabled,
            };

            for dir in subdirs {
                let skill_file = dir.join("SKILL.md");
                if !skill_file.is_file() {
                    continue;
                }
                let mut doc = parse_skill_file(&dir, &skill_file, scope)?;
                if disabled_set.contains(&doc.id) || disabled_set.contains(&doc.pointer.name) {
                    doc.enabled = false;
                }
                if doc.enabled {
                    fresh.insert(doc.id.clone(), doc.clone());
                }
                catalog.push(doc);
            }
        }

        let mut diff = SkillReloadDiff::default();
        for (id, new_doc) in &fresh {
            match self.skills.get(id) {
                None => diff.added.push(new_doc.pointer.name.clone()),
                Some(old_doc) if old_doc.blake3 != new_doc.blake3 => {
                    diff.updated.push(new_doc.pointer.name.clone());
                }
                Some(_) => {}
            }
        }
        for (id, old_doc) in &self.skills {
            if !fresh.contains_key(id) {
                diff.removed.push(old_doc.pointer.name.clone());
            }
        }

        self.catalog = catalog;
        self.skills = fresh;
        Ok(diff)
    }

    /// Return sorted 1-line pointers for enabled skills in the Tier 1 Manifest of Pointers.
    #[must_use]
    pub fn pointers(&self) -> Vec<SkillPointer> {
        let mut ptrs: Vec<SkillPointer> = self.skills.values().map(|s| s.pointer.clone()).collect();
        ptrs.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.name.cmp(&b.name)));
        ptrs
    }

    /// Return all discovered skills across global and workspace scopes (including disabled skills).
    #[must_use]
    pub fn all_skills(&self) -> Vec<SkillDoc> {
        let mut out = self.catalog.clone();
        out.sort_by(|a, b| {
            a.scope
                .cmp(&b.scope)
                .then_with(|| a.pointer.name.cmp(&b.pointer.name))
        });
        out
    }

    /// Load the full Markdown body for enabled skill `slug_or_name` for lazy disclosure into Tier 3.
    pub fn load_body(&self, slug_or_name: &str) -> Result<&SkillDoc, AgentError> {
        let key = slug_or_name.trim().trim_start_matches('/');
        if let Some(doc) = self.skills.get(key) {
            return Ok(doc);
        }
        if let Some(doc) = self
            .skills
            .values()
            .find(|doc| doc.id.eq_ignore_ascii_case(key) || doc.pointer.name == key)
        {
            return Ok(doc);
        }
        self.skills
            .values()
            .find(|doc| doc.pointer.name.eq_ignore_ascii_case(key))
            .ok_or_else(|| AgentError::Skill(format!("skill '{slug_or_name}' not found")))
    }

    /// Number of active enabled skills.
    #[must_use]
    pub fn len(&self) -> usize {
        self.skills.len()
    }

    /// Whether the registry has no active enabled skills.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty()
    }
}

fn parse_skill_file(dir: &Path, path: &Path, scope: SkillScope) -> Result<SkillDoc, AgentError> {
    let bytes = fs::read(path)?;
    let hash = *blake3::hash(&bytes).as_bytes();
    let raw = String::from_utf8_lossy(&bytes);

    let dir_slug = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unnamed-skill")
        .to_owned();

    let parsed = split_frontmatter(&raw);
    let name = parsed.name.unwrap_or_else(|| dir_slug.clone());
    let raw_trigger = parsed.trigger.unwrap_or_else(|| {
        parsed
            .body
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(|l| l.trim_start_matches('#').trim().to_owned())
            .unwrap_or_else(|| format!("Apply {name} skill"))
    });
    let trigger = normalize_one_line_trigger(&raw_trigger, &name);

    Ok(SkillDoc {
        id: dir_slug.clone(),
        scope,
        enabled: parsed.enabled.unwrap_or(true),
        triggers: parsed.triggers,
        pointer: SkillPointer {
            id: dir_slug,
            name,
            trigger,
            source_path: path.to_path_buf(),
        },
        body: parsed.body,
        blake3: hash,
    })
}

fn normalize_one_line_trigger(raw: &str, fallback_name: &str) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let cleaned = if first_line.is_empty() {
        format!("Apply {fallback_name} skill")
    } else {
        first_line
    };
    if cleaned.chars().count() > 160 {
        let prefix: String = cleaned.chars().take(157).collect();
        format!("{prefix}...")
    } else {
        cleaned
    }
}

/// Extract deduplicated `/slug` skill invocations from user prompt text, ignoring file paths like `/usr/bin`.
#[must_use]
pub fn extract_slash_skill_slugs(text: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for raw_token in text.split_whitespace() {
        let trimmed = raw_token.trim_start_matches(['(', '[', '"', '\'']);
        let Some(rest) = trimmed.strip_prefix('/') else {
            continue;
        };
        let slug = rest.trim_end_matches([',', '.', ':', ';', ')', ']', '!', '?', '"', '\'']);
        if slug.is_empty()
            || slug.contains('/')
            || !slug
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            continue;
        }
        if seen.insert(slug.to_owned()) {
            out.push(slug.to_owned());
        }
    }
    out
}

struct ParsedFrontmatter {
    name: Option<String>,
    trigger: Option<String>,
    triggers: Vec<String>,
    enabled: Option<bool>,
    body: String,
}

fn split_frontmatter(raw: &str) -> ParsedFrontmatter {
    let normalized = raw.replace("\r\n", "\n");
    let Some(rest) = normalized.strip_prefix("---\n") else {
        return ParsedFrontmatter {
            name: None,
            trigger: None,
            triggers: Vec::new(),
            enabled: None,
            body: normalized.trim().to_owned(),
        };
    };
    let Some(end_idx) = rest.find("\n---\n").or_else(|| rest.find("\n---")) else {
        return ParsedFrontmatter {
            name: None,
            trigger: None,
            triggers: Vec::new(),
            enabled: None,
            body: normalized.trim().to_owned(),
        };
    };

    let header = &rest[..end_idx];
    let after = rest[end_idx + 4..]
        .trim_start_matches('\n')
        .trim()
        .to_owned();

    let mut name = None;
    let mut trigger = None;
    let mut triggers = Vec::new();
    let mut enabled = None;

    for line in header.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let raw_val = v.trim();
        let val = raw_val.trim_matches('"').trim_matches('\'').to_owned();
        if val.is_empty() {
            continue;
        }
        match key {
            "name" => name = Some(val),
            "trigger" | "description" => trigger = Some(val),
            "triggers" | "tags" => {
                let inner = raw_val.trim_start_matches('[').trim_end_matches(']');
                for item in inner.split(',') {
                    let clean = item.trim().trim_matches('"').trim_matches('\'').trim();
                    if !clean.is_empty() {
                        triggers.push(clean.to_owned());
                    }
                }
            }
            "enabled" => match val.to_ascii_lowercase().as_str() {
                "true" => enabled = Some(true),
                "false" => enabled = Some(false),
                _ => {}
            },
            _ => {}
        }
    }

    ParsedFrontmatter {
        name,
        trigger,
        triggers,
        enabled,
        body: after,
    }
}
