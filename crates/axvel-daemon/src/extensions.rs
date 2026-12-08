//! Persistence, validation, keyring secret management, and runtime synchronization
//! for MCP servers (`[mcp.servers.*]`) and progressive skills (`SKILL.md` + `[skills]`).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{Duration, Instant};

use axvel_agent::{
    McpHost, McpServerConfig, McpServerStatus, McpToolSchema, McpTransport, SkillDoc,
    SkillRegistry, SkillScope,
};
use axvel_core::{AxvelPaths, McpServerFileEntry};
use axvel_inference::providers::SecretStore;
use axvel_protocol::jsonrpc::{JsonRpcError, error_codes};
use axvel_protocol::methods::{
    AckResult, ConfigScope, McpKeyValueDto, McpKeyValueInput, McpListParams, McpListResult,
    McpReloadParams, McpReloadResult, McpRemoveParams, McpServerDto, McpServerState, McpTestParams,
    McpTestResult, McpToggleParams, McpToolSummaryDto, McpTransportKind, McpUpsertParams, SkillDto,
    SkillsListParams, SkillsListResult, SkillsReloadParams, SkillsReloadResult, SkillsRemoveParams,
    SkillsToggleParams, SkillsUpsertParams,
};
use serde_json::Value;

const MCP_STDIO_TEST_TIMEOUT: Duration = Duration::from_secs(60);
const MCP_HTTP_TEST_TIMEOUT: Duration = Duration::from_secs(10);

fn mcp_test_timeout_for(entry: &McpServerFileEntry) -> Duration {
    match parse_transport_kind(&entry.transport) {
        McpTransportKind::Stdio => MCP_STDIO_TEST_TIMEOUT,
        McpTransportKind::Http | McpTransportKind::Sse => MCP_HTTP_TEST_TIMEOUT,
    }
}

fn invalid_params(msg: impl Into<String>) -> JsonRpcError {
    JsonRpcError::new(error_codes::INVALID_PARAMS, msg.into(), None)
}

fn internal_err(msg: impl std::fmt::Display) -> JsonRpcError {
    JsonRpcError::new(error_codes::INTERNAL_ERROR, msg.to_string(), None)
}

fn scope_config_path(
    paths: &AxvelPaths,
    scope: ConfigScope,
    workspace: Option<&Path>,
) -> Result<PathBuf, JsonRpcError> {
    match scope {
        ConfigScope::Global => Ok(paths.config_file()),
        ConfigScope::Workspace => {
            let ws = workspace.ok_or_else(|| {
                invalid_params("workspace path is required for workspace-scoped configuration")
            })?;
            Ok(AxvelPaths::workspace_config_file(ws))
        }
    }
}

fn scope_skills_dir(
    paths: &AxvelPaths,
    scope: ConfigScope,
    workspace: Option<&Path>,
) -> Result<PathBuf, JsonRpcError> {
    match scope {
        ConfigScope::Global => Ok(paths.skills_dir()),
        ConfigScope::Workspace => {
            let ws = workspace.ok_or_else(|| {
                invalid_params("workspace path is required for workspace-scoped skills")
            })?;
            Ok(AxvelPaths::workspace_skills_dir(ws))
        }
    }
}

fn read_toml_table(path: &Path) -> Result<toml::Table, JsonRpcError> {
    if !path.exists() {
        return Ok(toml::Table::new());
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| internal_err(format!("failed reading {}: {e}", path.display())))?;
    if raw.trim().is_empty() {
        return Ok(toml::Table::new());
    }
    toml::from_str::<toml::Table>(&raw)
        .map_err(|e| internal_err(format!("failed parsing TOML in {}: {e}", path.display())))
}

fn write_toml_table(path: &Path, table: &toml::Table) -> Result<(), JsonRpcError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| internal_err(format!("failed creating {}: {e}", parent.display())))?;
    }
    let serialized = toml::to_string_pretty(table)
        .map_err(|e| internal_err(format!("failed serializing TOML: {e}")))?;
    fs::write(path, serialized)
        .map_err(|e| internal_err(format!("failed writing {}: {e}", path.display())))
}

fn ensure_subtable<'a>(
    table: &'a mut toml::Table,
    key: &str,
) -> Result<&'a mut toml::Table, JsonRpcError> {
    let val = table
        .entry(key.to_owned())
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    val.as_table_mut()
        .ok_or_else(|| internal_err(format!("config key '{key}' is not a TOML table")))
}

