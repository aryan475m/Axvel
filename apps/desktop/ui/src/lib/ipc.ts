import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  ApprovalDecision,
  ApprovalScope,
  ArtifactCommentDto,
  ArtifactDocumentDto,
  ArtifactStatus,
  ArtifactSummaryDto,
  AutonomyLevel,
  BrowserActionKind,
  BrowserActionResult,
  BrowserCloseResult,
  BrowserConsoleResult,
  BrowserNetworkResult,
  BrowserPageResult,
  BrowserScreenshotResult,
  BrowserSnapshotResult,
  BrowserStatusResult,
  BrowserViewportDto,
  CheckpointSummary,
  ConfigScope,
  ConnectionStatus,
  ContentPart,
  DaemonDoctorResult,
  DaemonTestResult,
  DiscoveredLocalServerDto,
  DownloadStatusDto,
  EmbeddedBrowserEventDto,
  EventEnvelope,
  GitCommitResult,
  GitStageResult,
  GitStatusResult,
  GitWorktreeDto,
  HardwareSnapshot,
  HooksListResult,
  InstalledModelDto,
  LspDiagnosticsResult,
  LspStatusResult,
  McpKeyValueInput,
  McpServerDto,
  McpTestResult,
  McpTransportKind,
  ModelRecommendationDto,
  ModelScanLocalResult,
  OrchestrationRunDto,
  OrchestratorGetResult,
  OrchestratorRunResult,
  PolicyStatusResult,
  ProviderEndpointDto,
  ProviderSyncModelsResult,
  ProviderTestResult,
  RemoteDaemonProfileDto,
  RemoteDaemonProfileUpsert,
  RewindScope,
  RoutingPolicyDto,
  RuntimeDescriptorDto,
  RuntimeStatusResult,
  SessionDiffResult,
  SessionMessageDto,
  SessionMode,
  SessionSummary,
  SideQuestionAskResult,
  SideQuestionMessage,
  SkillDto,
  SkillsReloadResult,
  SlotUtilizationDto,
  TerminalCreateResult,
  TerminalListResult,
  UsageSummaryResult,
  WorkspaceListFilesResult,
  WorkspaceListResult,
  WorkspaceReadFileResult,
  WorkspaceSummaryDto,
  WorkspaceSwitchResult,
  WorktreeCreateResult,
  WorktreeListResult,
} from "./types";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

async function rpcCall<T>(method: string, params?: unknown): Promise<T> {
  if (!isTauriRuntime()) {
    throw new Error("Tauri desktop runtime is not active in this browser view.");
  }
  return invoke<T>("rpc_call", {
    method,
    params: params ?? null,
  });
}

export async function windowMinimize(): Promise<void> {
  if (!isTauriRuntime()) return;
  await getCurrentWindow().minimize();
}

export async function windowToggleMaximize(): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  const win = getCurrentWindow();
  await win.toggleMaximize();
  return win.isMaximized();
}

export async function windowIsMaximized(): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  return getCurrentWindow().isMaximized();
}

export async function windowClose(): Promise<void> {
  if (!isTauriRuntime()) return;
  await getCurrentWindow().close();
}

export async function getDaemonStatus(): Promise<ConnectionStatus> {
  if (!isTauriRuntime()) {
    return {
      connected: false,
      mode: "disconnected",
      target_kind: "local",
      connection_state: "disconnected",
      capabilities: [],
      error: "Running outside Tauri desktop shell (UI preview only).",
    };
  }
  return invoke<ConnectionStatus>("daemon_status");
}

export async function reconnectDaemon(): Promise<ConnectionStatus> {
  if (!isTauriRuntime()) {
    throw new Error("Tauri desktop runtime is not active.");
  }
  return invoke<ConnectionStatus>("daemon_reconnect");
}

export async function listDaemonProfiles(): Promise<RemoteDaemonProfileDto[]> {
  if (!isTauriRuntime()) return [];
  return invoke<RemoteDaemonProfileDto[]>("daemon_profiles_list");
}

export async function upsertDaemonProfile(
  profile: RemoteDaemonProfileUpsert,
): Promise<RemoteDaemonProfileDto> {
  if (!isTauriRuntime()) {
    throw new Error("Tauri desktop runtime is not active.");
  }
  return invoke<RemoteDaemonProfileDto>("daemon_profile_upsert", { profile });
}

export async function deleteDaemonProfile(id: string): Promise<boolean> {
  if (!isTauriRuntime()) {
    throw new Error("Tauri desktop runtime is not active.");
  }
  return invoke<boolean>("daemon_profile_delete", { id });
}

