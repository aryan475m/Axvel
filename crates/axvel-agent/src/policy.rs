//! Policy rule evaluation (`deny > ask > allow`), project-local approval persistence,
//! and interactive `ApprovalBroker`.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axvel_core::{AxvelPaths, EventBus};
use axvel_protocol::events::{ApprovalRequestedData, EventTopic, RiskLevel};
use axvel_protocol::ids::{ApprovalId, SessionId};
use axvel_protocol::methods::{ApprovalDecision, ApprovalRespondParams, AutonomyLevel};
use globset::{Glob, GlobMatcher};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tempfile::NamedTempFile;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::error::AgentError;

/// Policy decision for a tool invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyDecision {
    /// Permit execution without prompting.
    Allow,
    /// Require interactive approval.
    Ask,
    /// Block execution unconditionally.
    Deny,
}

/// High-level approval policy mode (typically selected via CLI `--approve-policy` or UI autonomy).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovePolicy {
    /// Ask on workspace writes, shell execution, and network calls unless allowlisted (`Ask`).
    #[default]
    Strict,
    /// Auto-approve non-denied workspace writes; prompt on shell execution and network calls (`Auto-Edit`).
    Ci,
    /// Auto-approve workspace edits and non-destructive shell/net actions while preserving built-in denies (`Turbo`).
    Auto,
}

impl From<AutonomyLevel> for ApprovePolicy {
    fn from(value: AutonomyLevel) -> Self {
        match value {
            AutonomyLevel::Ask => Self::Strict,
            AutonomyLevel::AutoEdit => Self::Ci,
            AutonomyLevel::Turbo => Self::Auto,
        }
    }
}

impl From<ApprovePolicy> for AutonomyLevel {
    fn from(value: ApprovePolicy) -> Self {
        match value {
            ApprovePolicy::Strict => Self::Ask,
            ApprovePolicy::Ci => Self::AutoEdit,
            ApprovePolicy::Auto => Self::Turbo,
        }
    }
}

/// Declared side effects of a tool invocation for policy inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effects {
    /// Pure read/in-memory operation with no external side effects.
    None,
    /// Filesystem read access on the specified paths.
    Read(Vec<PathBuf>),
    /// Filesystem mutation on the specified paths.
    Write(Vec<PathBuf>),
    /// Local command execution.
    Exec {
        /// Shell or program command line.
        cmd: String,
        /// Optional working directory.
        cwd: Option<PathBuf>,
    },
    /// Network access targeting a host or URL.
    Net(String),
    /// Combination of multiple effect categories.
    Composite(Vec<Effects>),
}

/// Match predicates inside a [`PolicyRule`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleMatch {
    /// Command line prefixes for `Exec` effects.
    pub cmd_prefix: Vec<String>,
    /// Glob patterns matched against normalized paths (`/` separators).
    pub path_glob: Vec<String>,
    /// Hostnames or URL substrings for `Net` effects.
    pub host: Vec<String>,
}

/// Declarative TOML policy rule evaluated with `deny > ask > allow` precedence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyRule {
    /// Target tool name or `"*"` wildcard.
    pub tool: String,
    /// Optional effect match criteria.
    #[serde(default, rename = "match")]
    pub match_criteria: RuleMatch,
    /// Rule decision.
    pub decision: PolicyDecision,
    /// Optional human-readable explanation.
    #[serde(default)]
    pub reason: Option<String>,
}

/// Policy engine configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyConfig {
    /// Configured policy rules.
    pub rules: Vec<PolicyRule>,
    /// Fallback approval behavior for mutating/exec/net tools with no matching rule.
    pub approve_policy: ApprovePolicy,
}

/// Result of evaluating policy for a tool invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyEvaluation {
    /// Effective decision (`Allow`, `Ask`, or `Deny`).
    pub decision: PolicyDecision,
    /// Human-readable reason for the decision.
    pub reason: String,
    /// Assessed risk level surfaced on approval requests.
    pub risk: RiskLevel,
    /// Representative pattern string for recording approvals.
    pub matched_pattern: String,
}