fn load_mcp_entries_from_file(
    path: &Path,
) -> Result<BTreeMap<String, McpServerFileEntry>, JsonRpcError> {
    let table = read_toml_table(path)?;
    let Some(servers_val) = table.get("mcp").and_then(|v| v.get("servers")) else {
        return Ok(BTreeMap::new());
    };
    let Some(servers_tbl) = servers_val.as_table() else {
        return Ok(BTreeMap::new());
    };
    let mut out = BTreeMap::new();
    for (name, val) in servers_tbl {
        if let Ok(entry) = val.clone().try_into::<McpServerFileEntry>() {
            out.insert(name.clone(), entry);
        }
    }
    Ok(out)
}

fn save_mcp_entry_to_file(
    path: &Path,
    name: &str,
    entry: &McpServerFileEntry,
) -> Result<(), JsonRpcError> {
    let mut table = read_toml_table(path)?;
    let mcp_tbl = ensure_subtable(&mut table, "mcp")?;
    let servers_tbl = ensure_subtable(mcp_tbl, "servers")?;
    let entry_val = toml::Value::try_from(entry)
        .map_err(|e| internal_err(format!("failed encoding MCP server '{name}': {e}")))?;
    servers_tbl.insert(name.to_owned(), entry_val);
    write_toml_table(path, &table)
}

fn remove_mcp_entry_from_file(
    path: &Path,
    name: &str,
) -> Result<Option<McpServerFileEntry>, JsonRpcError> {
    if !path.exists() {
        return Ok(None);
    }
    let mut table = read_toml_table(path)?;
    let removed = table
        .get_mut("mcp")
        .and_then(toml::Value::as_table_mut)
        .and_then(|mcp| mcp.get_mut("servers"))
        .and_then(toml::Value::as_table_mut)
        .and_then(|servers| servers.remove(name));

    let Some(val) = removed else {
        return Ok(None);
    };
    write_toml_table(path, &table)?;
    let parsed = val.try_into::<McpServerFileEntry>().ok();
    Ok(parsed)
}

/// Load disabled skill IDs from a config TOML file.
pub fn load_disabled_skills_from_file(path: &Path) -> Result<BTreeSet<String>, JsonRpcError> {
    let table = read_toml_table(path)?;
    let Some(disabled_arr) = table
        .get("skills")
        .and_then(|v| v.get("disabled"))
        .and_then(toml::Value::as_array)
    else {
        return Ok(BTreeSet::new());
    };
    Ok(disabled_arr
        .iter()
        .filter_map(toml::Value::as_str)
        .map(str::to_owned)
        .collect())
}

fn set_skill_disabled_in_file(path: &Path, id: &str, disabled: bool) -> Result<(), JsonRpcError> {
    if !path.exists() && !disabled {
        return Ok(());
    }
    let mut table = read_toml_table(path)?;
    let mut set = load_disabled_skills_from_file(path)?;
    if disabled {
        set.insert(id.to_owned());
    } else {
        set.remove(id);
    }

    if set.is_empty() {
        if let Some(skills_tbl) = table.get_mut("skills").and_then(toml::Value::as_table_mut) {
            skills_tbl.remove("disabled");
            if skills_tbl.is_empty() {
                table.remove("skills");
            }
        }
    } else {
        let skills_tbl = ensure_subtable(&mut table, "skills")?;
        let arr = set.into_iter().map(toml::Value::String).collect();
        skills_tbl.insert("disabled".to_owned(), toml::Value::Array(arr));
    }

    write_toml_table(path, &table)
}

fn workspace_hash_prefix(ws: &Path) -> String {
    let norm = ws.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    let hex = blake3::hash(norm.as_bytes()).to_hex();
    hex.chars().take(8).collect()
}

fn mcp_secret_ref(
    scope: ConfigScope,
    workspace: Option<&Path>,
    server: &str,
    kind: &str,
    key: &str,
) -> String {
    let scope_tag = match (scope, workspace) {
        (ConfigScope::Global, _) | (ConfigScope::Workspace, None) => "global".to_owned(),
        (ConfigScope::Workspace, Some(ws)) => format!("ws.{}", workspace_hash_prefix(ws)),
    };
    format!("mcp.{scope_tag}.{server}.{kind}.{key}")
}

