//! Language server registry, built-in defaults, config overrides, and PATH discovery.

use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};

use axvel_core::config::LspConfig;

/// Specification of a language server and the file extensions it serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspServerSpec {
    /// Canonical language identifier (e.g. `"rust"`, `"typescript"`, `"svelte"`, `"python"`, `"c"`).
    pub language_id: String,
    /// Primary binary name or path.
    pub command: String,
    /// CLI arguments passed to the primary binary.
    pub args: Vec<String>,
    /// Optional fallback `(command, args)` pairs tried if primary command is not found.
    pub fallback_commands: Vec<(String, Vec<String>)>,
    /// Lowercase file extensions (without leading `.`) handled by this server.
    pub extensions: Vec<String>,
    /// Whether this server is enabled.
    pub enabled: bool,
}

/// Concrete resolved server invocation for a specific file or workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedServer {
    /// Language identifier passed in `textDocument/didOpen` and used as pool key.
    pub language_id: String,
    /// Configured or resolved executable string.
    pub command: String,
    /// Arguments passed to the executable.
    pub args: Vec<String>,
    /// Resolved executable path on disk when available.
    pub resolved_path: Option<PathBuf>,
}

/// Availability probe result for a configured language server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbedServer {
    /// Language identifier.
    pub language_id: String,
    /// Display command string (command + args).
    pub command_display: String,
    /// Whether the server is enabled in config.
    pub enabled: bool,
    /// Whether an executable was located on `PATH` or filesystem.
    pub installed: bool,
    /// Resolved path on disk, if found.
    pub resolved_path: Option<PathBuf>,
}

/// Registry mapping file extensions to language server specs.
#[derive(Debug, Clone)]
pub struct LspRegistry {
    specs: BTreeMap<String, LspServerSpec>,
}

impl Default for LspRegistry {
    fn default() -> Self {
        Self::from_config(&LspConfig::default())
    }
}

impl LspRegistry {
    /// Build a registry from built-in defaults merged with [`LspConfig`] overrides.
    #[must_use]
    pub fn from_config(config: &LspConfig) -> Self {
        let mut specs = BTreeMap::new();
        for spec in builtin_specs() {
            specs.insert(spec.language_id.clone(), spec);
        }

        for (lang, ov) in &config.servers {
            let key = lang.trim().to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            if let Some(existing) = specs.get_mut(&key) {
                existing.enabled = ov.enabled;
                if !ov.command.trim().is_empty() {
                    existing.command = ov.command.trim().to_owned();
                    existing.args = ov.args.clone();
                    existing.fallback_commands.clear();
                } else if !ov.args.is_empty() {
                    existing.args = ov.args.clone();
                }
                if !ov.extensions.is_empty() {
                    existing.extensions = ov
                        .extensions
                        .iter()
                        .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                        .filter(|e| !e.is_empty())
                        .collect();
                }
            } else if !ov.command.trim().is_empty() {
                specs.insert(
                    key.clone(),
                    LspServerSpec {
                        language_id: key,
                        command: ov.command.trim().to_owned(),
                        args: ov.args.clone(),
                        fallback_commands: Vec::new(),
                        extensions: ov
                            .extensions
                            .iter()
                            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                            .filter(|e| !e.is_empty())
                            .collect(),
                        enabled: ov.enabled,
                    },
                );
            }
        }

        Self { specs }
    }

    /// Infer the LSP `languageId` string for a file path based on its extension.
    #[must_use]
    pub fn lsp_language_id_for_path(path: &Path) -> Option<&'static str> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "rs" => Some("rust"),
            "ts" => Some("typescript"),
            "tsx" => Some("typescriptreact"),
            "js" | "mjs" | "cjs" => Some("javascript"),
            "jsx" => Some("javascriptreact"),
            "svelte" => Some("svelte"),
            "py" | "pyi" => Some("python"),
            "c" | "h" => Some("c"),
            "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => Some("cpp"),
            _ => None,
        }
    }

    /// Resolve which server spec handles `path` and locate its binary if installed.
    #[must_use]
    pub fn resolve_for_path(&self, path: &Path) -> Option<ResolvedServer> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        let spec = self
            .specs
            .values()
            .find(|s| s.enabled && s.extensions.iter().any(|e| e == &ext))?;

        Some(resolve_spec(spec))
    }

    /// Probe all configured language servers for installation availability.
    #[must_use]
    pub fn probe_all(&self) -> Vec<ProbedServer> {
        self.specs
            .values()
            .map(|spec| {
                let resolved = resolve_spec(spec);
                let mut parts = vec![resolved.command.clone()];
                parts.extend(resolved.args.clone());
                ProbedServer {
                    language_id: spec.language_id.clone(),
                    command_display: parts.join(" "),
                    enabled: spec.enabled,
                    installed: spec.enabled && resolved.resolved_path.is_some(),
                    resolved_path: resolved.resolved_path,
                }
            })
            .collect()
    }
}