#[derive(Debug, Deserialize, Serialize, Default)]
struct LocalPolicyFile {
    #[serde(default)]
    rule: Vec<PolicyRule>,
}

/// Rule-based safety evaluator enforcing `deny > ask > allow`.
#[derive(Debug, Clone)]
pub struct PolicyEngine {
    builtin_rules: Vec<PolicyRule>,
    config_rules: Vec<PolicyRule>,
    project_rules: Vec<PolicyRule>,
    session_rules: HashMap<SessionId, Vec<PolicyRule>>,
    session_policies: HashMap<SessionId, ApprovePolicy>,
    approve_policy: ApprovePolicy,
}

impl Default for PolicyEngine {
    fn default() -> Self {
        Self::new(PolicyConfig::default())
    }
}

impl PolicyEngine {
    /// Construct a policy engine with built-in safety rules plus `config`.
    #[must_use]
    pub fn new(config: PolicyConfig) -> Self {
        Self {
            builtin_rules: default_builtin_rules(),
            config_rules: config.rules,
            project_rules: Vec::new(),
            session_rules: HashMap::new(),
            session_policies: HashMap::new(),
            approve_policy: config.approve_policy,
        }
    }

    /// Update the fallback [`ApprovePolicy`].
    pub fn set_approve_policy(&mut self, policy: ApprovePolicy) {
        self.approve_policy = policy;
    }

    /// Return the global fallback [`ApprovePolicy`].
    #[must_use]
    pub const fn approve_policy(&self) -> ApprovePolicy {
        self.approve_policy
    }

    /// Set a session-scoped [`ApprovePolicy`] override.
    pub fn set_session_approve_policy(&mut self, session_id: SessionId, policy: ApprovePolicy) {
        self.session_policies.insert(session_id, policy);
    }

    /// Return the effective [`ApprovePolicy`] for `session_id` (or global default).
    #[must_use]
    pub fn effective_approve_policy(&self, session_id: Option<&SessionId>) -> ApprovePolicy {
        session_id
            .and_then(|sid| self.session_policies.get(sid).copied())
            .unwrap_or(self.approve_policy)
    }

    /// Total number of active rules across built-in, config, project, and session scopes.
    #[must_use]
    pub fn rule_count(&self) -> usize {
        self.builtin_rules.len()
            + self.config_rules.len()
            + self.project_rules.len()
            + self.session_rules.values().map(Vec::len).sum::<usize>()
    }

    /// Load project-scoped approvals from `<workspace>/.axvel/policy.local.toml` if present.
    pub fn load_project_rules(&mut self, workspace_root: &Path) -> Result<(), AgentError> {
        self.project_rules.clear();
        let path = project_policy_path(workspace_root);
        if !path.exists() {
            return Ok(());
        }
        let raw = fs::read_to_string(&path)?;
        let parsed: LocalPolicyFile = toml::from_str(&raw).map_err(|err| {
            AgentError::PolicyDenied(format!("invalid {}: {err}", path.display()))
        })?;
        self.project_rules = parsed.rule;
        Ok(())
    }

    /// Record an in-memory session-scoped approval rule.
    pub fn record_session_approval(
        &mut self,
        session_id: &SessionId,
        tool: impl Into<String>,
        pattern: impl Into<String>,
        decision: PolicyDecision,
    ) {
        let rule = rule_from_approval(tool.into(), pattern.into(), decision);
        self.session_rules
            .entry(session_id.clone())
            .or_default()
            .push(rule);
    }