fn validate_server_name(raw: &str) -> Result<String, JsonRpcError> {
    let name = raw.trim();
    if name.is_empty() || name.len() > 64 {
        return Err(invalid_params(
            "MCP server name must be between 1 and 64 characters",
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        || name.starts_with('.')
        || name.contains("..")
    {
        return Err(invalid_params(
            "MCP server name may only contain ASCII letters, digits, '-', '_', and single '.'",
        ));
    }
    Ok(name.to_owned())
}

fn parse_transport_kind(raw: &str) -> McpTransportKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "http" => McpTransportKind::Http,
        "sse" => McpTransportKind::Sse,
        _ => McpTransportKind::Stdio,
    }
}

struct ScopedMcpEntry {
    scope: ConfigScope,
    entry: McpServerFileEntry,
}

fn load_effective_mcp_entries(
    paths: &AxvelPaths,
    workspace: Option<&Path>,
) -> Result<BTreeMap<String, ScopedMcpEntry>, JsonRpcError> {
    let mut map = BTreeMap::new();
    for (name, entry) in load_mcp_entries_from_file(&paths.config_file())? {
        map.insert(
            name,
            ScopedMcpEntry {
                scope: ConfigScope::Global,
                entry,
            },
        );
    }
    if let Some(ws) = workspace {
        let ws_file = AxvelPaths::workspace_config_file(ws);
        for (name, entry) in load_mcp_entries_from_file(&ws_file)? {
            map.insert(
                name,
                ScopedMcpEntry {
                    scope: ConfigScope::Workspace,
                    entry,
                },
            );
        }
    }
    Ok(map)
}

fn resolve_entry_to_agent_config(
    name: &str,
    entry: &McpServerFileEntry,
    secrets: &dyn SecretStore,
) -> McpServerConfig {
    let kind = parse_transport_kind(&entry.transport);
    let transport = match kind {
        McpTransportKind::Stdio => {
            let mut env = entry.env.clone();
            for (k, key_ref) in &entry.secret_env {
                if let Ok(Some(val)) = secrets.get_secret(key_ref) {
                    env.insert(k.clone(), val);
                }
            }
            McpTransport::Stdio {
                command: entry.command.clone().unwrap_or_default(),
                args: entry.args.clone(),
                env,
            }
        }
        McpTransportKind::Http | McpTransportKind::Sse => {
            let mut headers = entry.headers.clone();
            for (k, key_ref) in &entry.secret_headers {
                if let Ok(Some(val)) = secrets.get_secret(key_ref) {
                    headers.insert(k.clone(), val);
                }
            }
            McpTransport::Http {
                url: entry.url.clone().unwrap_or_default(),
                headers,
            }
        }
    };

    McpServerConfig {
        name: name.to_owned(),
        transport,
        enabled: entry.enabled,
    }
}

/// Hydrate or synchronize [`McpHost`] from global and optional workspace `config.toml`.
pub async fn sync_mcp_host(
    paths: &AxvelPaths,
    workspace: Option<&Path>,
    secrets: &dyn SecretStore,
    mcp_host: &McpHost,
) -> Result<(), JsonRpcError> {
    let entries = load_effective_mcp_entries(paths, workspace)?;
    let configs = entries
        .iter()
        .map(|(name, scoped)| resolve_entry_to_agent_config(name, &scoped.entry, secrets))
        .collect();
    mcp_host.sync_servers(configs).await;
    Ok(())
}

/// Summarize a JSON Schema object's `properties` and `required` fields into one concise line.
#[must_use]
pub fn summarize_input_schema(schema: &Value) -> Option<String> {
    let props = schema.get("properties").and_then(Value::as_object)?;
    if props.is_empty() {
        return None;
    }
    let required: HashSet<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    let mut parts: Vec<String> = props
        .iter()
        .map(|(k, v)| {
            let ty = v.get("type").and_then(Value::as_str).unwrap_or("any");
            if required.contains(k.as_str()) {
                format!("{k}: {ty} (required)")
            } else {
                format!("{k}?: {ty}")
            }
        })
        .collect();
    parts.sort();
    let joined = parts.join(", ");
    if joined.chars().count() > 140 {
        let prefix: String = joined.chars().take(137).collect();
        Some(format!("{prefix}..."))
    } else {
        Some(joined)
    }
}

fn build_kv_dtos(
    plain: &BTreeMap<String, String>,
    secret_refs: &BTreeMap<String, String>,
    secrets: &dyn SecretStore,
) -> Vec<McpKeyValueDto> {
    let mut keys: BTreeSet<&String> = plain.keys().collect();
    keys.extend(secret_refs.keys());
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        if let Some(key_ref) = secret_refs.get(key) {
            let has_secret = secrets
                .get_secret(key_ref)
                .ok()
                .flatten()
                .is_some_and(|v| !v.is_empty());
            out.push(McpKeyValueDto {
                key: key.clone(),
                value: None,
                is_secret: true,
                has_secret,
            });
        } else if let Some(val) = plain.get(key) {
            out.push(McpKeyValueDto {
                key: key.clone(),
                value: Some(val.clone()),
                is_secret: false,
                has_secret: false,
            });
        }
    }
    out
}