export async function testDaemonConnection(params: {
  url?: string;
  token?: string;
  profileId?: string;
}): Promise<DaemonTestResult> {
  if (!isTauriRuntime()) {
    return {
      ok: false,
      error: "Tauri desktop runtime is not active.",
    };
  }
  return invoke<DaemonTestResult>("daemon_test_connection", {
    url: params.url ?? null,
    token: params.token ?? null,
    profileId: params.profileId ?? null,
  });
}

export async function switchDaemonRemote(profileId: string): Promise<ConnectionStatus> {
  if (!isTauriRuntime()) {
    throw new Error("Tauri desktop runtime is not active.");
  }
  return invoke<ConnectionStatus>("daemon_switch_remote", { profileId });
}

export async function switchDaemonLocal(): Promise<ConnectionStatus> {
  if (!isTauriRuntime()) {
    throw new Error("Tauri desktop runtime is not active.");
  }
  return invoke<ConnectionStatus>("daemon_switch_local");
}

export async function onDaemonChanged(
  onChanged: (status: ConnectionStatus) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<ConnectionStatus>("daemon.changed", (event) => {
    onChanged(event.payload);
  });
}

export async function getDefaultWorkspaceDir(): Promise<string> {
  if (!isTauriRuntime()) {
    return "c:\\work\\Axvel";
  }
  return invoke<string>("default_workspace_dir");
}

export async function getWorkspaceGitBranch(path: string): Promise<string | null> {
  if (!isTauriRuntime() || !path) {
    return null;
  }
  return invoke<string | null>("workspace_git_branch", { path });
}

export async function pickWorkspaceDir(defaultPath?: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  const selected = await open({
    directory: true,
    multiple: false,
    title: "Select Workspace Directory",
    defaultPath,
  });
  if (typeof selected === "string" && selected.length > 0) {
    return selected;
  }
  return null;
}

export async function pickFileRef(defaultPath?: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  const selected = await open({
    directory: false,
    multiple: false,
    title: "Attach File Reference",
    defaultPath,
  });
  if (typeof selected === "string" && selected.length > 0) {
    return selected;
  }
  return null;
}

export async function pickModelFolder(defaultPath?: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  const selected = await open({
    directory: true,
    multiple: false,
    title: "Select Local Models Folder",
    defaultPath,
  });
  if (typeof selected === "string" && selected.length > 0) {
    return selected;
  }
  return null;
}

export async function pickGgufFiles(defaultPath?: string): Promise<string[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  const selected = await open({
    directory: false,
    multiple: true,
    title: "Select GGUF Model File(s)",
    defaultPath,
    filters: [{ name: "GGUF Models", extensions: ["gguf"] }],
  });
  if (Array.isArray(selected)) {
    return selected.filter((p): p is string => typeof p === "string" && p.length > 0);
  }
  return [];
}

export async function pickRuntimeBinary(defaultPath?: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  const selected = await open({
    directory: false,
    multiple: false,
    title: "Select Local Runtime Binary",
    defaultPath,
  });
  if (typeof selected === "string" && selected.length > 0) {
    return selected;
  }
  return null;
}

export function isConnectionError(err: unknown): boolean {
  const msg = (err instanceof Error ? err.message : String(err ?? "")).toLowerCase();
  return (
    msg.includes("not connected") ||
    msg.includes("connection closed") ||
    msg.includes("broken pipe") ||
    msg.includes("ipc event stream closed") ||
    msg.includes("could not reach axveld") ||
    msg.includes("ipc i/o error") ||
    msg.includes("websocket") ||
    msg.includes("reconnecting") ||
    msg.includes("pipe")
  );
}

export async function onConnectionStatusChange(
  onStatus: (status: ConnectionStatus) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<ConnectionStatus>("axvel://connection-status", (event) => {
    onStatus(event.payload);
  });
}

export async function connectEventStream(
  onEvent: (event: EventEnvelope) => void,
): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  const channel = new Channel<EventEnvelope>();
  channel.onmessage = onEvent;
  await invoke("subscribe_events", { onEvent: channel });
}

export async function listSessions(workspace?: string): Promise<SessionSummary[]> {
  const res = await rpcCall<{ sessions: SessionSummary[] }>(
    "session.list",
    workspace ? { workspace } : {},
  );
  return res.sessions;
}

export async function createSession(params: {
  workspace: string;
  mode: SessionMode;
  title?: string;
  profile?: string;
}): Promise<SessionSummary> {
  return rpcCall<SessionSummary>("session.create", params);
}

export async function renameSession(
  sessionId: string,
  title: string,
): Promise<SessionSummary> {
  return rpcCall<SessionSummary>("session.rename", {
    session_id: sessionId,
    title,
  });
}

export async function deleteSession(sessionId: string): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("session.delete", {
    session_id: sessionId,
  });
  return res.ok;
}

export async function pruneEmptySessions(workspace?: string): Promise<number> {
  const res = await rpcCall<{ deleted: number }>(
    "session.prune_empty",
    workspace ? { workspace } : {},
  );
  return res.deleted;
}