    /// Persist a project-scoped approval rule into `<workspace>/.axvel/policy.local.toml`
    /// and add it to the in-memory engine.
    pub fn record_project_approval(
        &mut self,
        workspace_root: &Path,
        tool: impl Into<String>,
        pattern: impl Into<String>,
        decision: PolicyDecision,
    ) -> Result<(), AgentError> {
        let rule = rule_from_approval(tool.into(), pattern.into(), decision);
        let path = project_policy_path(workspace_root);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut existing = if path.exists() {
            let raw = fs::read_to_string(&path)?;
            toml::from_str::<LocalPolicyFile>(&raw).unwrap_or_default()
        } else {
            LocalPolicyFile::default()
        };

        existing.rule.push(rule.clone());
        let serialized = toml::to_string_pretty(&existing)
            .map_err(|err| AgentError::PolicyDenied(format!("serialize policy: {err}")))?;

        let parent = path
            .parent()
            .ok_or_else(|| AgentError::PolicyDenied("policy path missing parent".into()))?;
        let mut tmp = NamedTempFile::new_in(parent)?;
        tmp.write_all(serialized.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(&path)
            .map_err(|err| AgentError::Io(err.error))?;

        self.project_rules.push(rule);
        Ok(())
    }

    /// Evaluate all active rules for `(session_id, tool, effects)` using `deny > ask > allow`.
    #[must_use]
    pub fn evaluate(
        &self,
        session_id: Option<&SessionId>,
        tool: &str,
        effects: &Effects,
    ) -> PolicyEvaluation {
        let mut matched_ask: Option<&PolicyRule> = None;
        let mut matched_allow: Option<&PolicyRule> = None;

        let session_slice = session_id
            .and_then(|sid| self.session_rules.get(sid))
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let all_rules = self
            .builtin_rules
            .iter()
            .chain(self.config_rules.iter())
            .chain(self.project_rules.iter())
            .chain(session_slice.iter());

        for rule in all_rules {
            if !rule_matches(rule, tool, effects) {
                continue;
            }
            match rule.decision {
                PolicyDecision::Deny => {
                    return PolicyEvaluation {
                        decision: PolicyDecision::Deny,
                        reason: rule
                            .reason
                            .clone()
                            .unwrap_or_else(|| format!("blocked by deny rule for tool '{tool}'")),
                        risk: RiskLevel::High,
                        matched_pattern: summarize_pattern(tool, effects),
                    };
                }
                PolicyDecision::Ask => {
                    if matched_ask.is_none() {
                        matched_ask = Some(rule);
                    }
                }
                PolicyDecision::Allow => {
                    if matched_allow.is_none() {
                        matched_allow = Some(rule);
                    }
                }
            }
        }

        if let Some(ask_rule) = matched_ask {
            return PolicyEvaluation {
                decision: PolicyDecision::Ask,
                reason: ask_rule
                    .reason
                    .clone()
                    .unwrap_or_else(|| format!("approval required by rule for '{tool}'")),
                risk: assess_risk(effects),
                matched_pattern: summarize_pattern(tool, effects),
            };
        }

        if let Some(allow_rule) = matched_allow {
            return PolicyEvaluation {
                decision: PolicyDecision::Allow,
                reason: allow_rule
                    .reason
                    .clone()
                    .unwrap_or_else(|| format!("allowed by policy rule for '{tool}'")),
                risk: assess_risk(effects),
                matched_pattern: summarize_pattern(tool, effects),
            };
        }

        default_effect_evaluation(tool, effects, self.effective_approve_policy(session_id))
    }
}

fn default_builtin_rules() -> Vec<PolicyRule> {
    vec![
        PolicyRule {
            tool: "*".to_owned(),
            match_criteria: RuleMatch {
                path_glob: vec![
                    "**/.env".to_owned(),
                    "**/.env.*".to_owned(),
                    "**/.ssh/**".to_owned(),
                    "**/*.pem".to_owned(),
                    "**/*.key".to_owned(),
                ],
                ..RuleMatch::default()
            },
            decision: PolicyDecision::Deny,
            reason: Some("access to sensitive secret/key files is denied by default".to_owned()),
        },
        PolicyRule {
            tool: "shell".to_owned(),
            match_criteria: RuleMatch {
                cmd_prefix: vec![
                    "rm -rf /".to_owned(),
                    "rm -rf ~".to_owned(),
                    "rm -rf .".to_owned(),
                    "mkfs".to_owned(),
                    "dd if=".to_owned(),
                    ":(){".to_owned(),
                    "format ".to_owned(),
                    "del /s /q".to_owned(),
                    "rd /s /q".to_owned(),
                    "remove-item -recurse -force".to_owned(),
                    "git reset --hard".to_owned(),
                    "git push --force".to_owned(),
                    "git push -f".to_owned(),
                    "git clean -fd".to_owned(),
                    "shutdown".to_owned(),
                    "reboot".to_owned(),
                ],
                ..RuleMatch::default()
            },
            decision: PolicyDecision::Deny,
            reason: Some("destructive shell command is denied by default".to_owned()),
        },
        PolicyRule {
            tool: "browser_navigate".to_owned(),
            match_criteria: RuleMatch {
                host: vec!["blocked:".to_owned()],
                ..RuleMatch::default()
            },
            decision: PolicyDecision::Deny,
            reason: Some("navigation to blocked URL scheme is denied by default".to_owned()),
        },
    ]
}

fn project_policy_path(workspace_root: &Path) -> PathBuf {
    AxvelPaths::workspace_config_file(workspace_root)
        .parent()
        .map(|p| p.join("policy.local.toml"))
        .unwrap_or_else(|| workspace_root.join(".axvel").join("policy.local.toml"))
}

fn rule_from_approval(tool: String, pattern: String, decision: PolicyDecision) -> PolicyRule {
    let mut match_criteria = RuleMatch::default();
    if let Some(prefix) = pattern.strip_prefix("cmd:") {
        match_criteria.cmd_prefix.push(prefix.to_owned());
    } else if let Some(glob) = pattern.strip_prefix("path:") {
        match_criteria.path_glob.push(glob.to_owned());
    } else if let Some(host) = pattern.strip_prefix("host:") {
        match_criteria.host.push(host.to_owned());
    }
    PolicyRule {
        tool,
        match_criteria,
        decision,
        reason: Some("user approval decision".to_owned()),
    }
}

fn summarize_pattern(tool: &str, effects: &Effects) -> String {
    match effects {
        Effects::None => format!("tool:{tool}"),
        Effects::Read(paths) | Effects::Write(paths) => paths
            .first()
            .map(|p| format!("path:{}", normalize_path_str(p)))
            .unwrap_or_else(|| format!("tool:{tool}")),
        Effects::Exec { cmd, .. } => {
            let prefix = cmd.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
            if prefix.is_empty() {
                format!("tool:{tool}")
            } else {
                format!("cmd:{prefix}")
            }
        }
        Effects::Net(host) => format!("host:{host}"),
        Effects::Composite(items) => items
            .first()
            .map(|e| summarize_pattern(tool, e))
            .unwrap_or_else(|| format!("tool:{tool}")),
    }
}

fn default_effect_evaluation(
    tool: &str,
    effects: &Effects,
    approve_policy: ApprovePolicy,
) -> PolicyEvaluation {
    let pattern = summarize_pattern(tool, effects);
    match effects {
        Effects::None | Effects::Read(_) => PolicyEvaluation {
            decision: PolicyDecision::Allow,
            reason: "read-only operation".to_owned(),
            risk: RiskLevel::Low,
            matched_pattern: pattern,
        },
        Effects::Write(_) => {
            let decision = match approve_policy {
                ApprovePolicy::Strict => PolicyDecision::Ask,
                ApprovePolicy::Ci | ApprovePolicy::Auto => PolicyDecision::Allow,
            };
            PolicyEvaluation {
                decision,
                reason: match decision {
                    PolicyDecision::Ask => format!("'{tool}' modifies workspace files"),
                    _ => format!("workspace write allowed under {approve_policy:?} policy"),
                },
                risk: RiskLevel::Medium,
                matched_pattern: pattern,
            }
        }
        Effects::Exec { .. } => {
            let decision = match approve_policy {
                ApprovePolicy::Strict | ApprovePolicy::Ci => PolicyDecision::Ask,
                ApprovePolicy::Auto => PolicyDecision::Allow,
            };
            PolicyEvaluation {
                decision,
                reason: match decision {
                    PolicyDecision::Ask => format!("'{tool}' executes an external command"),
                    _ => "command execution allowed under Auto policy".to_owned(),
                },
                risk: RiskLevel::High,
                matched_pattern: pattern,
            }
        }
        Effects::Net(_) => {
            let decision = match approve_policy {
                ApprovePolicy::Strict | ApprovePolicy::Ci => PolicyDecision::Ask,
                ApprovePolicy::Auto => PolicyDecision::Allow,
            };
            PolicyEvaluation {
                decision,
                reason: match decision {
                    PolicyDecision::Ask => format!("'{tool}' performs a network request"),
                    _ => "network request allowed under Auto policy".to_owned(),
                },
                risk: RiskLevel::Medium,
                matched_pattern: pattern,
            }
        }
        Effects::Composite(items) => {
            let mut best = PolicyEvaluation {
                decision: PolicyDecision::Allow,
                reason: "read-only composite operation".to_owned(),
                risk: RiskLevel::Low,
                matched_pattern: pattern,
            };
            for item in items {
                let eval = default_effect_evaluation(tool, item, approve_policy);
                if eval.decision == PolicyDecision::Deny {
                    return eval;
                }
                if eval.decision == PolicyDecision::Ask && best.decision == PolicyDecision::Allow {
                    best = eval;
                }
            }
            best
        }
    }
}

fn assess_risk(effects: &Effects) -> RiskLevel {
    match effects {
        Effects::None | Effects::Read(_) => RiskLevel::Low,
        Effects::Write(_) | Effects::Net(_) => RiskLevel::Medium,
        Effects::Exec { .. } => RiskLevel::High,
        Effects::Composite(items) => {
            items
                .iter()
                .map(assess_risk)
                .fold(RiskLevel::Low, |a, b| match (a, b) {
                    (RiskLevel::High, _) | (_, RiskLevel::High) => RiskLevel::High,
                    (RiskLevel::Medium, _) | (_, RiskLevel::Medium) => RiskLevel::Medium,
                    _ => RiskLevel::Low,
                })
        }
    }
}

fn rule_matches(rule: &PolicyRule, tool: &str, effects: &Effects) -> bool {
    if rule.tool != "*" && rule.tool != tool {
        return false;
    }

    let c = &rule.match_criteria;
    if c.cmd_prefix.is_empty() && c.path_glob.is_empty() && c.host.is_empty() {
        return true;
    }

    if !c.cmd_prefix.is_empty()
        && matches_cmd_prefix(
            &c.cmd_prefix,
            effects,
            rule.decision == PolicyDecision::Deny,
        )
    {
        return true;
    }
    if !c.path_glob.is_empty() && matches_path_glob(&c.path_glob, effects) {
        return true;
    }
    if !c.host.is_empty() && matches_host(&c.host, effects) {
        return true;
    }

    false
}

fn matches_cmd_prefix(prefixes: &[String], effects: &Effects, check_all_segments: bool) -> bool {
    match effects {
        Effects::Exec { cmd, .. } => {
            if check_all_segments {
                split_shell_segments(cmd).into_iter().any(|seg| {
                    let lower = seg.to_ascii_lowercase();
                    prefixes.iter().any(|p| {
                        let p_lower = p.trim().to_ascii_lowercase();
                        lower == p_lower
                            || lower.starts_with(&format!("{p_lower} "))
                            || lower.starts_with(&p_lower)
                    })
                })
            } else {
                let trimmed = cmd.trim();
                prefixes.iter().any(|p| {
                    let p = p.trim();
                    trimmed == p || trimmed.starts_with(&format!("{p} "))
                })
            }
        }
        Effects::Composite(items) => items
            .iter()
            .any(|e| matches_cmd_prefix(prefixes, e, check_all_segments)),
        _ => false,
    }
}

fn split_shell_segments(cmd: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let mut start = 0;
    let bytes = cmd.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let is_sep = bytes[i] == b';'
            || bytes[i] == b'\n'
            || bytes[i] == b'|'
            || (bytes[i] == b'&' && i + 1 < bytes.len() && bytes[i + 1] == b'&');
        if is_sep {
            let part = cmd[start..i].trim();
            if !part.is_empty() {
                segments.push(part);
            }
            if (bytes[i] == b'&' || bytes[i] == b'|')
                && i + 1 < bytes.len()
                && bytes[i + 1] == bytes[i]
            {
                i += 2;
            } else {
                i += 1;
            }
            start = i;
        } else {
            i += 1;
        }
    }
    let tail = cmd[start..].trim();
    if !tail.is_empty() {
        segments.push(tail);
    }
    segments
}

