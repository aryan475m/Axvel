//! Progressive skill discovery (`SKILL.md`), lazy body disclosure, and hot reload.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::AgentError;

/// Compact 1-line skill pointer embedded into the Tier 1 Manifest of Pointers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillPointer {
    /// Unique skill name.
    pub name: String,
    /// Short trigger condition / description.
    pub trigger: String,
    /// Filesystem path to the underlying `SKILL.md`.
    pub source_path: PathBuf,
}

/// Full skill document loaded into memory for lazy disclosure via `load_skill`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDoc {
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
    roots: Vec<PathBuf>,
    skills: BTreeMap<String, SkillDoc>,
}

impl SkillRegistry {
    /// Create a skill registry scanning `roots` in increasing precedence order (later roots override earlier).
    pub fn load_from_roots(roots: Vec<PathBuf>) -> Result<Self, AgentError> {
        let mut reg = Self {
            roots,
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
        let mut roots = Vec::new();
        if let Some(g) = global_root {
            roots.push(g.join("skills"));
        }
        if let Some(ws) = workspace_root {
            roots.push(ws.join(".axvel").join("skills"));
        }
        Self::load_from_roots(roots)
    }

    /// Re-scan configured roots and return a diff of added, updated, and removed skills.
    pub fn reload(&mut self) -> Result<SkillReloadDiff, AgentError> {
        let mut fresh = BTreeMap::new();
        for root in &self.roots {
            if !root.exists() {
                continue;
            }
            let entries = fs::read_dir(root)?;
            let mut subdirs: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            subdirs.sort();

            for dir in subdirs {
                let skill_file = dir.join("SKILL.md");
                if !skill_file.is_file() {
                    continue;
                }
                let doc = parse_skill_file(&dir, &skill_file)?;
                fresh.insert(doc.pointer.name.clone(), doc);
            }
        }

        let mut diff = SkillReloadDiff::default();
        for (name, new_doc) in &fresh {
            match self.skills.get(name) {
                None => diff.added.push(name.clone()),
                Some(old_doc) if old_doc.blake3 != new_doc.blake3 => {
                    diff.updated.push(name.clone());
                }
                Some(_) => {}
            }
        }
        for name in self.skills.keys() {
            if !fresh.contains_key(name) {
                diff.removed.push(name.clone());
            }
        }

        self.skills = fresh;
        Ok(diff)
    }

    /// Return sorted 1-line pointers for the Tier 1 Manifest of Pointers.
    #[must_use]
    pub fn pointers(&self) -> Vec<SkillPointer> {
        self.skills.values().map(|s| s.pointer.clone()).collect()
    }

    /// Load the full Markdown body for skill `name` for lazy disclosure into Tier 3.
    pub fn load_body(&self, name: &str) -> Result<&SkillDoc, AgentError> {
        self.skills
            .get(name)
            .ok_or_else(|| AgentError::Skill(format!("skill '{name}' not found")))
    }

    /// Number of registered skills.
    #[must_use]
    pub fn len(&self) -> usize {
        self.skills.len()
    }

    /// Whether the registry has no skills.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty()
    }
}

fn parse_skill_file(dir: &Path, path: &Path) -> Result<SkillDoc, AgentError> {
    let bytes = fs::read(path)?;
    let hash = *blake3::hash(&bytes).as_bytes();
    let raw = String::from_utf8_lossy(&bytes);

    let fallback_name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unnamed-skill")
        .to_owned();

    let (front_name, front_trigger, body) = split_frontmatter(&raw);
    let name = front_name.unwrap_or(fallback_name);
    let trigger = front_trigger.unwrap_or_else(|| {
        body.lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(|l| l.trim_start_matches('#').trim().to_owned())
            .unwrap_or_else(|| format!("Apply {name} skill"))
    });

    Ok(SkillDoc {
        pointer: SkillPointer {
            name,
            trigger,
            source_path: path.to_path_buf(),
        },
        body,
        blake3: hash,
    })
}

fn split_frontmatter(raw: &str) -> (Option<String>, Option<String>, String) {
    let normalized = raw.replace("\r\n", "\n");
    let Some(rest) = normalized.strip_prefix("---\n") else {
        return (None, None, normalized.trim().to_owned());
    };
    let Some(end_idx) = rest.find("\n---\n").or_else(|| rest.find("\n---")) else {
        return (None, None, normalized.trim().to_owned());
    };

    let header = &rest[..end_idx];
    let after = rest[end_idx + 4..]
        .trim_start_matches('\n')
        .trim()
        .to_owned();

    let mut name = None;
    let mut trigger = None;
    for line in header.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim().trim_matches('"').trim_matches('\'').to_owned();
        if val.is_empty() {
            continue;
        }
        match key {
            "name" => name = Some(val),
            "trigger" | "description" => trigger = Some(val),
            _ => {}
        }
    }

    (name, trigger, after)
}