export async function updateSession(params: {
  sessionId: string;
  mode?: SessionMode;
  profile?: string;
  clearProfile?: boolean;
}): Promise<SessionSummary> {
  return rpcCall<SessionSummary>("session.update", {
    session_id: params.sessionId,
    mode: params.mode ?? null,
    profile: params.profile ?? null,
    clear_profile: params.clearProfile ?? false,
  });
}

export async function fetchSessionMessages(sessionId: string): Promise<SessionMessageDto[]> {
  const res = await rpcCall<{ messages: SessionMessageDto[] }>("session.messages", {
    session_id: sessionId,
  });
  return res.messages;
}

export async function fetchPolicy(sessionId?: string): Promise<PolicyStatusResult> {
  return rpcCall<PolicyStatusResult>("policy.get", {
    session_id: sessionId ?? null,
  });
}

export async function setPolicy(
  autonomy: AutonomyLevel,
  sessionId?: string,
): Promise<PolicyStatusResult> {
  return rpcCall<PolicyStatusResult>("policy.set", {
    autonomy,
    session_id: sessionId ?? null,
  });
}

export async function submitTurn(
  sessionId: string,
  input: ContentPart[],
): Promise<{ turn_id: string }> {
  return rpcCall<{ turn_id: string }>("turn.submit", {
    session_id: sessionId,
    input,
  });
}

export async function cancelTurn(
  sessionId: string,
  turnId?: string,
): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("turn.cancel", {
    session_id: sessionId,
    turn_id: turnId ?? null,
  });
  return res.ok;
}

export async function respondApproval(params: {
  requestId: string;
  decision: ApprovalDecision;
  scope: ApprovalScope;
  editedArgs?: unknown;
}): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("approval.respond", {
    request_id: params.requestId,
    decision: params.decision,
    scope: params.scope,
    edited_args: params.editedArgs ?? null,
  });
  return res.ok;
}

export async function fetchHardwareSnapshot(): Promise<HardwareSnapshot> {
  return rpcCall<HardwareSnapshot>("hw.snapshot", {});
}

export async function fetchRuntimeList(): Promise<RuntimeDescriptorDto[]> {
  const res = await rpcCall<{ runtimes: RuntimeDescriptorDto[] }>("runtime.list", {});
  return res.runtimes;
}

export async function fetchRuntimeStatus(): Promise<RuntimeStatusResult> {
  return rpcCall<RuntimeStatusResult>("runtime.status", {});
}

export async function fetchInstalledModels(): Promise<InstalledModelDto[]> {
  const res = await rpcCall<{ models: InstalledModelDto[] }>("model.list_installed", {});
  return res.models;
}

export async function scanLocalModels(
  paths: string[] = [],
  includeDefaultDir = true,
): Promise<ModelScanLocalResult> {
  return rpcCall<ModelScanLocalResult>("model.scan_local", {
    paths,
    include_default_dir: includeDefaultDir,
  });
}

export async function fetchModelRecommendations(
  role?: string,
  ctx?: number,
): Promise<ModelRecommendationDto[]> {
  const res = await rpcCall<{ recommendations: ModelRecommendationDto[] }>("model.recommend", {
    role: role ?? null,
    ctx: ctx ?? null,
  });
  return res.recommendations;
}

export async function fetchProviders(): Promise<ProviderEndpointDto[]> {
  const res = await rpcCall<{ providers: ProviderEndpointDto[] }>("provider.list", {});
  return res.providers;
}

export async function fetchSkillsList(workspace?: string): Promise<SkillDto[]> {
  const res = await rpcCall<{ skills: SkillDto[] }>("skills.list", {
    workspace: workspace ?? null,
  });
  return res.skills;
}

export async function upsertSkill(params: {
  id?: string;
  name: string;
  description: string;
  scope: ConfigScope;
  workspace?: string;
  triggers?: string[];
  body: string;
  enabled?: boolean;
}): Promise<SkillDto> {
  return rpcCall<SkillDto>("skills.upsert", {
    id: params.id ?? null,
    name: params.name,
    description: params.description,
    scope: params.scope,
    workspace: params.workspace ?? null,
    triggers: params.triggers ?? [],
    body: params.body,
    enabled: params.enabled ?? true,
  });
}

export async function toggleSkill(params: {
  id: string;
  enabled: boolean;
  scope: ConfigScope;
  workspace?: string;
}): Promise<SkillDto> {
  return rpcCall<SkillDto>("skills.toggle", {
    id: params.id,
    enabled: params.enabled,
    scope: params.scope,
    workspace: params.workspace ?? null,
  });
}