fn matches_path_glob(globs: &[String], effects: &Effects) -> bool {
    let matchers: Vec<GlobMatcher> = globs
        .iter()
        .filter_map(|g| {
            let normalized = g.replace('\\', "/").replace("~/", "**/");
            Glob::new(&normalized).ok().map(|gl| gl.compile_matcher())
        })
        .collect();

    if matchers.is_empty() {
        return false;
    }

    match effects {
        Effects::Read(paths) | Effects::Write(paths) => paths.iter().any(|p| {
            let norm = normalize_path_str(p);
            matchers
                .iter()
                .any(|m| m.is_match(&norm) || p.file_name().is_some_and(|name| m.is_match(name)))
        }),
        Effects::Exec { cwd: Some(p), .. } => {
            let norm = normalize_path_str(p);
            matchers.iter().any(|m| m.is_match(&norm))
        }
        Effects::Composite(items) => items.iter().any(|e| matches_path_glob(globs, e)),
        _ => false,
    }
}

fn matches_host(hosts: &[String], effects: &Effects) -> bool {
    match effects {
        Effects::Net(target) => hosts
            .iter()
            .any(|h| target.eq_ignore_ascii_case(h) || target.contains(h)),
        Effects::Composite(items) => items.iter().any(|e| matches_host(hosts, e)),
        _ => false,
    }
}