fn build_mcp_dto(
    name: &str,
    scope: ConfigScope,
    entry: &McpServerFileEntry,
    snapshot: Option<&(McpServerStatus, Vec<McpToolSchema>)>,
    secrets: &dyn SecretStore,
) -> McpServerDto {
    let transport = parse_transport_kind(&entry.transport);
    let (connected, schema_version, last_error, tools) = match snapshot {
        Some((st, schemas)) => {
            let tools = schemas
                .iter()
                .map(|s| McpToolSummaryDto {
                    name: s.tool.clone(),
                    description: s.description.clone(),
                    schema_summary: summarize_input_schema(&s.input_schema),
                    input_schema: s.input_schema.clone(),
                })
                .collect();
            (
                entry.enabled && st.connected,
                st.schema_version,
                st.last_error.clone(),
                tools,
            )
        }
        None => (false, 1, None, Vec::new()),
    };

    let status = if !entry.enabled {
        McpServerState::Disconnected
    } else if connected {
        McpServerState::Connected
    } else if last_error.is_some() {
        McpServerState::Error
    } else {
        McpServerState::Disconnected
    };

    let tool_count = tools.len();
    McpServerDto {
        name: name.to_owned(),
        scope,
        transport,
        transport_kind: transport.as_str().to_owned(),
        command: entry.command.clone(),
        args: entry.args.clone(),
        env: build_kv_dtos(&entry.env, &entry.secret_env, secrets),
        url: entry.url.clone(),
        headers: build_kv_dtos(&entry.headers, &entry.secret_headers, secrets),
        enabled: entry.enabled,
        status,
        connected,
        schema_version,
        tool_count,
        tools,
        last_error,
    }
}

struct PartitionedKv {
    plain: BTreeMap<String, String>,
    secret_refs: BTreeMap<String, String>,
}

fn apply_kv_inputs(
    inputs: Vec<McpKeyValueInput>,
    old_secret_refs: &BTreeMap<String, String>,
    scope: ConfigScope,
    workspace: Option<&Path>,
    server: &str,
    kind: &str,
    secrets: &dyn SecretStore,
) -> Result<PartitionedKv, JsonRpcError> {
    let mut plain = BTreeMap::new();
    let mut secret_refs = BTreeMap::new();

    for item in inputs {
        let key = item.key.trim();
        if key.is_empty() {
            continue;
        }
        if item.is_secret {
            let key_ref = mcp_secret_ref(scope, workspace, server, kind, key);
            if let Some(val) = item
                .value
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                secrets
                    .set_secret(&key_ref, val)
                    .map_err(|e| internal_err(format!("keyring secret write failed: {e}")))?;
            }
            secret_refs.insert(key.to_owned(), key_ref);
        } else {
            plain.insert(key.to_owned(), item.value.unwrap_or_default());
        }
    }

    for (old_k, old_ref) in old_secret_refs {
        if !secret_refs.contains_key(old_k) {
            let _ = secrets.delete_secret(old_ref);
        }
    }

    Ok(PartitionedKv { plain, secret_refs })
}

fn delete_entry_secrets(entry: &McpServerFileEntry, secrets: &dyn SecretStore) {
    for key_ref in entry.secret_env.values() {
        let _ = secrets.delete_secret(key_ref);
    }
    for key_ref in entry.secret_headers.values() {
        let _ = secrets.delete_secret(key_ref);
    }
}

/// Handle `mcp.list`.
pub async fn mcp_list(
    paths: &AxvelPaths,
    secrets: &dyn SecretStore,
    mcp_host: &McpHost,
    params: McpListParams,
) -> Result<McpListResult, JsonRpcError> {
    let ws = params.workspace.as_deref();
    sync_mcp_host(paths, ws, secrets, mcp_host).await?;
    let entries = load_effective_mcp_entries(paths, ws)?;
    let snapshots: HashMap<String, (McpServerStatus, Vec<McpToolSchema>)> = mcp_host
        .list_server_snapshots()
        .await
        .into_iter()
        .map(|pair| (pair.0.name.clone(), pair))
        .collect();

    let servers = entries
        .iter()
        .map(|(name, scoped)| {
            build_mcp_dto(
                name,
                scoped.scope,
                &scoped.entry,
                snapshots.get(name),
                secrets,
            )
        })
        .collect();

    Ok(McpListResult { servers })
}