export async function removeSkill(params: {
  id: string;
  scope: ConfigScope;
  workspace?: string;
}): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("skills.remove", {
    id: params.id,
    scope: params.scope,
    workspace: params.workspace ?? null,
  });
  return res.ok;
}

export async function reloadSkills(workspace?: string): Promise<SkillsReloadResult> {
  return rpcCall<SkillsReloadResult>("skills.reload", {
    workspace: workspace ?? null,
  });
}

export async function fetchMcpList(workspace?: string): Promise<McpServerDto[]> {
  const res = await rpcCall<{ servers: McpServerDto[] }>("mcp.list", {
    workspace: workspace ?? null,
  });
  return res.servers;
}

export async function upsertMcpServer(params: {
  name: string;
  scope: ConfigScope;
  workspace?: string;
  transport: McpTransportKind;
  command?: string;
  args?: string[];
  env?: McpKeyValueInput[];
  url?: string;
  headers?: McpKeyValueInput[];
  enabled?: boolean;
}): Promise<McpServerDto> {
  return rpcCall<McpServerDto>("mcp.upsert", {
    name: params.name,
    scope: params.scope,
    workspace: params.workspace ?? null,
    transport: params.transport,
    command: params.command ?? null,
    args: params.args ?? [],
    env: params.env ?? [],
    url: params.url ?? null,
    headers: params.headers ?? [],
    enabled: params.enabled ?? true,
  });
}

export async function removeMcpServer(params: {
  name: string;
  scope?: ConfigScope;
  workspace?: string;
}): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("mcp.remove", {
    name: params.name,
    scope: params.scope ?? null,
    workspace: params.workspace ?? null,
  });
  return res.ok;
}

export async function toggleMcpServer(params: {
  name: string;
  enabled: boolean;
  scope?: ConfigScope;
  workspace?: string;
}): Promise<McpServerDto> {
  return rpcCall<McpServerDto>("mcp.toggle", {
    name: params.name,
    enabled: params.enabled,
    scope: params.scope ?? null,
    workspace: params.workspace ?? null,
  });
}

export async function testMcpServer(server: string, workspace?: string): Promise<McpTestResult> {
  return rpcCall<McpTestResult>("mcp.test", {
    server,
    workspace: workspace ?? null,
  });
}

export async function reloadMcpServers(
  server?: string,
  workspace?: string,
): Promise<McpServerDto[]> {
  const res = await rpcCall<{ servers: McpServerDto[] }>("mcp.reload", {
    server: server ?? null,
    workspace: workspace ?? null,
  });
  return res.servers;
}

export async function restartMcpServer(server: string): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("mcp.restart", { server });
  return res.ok;
}

export async function fetchDoctor(): Promise<DaemonDoctorResult> {
  return rpcCall<DaemonDoctorResult>("daemon.doctor", {});
}

export async function fetchCheckpoints(sessionId: string): Promise<CheckpointSummary[]> {
  const res = await rpcCall<{ checkpoints: CheckpointSummary[] }>("checkpoint.list", {
    session_id: sessionId,
  });
  return res.checkpoints;
}

export async function createCheckpoint(sessionId: string): Promise<CheckpointSummary> {
  return rpcCall<CheckpointSummary>("checkpoint.create", {
    session_id: sessionId,
  });
}

export async function fetchCheckpointDiff(params: {
  sessionId: string;
  checkpointId?: string;
  against?: string;
}): Promise<SessionDiffResult> {
  return rpcCall<SessionDiffResult>("checkpoint.diff", {
    session_id: params.sessionId,
    checkpoint_id: params.checkpointId ?? null,
    against: params.against ?? null,
  });
}

export async function rewindTurn(params: {
  sessionId: string;
  checkpointId: string;
  scope: RewindScope;
}): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("turn.rewind", {
    session_id: params.sessionId,
    checkpoint_id: params.checkpointId,
    scope: params.scope,
  });
  return res.ok;
}

export async function startRuntime(params: {
  id: string;
  modelPath: string;
  binaryPath?: string;
  modelId?: string;
  ctxSize?: number;
  profile?: string;
}): Promise<RuntimeStatusResult> {
  return rpcCall<RuntimeStatusResult>("runtime.start", {
    id: params.id,
    model_path: params.modelPath,
    binary_path: params.binaryPath ?? null,
    model_id: params.modelId ?? null,
    ctx_size: params.ctxSize ?? null,
    profile: params.profile ?? null,
  });
}

export async function stopRuntime(): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("runtime.stop", {});
  return res.ok;
}

export async function restartRuntime(): Promise<RuntimeStatusResult> {
  return rpcCall<RuntimeStatusResult>("runtime.restart", {});
}

export async function fetchRuntimeLogs(): Promise<string[]> {
  const res = await rpcCall<{ lines: string[] }>("runtime.logs", {});
  return res.lines;
}