fn resolve_spec(spec: &LspServerSpec) -> ResolvedServer {
    if let Some(found) = find_binary_in_path(&spec.command) {
        return ResolvedServer {
            language_id: spec.language_id.clone(),
            command: spec.command.clone(),
            args: spec.args.clone(),
            resolved_path: Some(found),
        };
    }

    for (fb_cmd, fb_args) in &spec.fallback_commands {
        if let Some(found) = find_binary_in_path(fb_cmd) {
            return ResolvedServer {
                language_id: spec.language_id.clone(),
                command: fb_cmd.clone(),
                args: fb_args.clone(),
                resolved_path: Some(found),
            };
        }
    }

    ResolvedServer {
        language_id: spec.language_id.clone(),
        command: spec.command.clone(),
        args: spec.args.clone(),
        resolved_path: None,
    }
}

fn builtin_specs() -> Vec<LspServerSpec> {
    vec![
        LspServerSpec {
            language_id: "rust".to_owned(),
            command: "rust-analyzer".to_owned(),
            args: Vec::new(),
            fallback_commands: Vec::new(),
            extensions: vec!["rs".to_owned()],
            enabled: true,
        },
        LspServerSpec {
            language_id: "typescript".to_owned(),
            command: "typescript-language-server".to_owned(),
            args: vec!["--stdio".to_owned()],
            fallback_commands: Vec::new(),
            extensions: vec![
                "ts".to_owned(),
                "tsx".to_owned(),
                "js".to_owned(),
                "jsx".to_owned(),
                "mjs".to_owned(),
                "cjs".to_owned(),
            ],
            enabled: true,
        },
        LspServerSpec {
            language_id: "svelte".to_owned(),
            command: "svelteserver".to_owned(),
            args: vec!["--stdio".to_owned()],
            fallback_commands: vec![(
                "typescript-language-server".to_owned(),
                vec!["--stdio".to_owned()],
            )],
            extensions: vec!["svelte".to_owned()],
            enabled: true,
        },
        LspServerSpec {
            language_id: "python".to_owned(),
            command: "pyright-langserver".to_owned(),
            args: vec!["--stdio".to_owned()],
            fallback_commands: vec![(
                "basedpyright-langserver".to_owned(),
                vec!["--stdio".to_owned()],
            )],
            extensions: vec!["py".to_owned(), "pyi".to_owned()],
            enabled: true,
        },
        LspServerSpec {
            language_id: "c".to_owned(),
            command: "clangd".to_owned(),
            args: Vec::new(),
            fallback_commands: Vec::new(),
            extensions: vec![
                "c".to_owned(),
                "cpp".to_owned(),
                "cc".to_owned(),
                "cxx".to_owned(),
                "h".to_owned(),
                "hpp".to_owned(),
                "hh".to_owned(),
                "hxx".to_owned(),
            ],
            enabled: true,
        },
    ]
}

/// Locate an executable by name or path across `PATH` (handling Windows `PATHEXT`).
#[must_use]
pub fn find_binary_in_path(command: &str) -> Option<PathBuf> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }

    let direct = Path::new(trimmed);
    if direct.components().count() > 1 || direct.is_absolute() {
        return resolve_file_candidate(direct);
    }

    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(trimmed);
        if let Some(found) = resolve_file_candidate(&candidate) {
            return Some(found);
        }
    }
    None
}

#[cfg(windows)]
fn resolve_file_candidate(candidate: &Path) -> Option<PathBuf> {
    if candidate.is_file() {
        return Some(candidate.to_path_buf());
    }
    if candidate.extension().is_none() {
        let pathext = env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
        for ext in pathext.split(';').filter(|e| !e.trim().is_empty()) {
            let clean = ext.trim().trim_start_matches('.');
            let with_ext = candidate.with_extension(clean);
            if with_ext.is_file() {
                return Some(with_ext);
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn resolve_file_candidate(candidate: &Path) -> Option<PathBuf> {
    if !candidate.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(candidate)
            && meta.permissions().mode() & 0o111 == 0
        {
            return None;
        }
    }
    Some(candidate.to_path_buf())
}