/// Handle `mcp.upsert`.
pub async fn mcp_upsert(
    paths: &AxvelPaths,
    secrets: &dyn SecretStore,
    mcp_host: &McpHost,
    params: McpUpsertParams,
) -> Result<McpServerDto, JsonRpcError> {
    let name = validate_server_name(&params.name)?;
    let ws = params.workspace.as_deref();
    let target_file = scope_config_path(paths, params.scope, ws)?;

    let existing_entries = load_mcp_entries_from_file(&target_file)?;
    let existing = existing_entries.get(&name);
    let old_secret_env = existing.map(|e| &e.secret_env);
    let old_secret_headers = existing.map(|e| &e.secret_headers);

    let empty_map = BTreeMap::new();
    let env_kv = apply_kv_inputs(
        params.env,
        old_secret_env.unwrap_or(&empty_map),
        params.scope,
        ws,
        &name,
        "env",
        secrets,
    )?;
    let headers_kv = apply_kv_inputs(
        params.headers,
        old_secret_headers.unwrap_or(&empty_map),
        params.scope,
        ws,
        &name,
        "header",
        secrets,
    )?;

    let (command, args, url) = match params.transport {
        McpTransportKind::Stdio => {
            let cmd = params
                .command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| invalid_params("stdio MCP server requires a non-empty command"))?
                .to_owned();
            (Some(cmd), params.args, None)
        }
        McpTransportKind::Http | McpTransportKind::Sse => {
            let u = params
                .url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| invalid_params("http/sse MCP server requires a non-empty URL"))?
                .to_owned();
            (None, Vec::new(), Some(u))
        }
    };

    let entry = McpServerFileEntry {
        transport: params.transport.as_str().to_owned(),
        command,
        args,
        env: env_kv.plain,
        secret_env: env_kv.secret_refs,
        url,
        headers: headers_kv.plain,
        secret_headers: headers_kv.secret_refs,
        enabled: params.enabled,
    };

    save_mcp_entry_to_file(&target_file, &name, &entry)?;
    sync_mcp_host(paths, ws, secrets, mcp_host).await?;

    let effective = load_effective_mcp_entries(paths, ws)?;
    let effective_entry = effective.get(&name);
    let snapshot = mcp_host.get_server_snapshot(&name).await;
    Ok(build_mcp_dto(
        &name,
        effective_entry.map_or(params.scope, |s| s.scope),
        effective_entry.map_or(&entry, |s| &s.entry),
        snapshot.as_ref(),
        secrets,
    ))
}

/// Handle `mcp.remove`.
pub async fn mcp_remove(
    paths: &AxvelPaths,
    secrets: &dyn SecretStore,
    mcp_host: &McpHost,
    params: McpRemoveParams,
) -> Result<AckResult, JsonRpcError> {
    let name = validate_server_name(&params.name)?;
    let ws = params.workspace.as_deref();

    let mut removed_entry = None;
    match params.scope {
        Some(scope) => {
            let file = scope_config_path(paths, scope, ws)?;
            removed_entry = remove_mcp_entry_from_file(&file, &name)?;
        }
        None => {
            if let Some(ws_root) = ws {
                let ws_file = AxvelPaths::workspace_config_file(ws_root);
                removed_entry = remove_mcp_entry_from_file(&ws_file, &name)?;
            }
            if removed_entry.is_none() {
                removed_entry = remove_mcp_entry_from_file(&paths.config_file(), &name)?;
            }
        }
    }

    let ok = if let Some(entry) = removed_entry {
        delete_entry_secrets(&entry, secrets);
        true
    } else {
        mcp_host.remove_server(&name).await
    };

    sync_mcp_host(paths, ws, secrets, mcp_host).await?;
    Ok(AckResult { ok })
}

/// Handle `mcp.toggle`.
pub async fn mcp_toggle(
    paths: &AxvelPaths,
    secrets: &dyn SecretStore,
    mcp_host: &McpHost,
    params: McpToggleParams,
) -> Result<McpServerDto, JsonRpcError> {
    let name = validate_server_name(&params.name)?;
    let ws = params.workspace.as_deref();

    let target_scope = match params.scope {
        Some(s) => s,
        None => {
            let effective = load_effective_mcp_entries(paths, ws)?;
            effective
                .get(&name)
                .map(|s| s.scope)
                .ok_or_else(|| invalid_params(format!("MCP server '{name}' not found")))?
        }
    };

    let file = scope_config_path(paths, target_scope, ws)?;
    let mut entries = load_mcp_entries_from_file(&file)?;
    let mut entry = entries.remove(&name).ok_or_else(|| {
        invalid_params(format!(
            "MCP server '{name}' not found in {target_scope:?} scope"
        ))
    })?;

    entry.enabled = params.enabled;
    save_mcp_entry_to_file(&file, &name, &entry)?;
    sync_mcp_host(paths, ws, secrets, mcp_host).await?;

    let snapshot = mcp_host.get_server_snapshot(&name).await;
    Ok(build_mcp_dto(
        &name,
        target_scope,
        &entry,
        snapshot.as_ref(),
        secrets,
    ))
}