export async function startModelDownload(params: {
  repo: string;
  file: string;
  id?: string;
  url?: string;
  sha256?: string;
  quant?: string;
  format?: string;
}): Promise<{ download_id: string; dest_path: string; status: string }> {
  return rpcCall<{ download_id: string; dest_path: string; status: string }>("model.download", {
    repo: params.repo,
    file: params.file,
    id: params.id ?? null,
    url: params.url ?? null,
    sha256: params.sha256 ?? null,
    quant: params.quant ?? null,
    format: params.format ?? null,
  });
}

export async function cancelModelDownload(downloadId: string): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("model.cancel_download", {
    download_id: downloadId,
  });
  return res.ok;
}

export async function fetchModelDownloads(): Promise<DownloadStatusDto[]> {
  const res = await rpcCall<{ downloads: DownloadStatusDto[] }>("model.downloads", {});
  return res.downloads;
}

export async function upsertProvider(params: {
  id: string;
  kind: string;
  baseUrl?: string;
  apiKey?: string;
  isLocal: boolean;
  defaultModel?: string;
  models: string[];
  autoSync?: boolean;
}): Promise<ProviderEndpointDto> {
  return rpcCall<ProviderEndpointDto>("provider.upsert", {
    id: params.id,
    kind: params.kind,
    base_url: params.baseUrl ?? null,
    api_key: params.apiKey ?? null,
    is_local: params.isLocal,
    default_model: params.defaultModel ?? null,
    models: params.models,
    auto_sync: params.autoSync ?? true,
  });
}

export async function syncProviderModels(id: string): Promise<ProviderSyncModelsResult> {
  return rpcCall<ProviderSyncModelsResult>("provider.sync_models", { id });
}

export async function discoverLocalProviders(): Promise<DiscoveredLocalServerDto[]> {
  const res = await rpcCall<{ servers: DiscoveredLocalServerDto[] }>(
    "provider.discover_local",
    {},
  );
  return res.servers;
}

export async function removeProvider(id: string): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("provider.remove", { id });
  return res.ok;
}

export async function testProvider(id: string): Promise<ProviderTestResult> {
  return rpcCall<ProviderTestResult>("provider.test", { id });
}

export async function fetchProviderRouting(): Promise<RoutingPolicyDto> {
  const res = await rpcCall<{ policy: RoutingPolicyDto }>("provider.get_routing", {});
  return res.policy;
}

export async function setProviderRouting(policy: RoutingPolicyDto): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("provider.set_routing", { policy });
  return res.ok;
}

export async function fetchGitStatus(workspace: string): Promise<GitStatusResult> {
  return rpcCall<GitStatusResult>("git.status", { workspace });
}

export async function fetchGitWorktrees(workspace: string): Promise<GitWorktreeDto[]> {
  const res = await rpcCall<{ worktrees: GitWorktreeDto[] }>("git.worktree.list", { workspace });
  return res.worktrees;
}

export async function createGitWorktree(params: {
  workspace: string;
  branch: string;
  baseRef?: string;
  sessionId?: string;
}): Promise<{ worktree: GitWorktreeDto; session?: SessionSummary | null }> {
  return rpcCall<{ worktree: GitWorktreeDto; session?: SessionSummary | null }>(
    "git.worktree.create",
    {
      workspace: params.workspace,
      branch: params.branch,
      base_ref: params.baseRef ?? null,
      session_id: params.sessionId ?? null,
    },
  );
}

export async function attachGitWorktree(
  sessionId: string,
  worktreePath: string,
): Promise<SessionSummary> {
  return rpcCall<SessionSummary>("git.worktree.attach", {
    session_id: sessionId,
    worktree_path: worktreePath,
  });
}

export async function removeGitWorktree(
  workspace: string,
  worktreePath: string,
  force = false,
  deleteBranch = false,
): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("git.worktree.remove", {
    workspace,
    worktree_path: worktreePath,
    force,
    delete_branch: deleteBranch,
  });
  return res.ok;
}

export async function fetchGitDiff(workspace: string): Promise<SessionDiffResult> {
  return rpcCall<SessionDiffResult>("git.diff", { workspace });
}

export async function stageGitFiles(params: {
  workspace: string;
  paths?: string[];
  unstage?: boolean;
  all?: boolean;
}): Promise<GitStageResult> {
  return rpcCall<GitStageResult>("git.stage", {
    workspace: params.workspace,
    paths: params.paths ?? [],
    unstage: params.unstage ?? false,
    all: params.all ?? false,
  });
}

export async function revertGitFiles(params: {
  workspace: string;
  paths: string[];
}): Promise<GitStageResult> {
  return rpcCall<GitStageResult>("git.revert", {
    workspace: params.workspace,
    paths: params.paths,
  });
}