fn normalize_path_str(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Interactive approval coordinator bridging `EventTopic::ApprovalRequested` and `approval.respond`.
#[derive(Default)]
pub struct ApprovalBroker {
    pending: Mutex<HashMap<ApprovalId, oneshot::Sender<ApprovalRespondParams>>>,
}

impl ApprovalBroker {
    /// Create a new empty approval broker.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Emit `approval.requested` on `event_bus` and suspend until `respond` resolves `request_id`
    /// or `cancel` fires.
    #[allow(clippy::too_many_arguments)]
    pub async fn request_approval(
        &self,
        session_id: &SessionId,
        tool: &str,
        args: &Value,
        reason: &str,
        risk: RiskLevel,
        event_bus: &EventBus,
        cancel: &CancellationToken,
    ) -> Result<ApprovalRespondParams, AgentError> {
        let request_id = ApprovalId::new();
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self
                .pending
                .lock()
                .map_err(|_| AgentError::ApprovalCancelled)?;
            guard.insert(request_id.clone(), tx);
        }

        let payload = ApprovalRequestedData {
            request_id: request_id.clone(),
            tool: tool.to_owned(),
            args: args.clone(),
            reason: reason.to_owned(),
            risk,
        };
        let payload_val = serde_json::to_value(payload)?;
        if let Err(err) = event_bus
            .publish(
                Some(session_id.clone()),
                EventTopic::ApprovalRequested,
                payload_val,
            )
            .await
        {
            if let Ok(mut guard) = self.pending.lock() {
                guard.remove(&request_id);
            }
            return Err(AgentError::Core(err));
        }

        let outcome = tokio::select! {
            () = cancel.cancelled() => {
                if let Ok(mut guard) = self.pending.lock() {
                    guard.remove(&request_id);
                }
                return Err(AgentError::ApprovalCancelled);
            }
            res = rx => {
                res.map_err(|_| AgentError::ApprovalCancelled)?
            }
        };

        if outcome.decision == ApprovalDecision::Deny {
            return Ok(outcome);
        }
        Ok(outcome)
    }

    /// Resolve a pending approval request initiated by [`Self::request_approval`].
    pub fn respond(&self, params: ApprovalRespondParams) -> Result<(), AgentError> {
        let tx = {
            let mut guard = self
                .pending
                .lock()
                .map_err(|_| AgentError::ApprovalCancelled)?;
            guard.remove(&params.request_id)
        };
        let Some(sender) = tx else {
            return Err(AgentError::Tool(crate::error::ToolError::NotFound(
                format!("approval request {}", params.request_id),
            )));
        };
        sender
            .send(params)
            .map_err(|_| AgentError::ApprovalCancelled)
    }
}