/// Handle `mcp.test`.
pub async fn mcp_test(
    paths: &AxvelPaths,
    secrets: &dyn SecretStore,
    mcp_host: &McpHost,
    params: McpTestParams,
) -> Result<McpTestResult, JsonRpcError> {
    let name = validate_server_name(&params.server)?;
    let ws = params.workspace.as_deref();
    sync_mcp_host(paths, ws, secrets, mcp_host).await?;

    let entries = load_effective_mcp_entries(paths, ws)?;
    let scoped = entries
        .get(&name)
        .ok_or_else(|| invalid_params(format!("MCP server '{name}' is not configured")))?;

    if !scoped.entry.enabled {
        let snapshot = mcp_host.get_server_snapshot(&name).await;
        let dto = build_mcp_dto(
            &name,
            scoped.scope,
            &scoped.entry,
            snapshot.as_ref(),
            secrets,
        );
        return Ok(McpTestResult {
            server: dto,
            ok: false,
            latency_ms: 0,
            error: Some(format!(
                "MCP server '{name}' is disabled. Enable it to test."
            )),
        });
    }

    let started = Instant::now();
    let res = mcp_host
        .test_server(&name, mcp_test_timeout_for(&scoped.entry))
        .await;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let snapshot = mcp_host.get_server_snapshot(&name).await;
    let dto = build_mcp_dto(
        &name,
        scoped.scope,
        &scoped.entry,
        snapshot.as_ref(),
        secrets,
    );

    match res {
        Ok(_) => Ok(McpTestResult {
            server: dto,
            ok: true,
            latency_ms,
            error: None,
        }),
        Err(err) => Ok(McpTestResult {
            server: dto,
            ok: false,
            latency_ms,
            error: Some(err.to_string()),
        }),
    }
}

/// Handle `mcp.reload`.
pub async fn mcp_reload(
    paths: &AxvelPaths,
    secrets: &dyn SecretStore,
    mcp_host: &McpHost,
    params: McpReloadParams,
) -> Result<McpReloadResult, JsonRpcError> {
    let ws = params.workspace.as_deref();
    sync_mcp_host(paths, ws, secrets, mcp_host).await?;
    let entries = load_effective_mcp_entries(paths, ws)?;

    if let Some(ref single) = params.server {
        let name = validate_server_name(single)?;
        if let Some(scoped) = entries.get(&name)
            && scoped.entry.enabled
        {
            let _ = mcp_host
                .test_server(&name, mcp_test_timeout_for(&scoped.entry))
                .await;
        }
    } else {
        for (name, scoped) in &entries {
            if scoped.entry.enabled {
                let _ = mcp_host
                    .test_server(name, mcp_test_timeout_for(&scoped.entry))
                    .await;
            }
        }
    }

    let list = mcp_list(
        paths,
        secrets,
        mcp_host,
        McpListParams {
            workspace: params.workspace,
        },
    )
    .await?;
    Ok(McpReloadResult {
        servers: list.servers,
    })
}

// ---------------------------------------------------------------------------
// Skills helpers & RPC handlers
// ---------------------------------------------------------------------------

use std::collections::HashMap;

fn is_windows_reserved_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Validate a skill slug ID to prevent path traversal or invalid directory names.
pub fn validate_skill_id(raw: &str) -> Result<String, JsonRpcError> {
    if raw.is_empty() || raw.len() > 64 {
        return Err(invalid_params(
            "skill id must be between 1 and 64 characters",
        ));
    }
    if raw.contains("..")
        || raw.contains('/')
        || raw.contains('\\')
        || raw.contains(':')
        || raw.starts_with('.')
    {
        return Err(invalid_params(format!(
            "invalid skill id '{raw}': path separators and traversal segments are forbidden"
        )));
    }
    let mut chars = raw.chars();
    let Some(first) = chars.next() else {
        return Err(invalid_params("skill id cannot be empty"));
    };
    if !first.is_ascii_alphanumeric() {
        return Err(invalid_params(
            "skill id must start with an ASCII letter or digit",
        ));
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) {
        return Err(invalid_params(
            "skill id may only contain ASCII letters, digits, '-' and '_'",
        ));
    }
    if is_windows_reserved_name(raw) {
        return Err(invalid_params(format!(
            "invalid skill id '{raw}': reserved filesystem name"
        )));
    }
    Ok(raw.to_owned())
}

fn slugify_skill_name(name: &str) -> Result<String, JsonRpcError> {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    let truncated: String = trimmed.chars().take(64).collect();
    let final_slug = truncated.trim_matches('-');
    validate_skill_id(final_slug)
}