export async function commitGitChanges(params: {
  workspace: string;
  message: string;
  stageAll?: boolean;
}): Promise<GitCommitResult> {
  return rpcCall<GitCommitResult>("git.commit", {
    workspace: params.workspace,
    message: params.message,
    stage_all: params.stageAll ?? false,
  });
}

export async function listWorkspaceFiles(params: {
  workspace: string;
  query?: string;
  limit?: number;
}): Promise<WorkspaceListFilesResult> {
  return rpcCall<WorkspaceListFilesResult>("workspace.list_files", {
    workspace: params.workspace,
    query: params.query ?? null,
    limit: params.limit ?? null,
  });
}

export async function readWorkspaceFile(params: {
  workspace: string;
  path: string;
  startLine?: number;
  endLine?: number;
}): Promise<WorkspaceReadFileResult> {
  return rpcCall<WorkspaceReadFileResult>("workspace.read_file", {
    workspace: params.workspace,
    path: params.path,
    start_line: params.startLine ?? null,
    end_line: params.endLine ?? null,
  });
}

export async function askSideQuestion(params: {
  prompt: string;
  history?: SideQuestionMessage[];
  profile?: string | null;
  workspace?: string | null;
}): Promise<SideQuestionAskResult> {
  return rpcCall<SideQuestionAskResult>("side_question.ask", {
    prompt: params.prompt,
    history: params.history ?? [],
    profile: params.profile ?? null,
    workspace: params.workspace ?? null,
  });
}

const textEncoder = new TextEncoder();

export function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  const chunkSize = 0x8000;
  for (let i = 0; i < bytes.length; i += chunkSize) {
    const slice = bytes.subarray(i, i + chunkSize);
    binary += String.fromCharCode(...slice);
  }
  return btoa(binary);
}

export function utf8ToBase64(text: string): string {
  return bytesToBase64(textEncoder.encode(text));
}

export function base64ToBytes(b64: string): Uint8Array {
  if (!b64) return new Uint8Array(0);
  const binary = atob(b64);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
}

export async function createTerminal(params: {
  workspace: string;
  cwd?: string;
  shell?: string;
  cols: number;
  rows: number;
}): Promise<TerminalCreateResult> {
  return rpcCall<TerminalCreateResult>("terminal.create", {
    workspace: params.workspace,
    cwd: params.cwd ?? null,
    shell: params.shell ?? null,
    cols: params.cols,
    rows: params.rows,
  });
}

export async function listTerminals(): Promise<TerminalListResult> {
  return rpcCall<TerminalListResult>("terminal.list", {});
}

export async function writeTerminal(id: string, dataB64: string): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("terminal.write", {
    id,
    data_b64: dataB64,
  });
  return res.ok;
}

export async function resizeTerminal(id: string, cols: number, rows: number): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("terminal.resize", {
    id,
    cols,
    rows,
  });
  return res.ok;
}

export async function fetchTerminalHistory(id: string): Promise<string> {
  const res = await rpcCall<{ id: string; data_b64: string }>("terminal.history", { id });
  return res.data_b64;
}

export async function closeTerminal(id: string): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("terminal.close", { id });
  return res.ok;
}

export async function fetchLspStatus(workspace?: string): Promise<LspStatusResult> {
  return rpcCall<LspStatusResult>("lsp.status", {
    workspace: workspace ?? null,
  });
}

export async function fetchLspDiagnostics(
  workspace: string,
  path?: string,
): Promise<LspDiagnosticsResult> {
  return rpcCall<LspDiagnosticsResult>("lsp.diagnostics", {
    workspace,
    path: path ?? null,
  });
}

export async function fetchHooksList(workspace?: string): Promise<HooksListResult> {
  return rpcCall<HooksListResult>("hooks.list", {
    workspace: workspace ?? null,
  });
}

export async function fetchUsageSummary(params?: {
  sessionId?: string | null;
  days?: number;
}): Promise<UsageSummaryResult> {
  return rpcCall<UsageSummaryResult>("usage.summary", {
    session_id: params?.sessionId ?? null,
    days: params?.days ?? null,
  });
}

export async function startOrchestration(params: {
  sessionId: string;
  workspace: string;
  goal: string;
  autoApprovePlan?: boolean;
  maxLocalSlots?: number;
  maxCloudSlots?: number;
}): Promise<OrchestratorRunResult> {
  return rpcCall<OrchestratorRunResult>("orchestrator.start", {
    session_id: params.sessionId,
    workspace: params.workspace,
    goal: params.goal,
    auto_approve_plan: params.autoApprovePlan ?? false,
    max_local_slots: params.maxLocalSlots ?? null,
    max_cloud_slots: params.maxCloudSlots ?? null,
  });
}

export async function listOrchestrations(
  sessionId?: string | null,
): Promise<{ runs: OrchestrationRunDto[]; slots: SlotUtilizationDto }> {
  return rpcCall<{ runs: OrchestrationRunDto[]; slots: SlotUtilizationDto }>(
    "orchestrator.list",
    {
      session_id: sessionId ?? null,
    },
  );
}

export async function getOrchestration(runId: string): Promise<OrchestratorGetResult> {
  return rpcCall<OrchestratorGetResult>("orchestrator.get", { run_id: runId });
}

export async function approveOrchestrationPlan(runId: string): Promise<OrchestratorRunResult> {
  return rpcCall<OrchestratorRunResult>("orchestrator.approve_plan", { run_id: runId });
}

export async function requestOrchestrationPlanChanges(
  runId: string,
  feedback: string,
): Promise<OrchestratorRunResult> {
  return rpcCall<OrchestratorRunResult>("orchestrator.request_plan_changes", {
    run_id: runId,
    feedback,
  });
}

export async function retryOrchestrationNode(
  runId: string,
  nodeId: string,
): Promise<OrchestratorRunResult> {
  return rpcCall<OrchestratorRunResult>("orchestrator.retry_node", {
    run_id: runId,
    node_id: nodeId,
  });
}

export async function cancelOrchestration(runId: string): Promise<{
  ok: boolean;
  run: OrchestrationRunDto;
  slots: SlotUtilizationDto;
}> {
  return rpcCall<{
    ok: boolean;
    run: OrchestrationRunDto;
    slots: SlotUtilizationDto;
  }>("orchestrator.cancel", { run_id: runId });
}

export async function listArtifacts(params?: {
  sessionId?: string | null;
  runId?: string | null;
}): Promise<ArtifactSummaryDto[]> {
  const res = await rpcCall<{ artifacts: ArtifactSummaryDto[] }>("artifacts.list", {
    session_id: params?.sessionId ?? null,
    run_id: params?.runId ?? null,
  });
  return res.artifacts;
}

export async function getArtifact(
  artifactId: string,
  version?: number | null,
): Promise<ArtifactDocumentDto> {
  const res = await rpcCall<{ artifact: ArtifactDocumentDto }>("artifacts.get", {
    artifact_id: artifactId,
    version: version ?? null,
  });
  return res.artifact;
}

export async function commentArtifact(params: {
  artifactId: string;
  version?: number | null;
  lineStart?: number | null;
  lineEnd?: number | null;
  section?: string | null;
  author?: string | null;
  body: string;
}): Promise<ArtifactCommentDto> {
  const res = await rpcCall<{ comment: ArtifactCommentDto }>("artifacts.comment", {
    artifact_id: params.artifactId,
    version: params.version ?? null,
    line_start: params.lineStart ?? null,
    line_end: params.lineEnd ?? null,
    section: params.section ?? null,
    author: params.author ?? "user",
    body: params.body,
  });
  return res.comment;
}

export async function resolveArtifactComment(
  commentId: string,
  resolved = true,
): Promise<ArtifactCommentDto> {
  const res = await rpcCall<{ comment: ArtifactCommentDto }>("artifacts.resolve_comment", {
    comment_id: commentId,
    resolved,
  });
  return res.comment;
}

export async function setArtifactStatus(
  artifactId: string,
  status: ArtifactStatus,
): Promise<ArtifactSummaryDto> {
  const res = await rpcCall<{ artifact: ArtifactSummaryDto }>("artifacts.set_status", {
    artifact_id: artifactId,
    status,
  });
  return res.artifact;
}

export async function browserOpen(params: {
  sessionId: string;
  url?: string;
  viewport?: BrowserViewportDto;
  userInitiated?: boolean;
}): Promise<BrowserPageResult> {
  return rpcCall<BrowserPageResult>("browser.open", {
    session_id: params.sessionId,
    url: params.url ?? null,
    viewport: params.viewport ?? null,
    user_initiated: Boolean(params.userInitiated),
  });
}

export async function browserNavigate(params: {
  sessionId: string;
  url: string;
  userInitiated?: boolean;
}): Promise<BrowserPageResult> {
  return rpcCall<BrowserPageResult>("browser.navigate", {
    session_id: params.sessionId,
    url: params.url,
    user_initiated: Boolean(params.userInitiated),
  });
}

export async function browserAction(params: {
  sessionId: string;
  action: BrowserActionKind;
  selector?: string;
  text?: string;
  submit?: boolean;
  script?: string;
}): Promise<BrowserActionResult> {
  return rpcCall<BrowserActionResult>("browser.action", {
    session_id: params.sessionId,
    action: params.action,
    selector: params.selector ?? null,
    text: params.text ?? null,
    submit: params.submit ?? null,
    script: params.script ?? null,
  });
}