fn quote_yaml_scalar(value: &str) -> String {
    let cleaned = value.replace(['\r', '\n'], " ").trim().to_owned();
    let escaped = cleaned.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn format_skill_markdown(name: &str, description: &str, triggers: &[String], body: &str) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!("name: {}\n", quote_yaml_scalar(name)));
    out.push_str(&format!(
        "description: {}\n",
        quote_yaml_scalar(description)
    ));
    let clean_triggers: Vec<String> = triggers
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .map(quote_yaml_scalar)
        .collect();
    if !clean_triggers.is_empty() {
        out.push_str(&format!("triggers: [{}]\n", clean_triggers.join(", ")));
    }
    out.push_str("---\n\n");
    out.push_str(body.trim_start_matches('\n'));
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn body_preview(body: &str) -> String {
    let line = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.chars().count() > 140 {
        let prefix: String = line.chars().take(137).collect();
        format!("{prefix}...")
    } else {
        line.to_owned()
    }
}

fn skill_doc_to_dto(doc: &SkillDoc) -> SkillDto {
    let scope = match doc.scope {
        SkillScope::Global => ConfigScope::Global,
        SkillScope::Workspace => ConfigScope::Workspace,
    };
    SkillDto {
        id: doc.id.clone(),
        name: doc.pointer.name.clone(),
        description: doc.pointer.trigger.clone(),
        trigger: doc.pointer.trigger.clone(),
        scope,
        path: doc.pointer.source_path.clone(),
        source_path: doc.pointer.source_path.clone(),
        enabled: doc.enabled,
        triggers: doc.triggers.clone(),
        body: doc.body.clone(),
        preview: body_preview(&doc.body),
    }
}

/// Synchronize [`SkillRegistry`] workspace root & disabled sets from config TOMLs and reload.
pub fn refresh_skill_registry(
    paths: &AxvelPaths,
    workspace: Option<&Path>,
    skills_lock: &RwLock<SkillRegistry>,
) -> Result<axvel_agent::SkillReloadDiff, JsonRpcError> {
    let global_disabled = load_disabled_skills_from_file(&paths.config_file())?;
    let ws_disabled = match workspace {
        Some(ws) => load_disabled_skills_from_file(&AxvelPaths::workspace_config_file(ws))?,
        None => BTreeSet::new(),
    };

    let mut guard = skills_lock
        .write()
        .map_err(|_| internal_err("skill registry lock poisoned"))?;
    if workspace.is_some() {
        guard.set_workspace_root(workspace);
    }
    guard.set_disabled(global_disabled, ws_disabled);
    guard
        .reload()
        .map_err(|e| internal_err(format!("failed reloading skills: {e}")))
}

/// Handle `skills.list`.
pub fn skills_list(
    paths: &AxvelPaths,
    skills_lock: &RwLock<SkillRegistry>,
    params: SkillsListParams,
) -> Result<SkillsListResult, JsonRpcError> {
    let _ = refresh_skill_registry(paths, params.workspace.as_deref(), skills_lock)?;
    let guard = skills_lock
        .read()
        .map_err(|_| internal_err("skill registry lock poisoned"))?;
    let skills = guard.all_skills().iter().map(skill_doc_to_dto).collect();
    Ok(SkillsListResult { skills })
}

/// Handle `skills.reload`.
pub fn skills_reload(
    paths: &AxvelPaths,
    skills_lock: &RwLock<SkillRegistry>,
    params: SkillsReloadParams,
) -> Result<SkillsReloadResult, JsonRpcError> {
    let diff = refresh_skill_registry(paths, params.workspace.as_deref(), skills_lock)?;
    let guard = skills_lock
        .read()
        .map_err(|_| internal_err("skill registry lock poisoned"))?;
    let skills = guard.all_skills().iter().map(skill_doc_to_dto).collect();
    Ok(SkillsReloadResult {
        added: diff.added,
        updated: diff.updated,
        removed: diff.removed,
        skills,
    })
}

/// Handle `skills.upsert`.
pub fn skills_upsert(
    paths: &AxvelPaths,
    skills_lock: &RwLock<SkillRegistry>,
    params: SkillsUpsertParams,
) -> Result<SkillDto, JsonRpcError> {
    let ws = params.workspace.as_deref();
    let id = match params.id.as_deref() {
        Some(raw) => validate_skill_id(raw)?,
        None => slugify_skill_name(&params.name)?,
    };

    let name = params.name.trim();
    if name.is_empty() {
        return Err(invalid_params("skill name cannot be empty"));
    }

    let base_dir = scope_skills_dir(paths, params.scope, ws)?;
    fs::create_dir_all(&base_dir)
        .map_err(|e| internal_err(format!("failed creating skills dir: {e}")))?;

    let skill_dir = base_dir.join(&id);
    if skill_dir.parent() != Some(base_dir.as_path()) {
        return Err(invalid_params(
            "invalid skill path outside skills directory",
        ));
    }
    fs::create_dir_all(&skill_dir)
        .map_err(|e| internal_err(format!("failed creating skill directory: {e}")))?;

    let content = format_skill_markdown(name, &params.description, &params.triggers, &params.body);
    let skill_file = skill_dir.join("SKILL.md");
    fs::write(&skill_file, content)
        .map_err(|e| internal_err(format!("failed writing {}: {e}", skill_file.display())))?;

    let cfg_path = scope_config_path(paths, params.scope, ws)?;
    set_skill_disabled_in_file(&cfg_path, &id, !params.enabled)?;

    let _ = refresh_skill_registry(paths, ws, skills_lock)?;
    let guard = skills_lock
        .read()
        .map_err(|_| internal_err("skill registry lock poisoned"))?;
    let target_scope = match params.scope {
        ConfigScope::Global => SkillScope::Global,
        ConfigScope::Workspace => SkillScope::Workspace,
    };
    guard
        .all_skills()
        .into_iter()
        .find(|s| s.id == id && s.scope == target_scope)
        .map(|s| skill_doc_to_dto(&s))
        .ok_or_else(|| internal_err(format!("saved skill '{id}' missing after reload")))
}