export async function browserSnapshot(sessionId: string): Promise<BrowserSnapshotResult> {
  return rpcCall<BrowserSnapshotResult>("browser.snapshot", {
    session_id: sessionId,
  });
}

export async function browserScreenshot(
  sessionId: string,
  fullPage?: boolean,
): Promise<BrowserScreenshotResult> {
  return rpcCall<BrowserScreenshotResult>("browser.screenshot", {
    session_id: sessionId,
    full_page: fullPage ?? null,
  });
}

export async function browserConsole(
  sessionId: string,
  limit?: number,
): Promise<BrowserConsoleResult> {
  return rpcCall<BrowserConsoleResult>("browser.console", {
    session_id: sessionId,
    limit: limit ?? null,
  });
}

export async function browserNetwork(
  sessionId: string,
  opts?: { errorsOnly?: boolean; limit?: number },
): Promise<BrowserNetworkResult> {
  return rpcCall<BrowserNetworkResult>("browser.network", {
    session_id: sessionId,
    errors_only: opts?.errorsOnly ?? null,
    limit: opts?.limit ?? null,
  });
}

export async function browserStatus(sessionId: string): Promise<BrowserStatusResult> {
  return rpcCall<BrowserStatusResult>("browser.status", {
    session_id: sessionId,
  });
}

export async function browserClose(sessionId: string): Promise<BrowserCloseResult> {
  return rpcCall<BrowserCloseResult>("browser.close", {
    session_id: sessionId,
  });
}

export async function embeddedBrowserOpen(params: {
  url: string;
  x: number;
  y: number;
  width: number;
  height: number;
}): Promise<EmbeddedBrowserEventDto | null> {
  if (!isTauriRuntime()) return null;
  return invoke<EmbeddedBrowserEventDto>("embedded_browser_open", params);
}

export async function embeddedBrowserSetBounds(params: {
  x: number;
  y: number;
  width: number;
  height: number;
}): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke("embedded_browser_set_bounds", params);
}

export async function embeddedBrowserSetVisible(visible: boolean): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke("embedded_browser_set_visible", { visible });
}

export async function embeddedBrowserNav(
  action: "back" | "forward" | "reload",
): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke("embedded_browser_nav", { action });
}

export async function embeddedBrowserClose(): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke("embedded_browser_close");
}

export async function onEmbeddedBrowserState(
  handler: (event: EmbeddedBrowserEventDto) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<EmbeddedBrowserEventDto>("axvel://embedded-browser-state", (event) => {
    handler(event.payload);
  });
}

export async function listWorkspaces(): Promise<WorkspaceListResult> {
  return rpcCall<WorkspaceListResult>("workspace.list", {});
}

export async function openWorkspace(params: {
  path: string;
  name?: string;
  pinned?: boolean;
}): Promise<WorkspaceSwitchResult> {
  return rpcCall<WorkspaceSwitchResult>("workspace.open", {
    path: params.path,
    name: params.name ?? null,
    pinned: params.pinned ?? null,
  });
}

export async function switchWorkspace(params: {
  workspaceId?: string;
  path?: string;
}): Promise<WorkspaceSwitchResult> {
  return rpcCall<WorkspaceSwitchResult>("workspace.switch", {
    workspace_id: params.workspaceId ?? null,
    path: params.path ?? null,
  });
}

export async function removeWorkspace(params: {
  workspaceId?: string;
  path?: string;
}): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("workspace.remove", {
    workspace_id: params.workspaceId ?? null,
    path: params.path ?? null,
  });
  return res.ok;
}

export async function pinWorkspace(params: {
  workspaceId?: string;
  path?: string;
  pinned: boolean;
}): Promise<WorkspaceSummaryDto> {
  return rpcCall<WorkspaceSummaryDto>("workspace.pin", {
    workspace_id: params.workspaceId ?? null,
    path: params.path ?? null,
    pinned: params.pinned,
  });
}

export async function listWorktrees(workspace?: string): Promise<WorktreeListResult> {
  return rpcCall<WorktreeListResult>("worktree.list", {
    workspace: workspace ?? null,
  });
}

export async function createWorktree(params: {
  workspace?: string;
  branch: string;
  baseRef?: string;
  switchNow?: boolean;
}): Promise<WorktreeCreateResult> {
  return rpcCall<WorktreeCreateResult>("worktree.create", {
    workspace: params.workspace ?? null,
    branch: params.branch,
    base_ref: params.baseRef ?? null,
    switch: params.switchNow ?? true,
  });
}

export async function removeWorktree(params: {
  workspace?: string;
  path: string;
  force?: boolean;
  deleteBranch?: boolean;
}): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("worktree.remove", {
    workspace: params.workspace ?? null,
    path: params.path,
    force: params.force ?? false,
    delete_branch: params.deleteBranch ?? false,
  });
  return res.ok;
}