/// Handle `skills.toggle`.
pub fn skills_toggle(
    paths: &AxvelPaths,
    skills_lock: &RwLock<SkillRegistry>,
    params: SkillsToggleParams,
) -> Result<SkillDto, JsonRpcError> {
    let id = validate_skill_id(&params.id)?;
    let ws = params.workspace.as_deref();
    let cfg_path = scope_config_path(paths, params.scope, ws)?;

    let base_dir = scope_skills_dir(paths, params.scope, ws)?;
    let skill_file = base_dir.join(&id).join("SKILL.md");
    if !skill_file.is_file() {
        return Err(invalid_params(format!(
            "skill '{id}' not found in {:?} scope",
            params.scope
        )));
    }

    set_skill_disabled_in_file(&cfg_path, &id, !params.enabled)?;
    let _ = refresh_skill_registry(paths, ws, skills_lock)?;
    let guard = skills_lock
        .read()
        .map_err(|_| internal_err("skill registry lock poisoned"))?;
    let target_scope = match params.scope {
        ConfigScope::Global => SkillScope::Global,
        ConfigScope::Workspace => SkillScope::Workspace,
    };
    guard
        .all_skills()
        .into_iter()
        .find(|s| s.id == id && s.scope == target_scope)
        .map(|s| skill_doc_to_dto(&s))
        .ok_or_else(|| invalid_params(format!("skill '{id}' not found after reload")))
}

/// Handle `skills.remove`.
pub fn skills_remove(
    paths: &AxvelPaths,
    skills_lock: &RwLock<SkillRegistry>,
    params: SkillsRemoveParams,
) -> Result<AckResult, JsonRpcError> {
    let id = validate_skill_id(&params.id)?;
    let ws = params.workspace.as_deref();
    let base_dir = scope_skills_dir(paths, params.scope, ws)?;
    let skill_dir = base_dir.join(&id);
    if skill_dir.parent() != Some(base_dir.as_path()) {
        return Err(invalid_params(
            "invalid skill path outside skills directory",
        ));
    }

    let existed = if skill_dir.exists() {
        fs::remove_dir_all(&skill_dir)
            .map_err(|e| internal_err(format!("failed removing skill '{id}': {e}")))?;
        true
    } else {
        false
    };

    let cfg_path = scope_config_path(paths, params.scope, ws)?;
    set_skill_disabled_in_file(&cfg_path, &id, false)?;
    let _ = refresh_skill_registry(paths, ws, skills_lock)?;
    Ok(AckResult { ok: existed })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_test_timeout_uses_60s_for_stdio_and_10s_for_http() {
        let stdio = McpServerFileEntry {
            transport: "stdio".to_owned(),
            command: Some("uvx".to_owned()),
            args: vec!["mcp-server-fetch".to_owned()],
            env: BTreeMap::new(),
            secret_env: BTreeMap::new(),
            url: None,
            headers: BTreeMap::new(),
            secret_headers: BTreeMap::new(),
            enabled: true,
        };
        assert_eq!(mcp_test_timeout_for(&stdio), Duration::from_secs(60));

        let http = McpServerFileEntry {
            transport: "http".to_owned(),
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            secret_env: BTreeMap::new(),
            url: Some("https://example.com/mcp".to_owned()),
            headers: BTreeMap::new(),
            secret_headers: BTreeMap::new(),
            enabled: true,
        };
        assert_eq!(mcp_test_timeout_for(&http), Duration::from_secs(10));

        let sse = McpServerFileEntry {
            transport: "sse".to_owned(),
            ..http
        };
        assert_eq!(mcp_test_timeout_for(&sse), Duration::from_secs(10));
    }
}
