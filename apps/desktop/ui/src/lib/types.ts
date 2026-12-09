export type SessionMode = "auto" | "plan" | "direct" | "orchestrate";
export type AutonomyLevel = "ask" | "auto_edit" | "turbo";
export type RewindScope = "code" | "chat" | "both";

export interface SessionSummary {
  id: string;
  workspace_id: string;
  workspace_root: string;
  title: string;
  mode: SessionMode;
  profile?: string | null;
  status: string;
  created_at: string;
  updated_at: string;
}

export type ContentPart =
  | { type: "text"; text: string }
  | { type: "file_ref"; path: string }
  | { type: "image_blob"; blob: string; mime: string };

export type ApprovalDecision = "allow" | "deny";
export type ApprovalScope = "once" | "session" | "project";
export type RiskLevel = "low" | "medium" | "high";

export type EventTopic =
  | "turn.started"
  | "turn.completed"
  | "turn.failed"
  | "message.delta"
  | "reasoning.delta"
  | "tool.started"
  | "tool.finished"
  | "approval.requested"
  | "context.usage"
  | "compaction.completed"
  | "checkpoint.created"
  | "artifact.created"
  | "artifact.updated"
  | "task.updated"
  | "orchestrator.run_updated"
  | "orchestrator.node_updated"
  | "hw.telemetry"
  | "download.progress"
  | "runtime.state"
  | "runtime.log"
  | "diagnostics.updated"
  | "terminal.output"
  | "terminal.exit"
  | "session.updated"
  | "browser.updated"
  | "browser.console_entry"
  | "browser.network_entry"
  | "workspace.changed";

export interface EventEnvelope {
  seq: number;
  ts: string;
  session_id?: string | null;
  topic: EventTopic;
  data: unknown;
}

export interface MessageDeltaData {
  text: string;
}

export interface ToolStartedData {
  call_id: string;
  name: string;
  args: unknown;
}

export interface ToolFinishedData {
  call_id: string;
  ok: boolean;
  summary: string;
  blob?: string | null;
  lsp_errors?: number | null;
  lsp_warnings?: number | null;
  hooks_ran?: string[];
}

export interface ApprovalRequestedData {
  request_id: string;
  tool: string;
  args: unknown;
  reason: string;
  risk: RiskLevel;
}

export interface ContextUsageData {
  prefix: number;
  compaction: number;
  tail: number;
  limit: number;
  cache_hit_ratio: number;
}

export interface TurnStartedData {
  turn_id: string;
  idx: number;
}

export interface TurnCompletedData {
  turn_id: string;
  status: string;
  usage?: unknown;
}

export interface TurnUsageDto {
  prompt_tokens: number;
  input_tokens: number;
  completion_tokens: number;
  output_tokens: number;
  cached_tokens: number;
  total_tokens: number;
  model?: string | null;
  provider_id?: string | null;
}

export interface UsageTotalsDto {
  input_tokens: number;
  output_tokens: number;
  cached_tokens: number;
  total_tokens: number;
  cache_hit_pct: number;
  turn_count: number;
}

export interface TurnUsageItemDto {
  turn_id: string;
  idx: number;
  status: string;
  input_tokens: number;
  output_tokens: number;
  cached_tokens: number;
  total_tokens: number;
  model?: string | null;
  provider_id?: string | null;
  started_at: string;
  ended_at?: string | null;
}

export interface SessionUsageSummaryDto {
  session_id: string;
  totals: UsageTotalsDto;
  turns: TurnUsageItemDto[];
}

export interface ModelUsageBreakdownDto {
  model: string;
  provider_id: string;
  input_tokens: number;
  output_tokens: number;
  cached_tokens: number;
  total_tokens: number;
  cache_hit_pct: number;
  turns: number;
}

export interface UsageSummaryResult {
  session?: SessionUsageSummaryDto | null;
  today: UsageTotalsDto;
  last_7_days: UsageTotalsDto;
  all_time: UsageTotalsDto;
  days: number;
  by_model: ModelUsageBreakdownDto[];
}

export interface ModelOption {
  spec: string;
  label: string;
  providerId: string;
  isLocal: boolean;
  providerKind: string;
}

export interface TurnFailedData {
  turn_id: string;
  error: string;
  cancelled: boolean;
}

export interface RuntimeStateData {
  runtime_id: string;
  state: string;
  detail?: string | null;
}

export interface RuntimeLogData {
  runtime_id: string;
  line: string;
}

export type IsolationLevel =
  | "job_object"
  | "process_group"
  | "sandboxed"
  | "unsandboxed";

export interface TerminalOutputData {
  id: string;
  data_b64: string;
}

export interface TerminalExitData {
  id: string;
  exit_code?: number | null;
}

export interface SessionUpdatedData {
  session_id: string;
  title: string;
  updated_at: string;
}

export type DiagnosticSeverity = "error" | "warning" | "info" | "hint";

export interface DiagnosticItem {
  file: string;
  line: number;
  col: number;
  severity: DiagnosticSeverity;
  code?: string | null;
  source?: string | null;
  message: string;
}

export interface DiagnosticsUpdatedData {
  workspace: string;
  path?: string | null;
  call_id?: string | null;
  diagnostics: DiagnosticItem[];
  total_errors: number;
  total_warnings: number;
}

export interface LspServerStatusDto {
  language_id: string;
  command: string;
  workspace?: string | null;
  state: string;
  installed: boolean;
  resolved_path?: string | null;
  error_count: number;
  warning_count: number;
  last_error?: string | null;
}

export interface LspStatusResult {
  servers: LspServerStatusDto[];
  total_errors: number;
  total_warnings: number;
}

export interface LspDiagnosticsResult {
  workspace: string;
  diagnostics: DiagnosticItem[];
  total_errors: number;
  total_warnings: number;
}

export interface HookExecutionStatusDto {
  last_run_at: string;
  decision: string;
  duration_ms: number;
  reason?: string | null;
}

export interface HookEntryDto {
  event: string;
  name: string;
  command: string[];
  matcher?: string | null;
  timeout_ms: number;
  fail_mode: string;
  source: string;
  last_execution?: HookExecutionStatusDto | null;
}

export interface HooksListResult {
  hooks: HookEntryDto[];
}

export interface TerminalSessionDto {
  id: string;
  shell: string;
  cwd: string;
  pid?: number | null;
  cols: number;
  rows: number;
  isolation: IsolationLevel;
  running: boolean;
  exit_code?: number | null;
  created_at: string;
  exited_at?: string | null;
}

export interface TerminalCreateResult {
  id: string;
  shell: string;
  cwd: string;
  pid?: number | null;
  isolation: IsolationLevel;
}

export interface TerminalListResult {
  terminals: TerminalSessionDto[];
  default_isolation: IsolationLevel;
}

export interface DownloadProgressData {
  download_id: string;
  repo: string;
  file: string;
  status: string;
  bytes: number;
  total?: number | null;
  rate: number;
  error?: string | null;
}

export interface TaskUpdatedData {
  task_id: string;
  role: string;
  phase: string;
  status: string;
  title: string;
}

export interface CheckpointCreatedData {
  checkpoint_id: string;
  turn_id?: string | null;
  msg_seq: number;
  kind: string;
}

export type ComputeBackend =
  | "cuda"
  | "ovms"
  | "sycl"
  | "metal"
  | "rocm"
  | "vulkan"
  | "cpu";

export type GpuVendor = "nvidia" | "amd" | "intel" | "apple" | "other";

export interface CpuInfo {
  brand: string;
  physical_cores?: number | null;
  logical_cores: number;
  simd: {
    avx2: boolean;
    avx512f: boolean;
    amx: boolean;
    neon: boolean;
  };
}

export interface MemoryInfo {
  total_bytes: number;
  available_bytes: number;
}

export interface GpuInfo {
  index: number;
  name: string;
  vendor: GpuVendor;
  pci_vendor_id?: number | null;
  pci_device_id?: number | null;
  vram_total_bytes: number;
  shared_memory_bytes: number;
  compute_capability?: string | null;
  driver_version?: string | null;
  rocm_available: boolean;
  integrated: boolean;
}

export interface NpuInfo {
  name: string;
  vendor: GpuVendor;
  device_path?: string | null;
}

export interface HardwareSnapshot {
  captured_at: string;
  os: string;
  arch: string;
  cpu: CpuInfo;
  memory: MemoryInfo;
  gpus: GpuInfo[];
  npus: NpuInfo[];
  recommended_backend: ComputeBackend;
}

export interface GpuTelemetry {
  index: number;
  name: string;
  vram_used_bytes: number;
  vram_total_bytes: number;
  utilization_pct?: number | null;
  temperature_c?: number | null;
}

export interface HardwareTelemetry {
  ts: string;
  cpu_utilization_pct: number;
  ram_used_bytes: number;
  ram_total_bytes: number;
  gpus: GpuTelemetry[];
}

export interface RuntimeDescriptorDto {
  id: string;
  kind: string;
  binary_name: string;
  description: string;
  supported_backends: string[];
}

export interface RuntimeStatusResult {
  state: string;
  base_url?: string | null;
  detail?: string | null;
  port?: number | null;
  effective_kv_profile?: string | null;
  active_runtime_id?: string | null;
  active_model_id?: string | null;
  active_model_path?: string | null;
}

export interface InstalledModelDto {
  id: string;
  repo: string;
  file: string;
  path: string;
  sha256: string;
  bytes: number;
  format: string;
  quant?: string | null;
  name?: string | null;
  architecture?: string | null;
  context_length?: number | null;
  fit_verdict?: string | null;
  total_required_bytes?: number | null;
  budget_bytes?: number | null;
  utilization?: number | null;
}

export interface ModelScanLocalResult {
  scanned: InstalledModelDto[];
  models: InstalledModelDto[];
  scanned_paths: string[];
}

export interface ModelRecommendationDto {
  id: string;
  repo: string;
  file: string;
  role: string;
  quant: string;
  quality_tier: number;
  verdict: string;
  total_required_bytes: number;
  budget_bytes: number;
  headroom_bytes: number;
  utilization: number;
}

export interface ProviderEndpointDto {
  id: string;
  kind: string;
  base_url?: string | null;
  is_local: boolean;
  default_model?: string | null;
  models: string[];
  healthy: boolean;
  ewma_latency_ms?: number | null;
  has_api_key?: boolean;
  last_error?: string | null;
}

export interface ProviderSyncModelsResult {
  provider: ProviderEndpointDto;
  discovered: number;
  latency_ms?: number | null;
}

export interface DiscoveredLocalServerDto {
  id: string;
  label: string;
  kind: string;
  base_url: string;
  models: string[];
  latency_ms: number;
  already_connected: boolean;
}

export interface ProviderTestResult {
  ok: boolean;
  latency_ms?: number | null;
  models: string[];
  message: string;
}

export type RoutingPolicyDto =
  | "prefer_local"
  | "lowest_latency"
  | { role_map: Record<string, string> }
  | { explicit: string };

export interface PolicyStatusResult {
  autonomy: AutonomyLevel;
  rules_count: number;
}

export interface CheckpointSummary {
  id: string;
  session_id: string;
  turn_id?: string | null;
  git_oid?: string | null;
  msg_seq: number;
  kind: string;
  created_at: string;
}

export interface DiffLineDto {
  kind: "context" | "add" | "del";
  old_line?: number | null;
  new_line?: number | null;
  text: string;
}

export interface DiffHunkDto {
  header: string;
  old_start: number;
  old_lines: number;
  new_start: number;
  new_lines: number;
  lines: DiffLineDto[];
}

export interface FileDiffDto {
  path: string;
  status: "modified" | "added" | "deleted";
  added: number;
  removed: number;
  hunks: DiffHunkDto[];
  staged?: boolean;
  unstaged?: boolean;
  git_status?: string | null;
}

export interface SessionDiffResult {
  files: FileDiffDto[];
  total_added: number;
  total_removed: number;
}

export interface GitStageResult {
  ok: boolean;
  status: GitStatusResult;
}

export interface GitCommitResult {
  commit_oid: string;
  summary: string;
  status: GitStatusResult;
}

export interface WorkspaceFileEntry {
  path: string;
  size_bytes: number;
  extension?: string | null;
}

export interface WorkspaceListFilesResult {
  files: WorkspaceFileEntry[];
  truncated: boolean;
}

export interface WorkspaceReadFileResult {
  path: string;
  content: string;
  total_lines: number;
  size_bytes: number;
  truncated: boolean;
  binary: boolean;
  language?: string | null;
}

export interface SideQuestionMessage {
  role: "user" | "assistant";
  content: string;
}

export interface SideQuestionAskResult {
  answer: string;
  reasoning?: string | null;
  model: string;
  provider_id: string;
  usage?: unknown;
}

export interface SideQuestionEntry {
  id: string;
  role: "user" | "assistant" | "error";
  content: string;
  reasoning?: string | null;
  model?: string;
  ts: string;
}

export interface DownloadStatusDto {
  download_id: string;
  repo: string;
  file: string;
  dest_path: string;
  bytes_done: number;
  total_bytes?: number | null;
  rate: number;
  status: string;
  error?: string | null;
}

export interface GitStatusResult {
  is_repo: boolean;
  repo_root?: string | null;
  branch?: string | null;
  is_detached: boolean;
  is_worktree: boolean;
  dirty: boolean;
  staged_count: number;
  modified_count: number;
  untracked_count: number;
  ahead: number;
  behind: number;
  branches: string[];
}

export interface GitWorktreeDto {
  path: string;
  head?: string | null;
  branch?: string | null;
  is_main: boolean;
  is_bare: boolean;
  prunable: boolean;
}

export interface SessionMessageDto {
  seq: number;
  role: string;
  content: {
    role?: string;
    parts?: Array<{
      type?: string;
      text?: string;
      id?: string;
      name?: string;
      arguments?: unknown;
      content?: string;
      is_error?: boolean;
    }>;
  };
  turn_id?: string | null;
}

export type ConfigScope = "global" | "workspace";
export type McpTransportKind = "stdio" | "http" | "sse";
export type McpServerState = "connected" | "disconnected" | "error";

export interface McpKeyValueDto {
  key: string;
  value?: string | null;
  is_secret: boolean;
  has_secret: boolean;
}

export interface McpKeyValueInput {
  key: string;
  value?: string | null;
  is_secret: boolean;
}

export interface McpToolSummaryDto {
  name: string;
  description: string;
  input_schema: unknown;
  schema_summary?: string | null;
}

export interface McpServerDto {
  name: string;
  scope: ConfigScope;
  transport: McpTransportKind;
  transport_kind: string;
  command?: string | null;
  args: string[];
  env: McpKeyValueDto[];
  url?: string | null;
  headers: McpKeyValueDto[];
  enabled: boolean;
  status: McpServerState;
  connected: boolean;
  schema_version: number;
  tool_count: number;
  tools: McpToolSummaryDto[];
  last_error?: string | null;
}

export interface McpTestResult {
  server: McpServerDto;
  ok: boolean;
  latency_ms: number;
  error?: string | null;
}

export interface SkillDto {
  id: string;
  name: string;
  description: string;
  trigger: string;
  scope: ConfigScope;
  path: string;
  source_path: string;
  enabled: boolean;
  triggers: string[];
  body: string;
  preview: string;
}

export type SkillPointerDto = SkillDto;

export interface SkillsReloadResult {
  added: string[];
  updated: string[];
  removed: string[];
  skills: SkillDto[];
}

export interface DoctorCheck {
  name: string;
  ok: boolean;
  message: string;
}

export interface DaemonDoctorResult {
  healthy: boolean;
  checks: DoctorCheck[];
}

export interface ConnectionStatus {
  connected: boolean;
  mode: "attached" | "spawned" | "embedded" | "remote" | "disconnected";
  target_kind: "local" | "remote";
  connection_state: "connected" | "reconnecting" | "disconnected" | "auth_failed";
  profile_id?: string | null;
  profile_name?: string | null;
  url?: string | null;
  endpoint?: string | null;
  daemon_version?: string | null;
  host_os?: string | null;
  latency_ms?: number | null;
  capabilities: string[];
  error?: string | null;
}

export interface RemoteDaemonProfileDto {
  id: string;
  name: string;
  url: string;
  has_token: boolean;
  last_connected_at?: string | null;
}

export interface RemoteDaemonProfileUpsert {
  id?: string | null;
  name: string;
  url: string;
  token?: string | null;
}

export interface DaemonTestResult {
  ok: boolean;
  daemon_version?: string | null;
  host_os?: string | null;
  host_arch?: string | null;
  uptime_secs?: number | null;
  latency_ms?: number | null;
  error?: string | null;
}

export type MainView = "session" | "skills_mcp" | "models_runtime";
export type WorkbenchTabKind =
  | "launcher"
  | "review"
  | "file"
  | "side_question"
  | "checkpoints"
  | "hardware"
  | "terminal"
  | "mission_control"
  | "artifact"
  | "browser";

export interface WorkbenchTab {
  id: string;
  kind: WorkbenchTabKind;
  title: string;
  filePath?: string;
  terminalId?: string;
  targetLine?: number;
  targetLineSeq?: number;
  runId?: string;
  artifactId?: string;
}

export interface SideQuestionTabState {
  messages: SideQuestionEntry[];
  profile: string | null;
  busy: boolean;
}

export interface BackgroundTaskEntry {
  id: string;
  kind: "tool" | "download" | "runtime" | "agent" | "orchestrator";
  title: string;
  status: "running" | "ok" | "error";
  detail?: string;
  progressPct?: number | null;
  cancellableId?: string;
  runId?: string;
  ts: string;
}

export type ArtifactKind =
  | "plan"
  | "diff_summary"
  | "review_report"
  | "walkthrough"
  | "spec";

export type ArtifactStatus =
  | "draft"
  | "pending_review"
  | "approved"
  | "changes_requested";

export interface ArtifactVersionDto {
  version: number;
  body_hash: string;
  bytes: number;
  created_at: string;
}

export interface ArtifactCommentDto {
  comment_id: string;
  artifact_id: string;
  version: number;
  line_start?: number | null;
  line_end?: number | null;
  section?: string | null;
  author: string;
  body: string;
  resolved: boolean;
  created_at: string;
}

export interface ArtifactSummaryDto {
  artifact_id: string;
  session_id: string;
  run_id?: string | null;
  node_id?: string | null;
  kind: ArtifactKind;
  title: string;
  version: number;
  status: ArtifactStatus;
  body_hash: string;
  unresolved_comments: number;
  created_at: string;
  updated_at: string;
}

export interface ArtifactDocumentDto {
  artifact_id: string;
  session_id: string;
  run_id?: string | null;
  node_id?: string | null;
  kind: ArtifactKind;
  title: string;
  version: number;
  latest_version: number;
  status: ArtifactStatus;
  body_hash: string;
  content: string;
  versions: ArtifactVersionDto[];
  comments: ArtifactCommentDto[];
  created_at: string;
  updated_at: string;
}

export type OrchestratorRole = "planner" | "coder" | "reviewer" | "debugger";

export type TaskNodeStatus =
  | "pending"
  | "ready"
  | "running"
  | "waiting_approval"
  | "completed"
  | "failed"
  | "canceled"
  | "interrupted";

export type OrchestrationRunStatus =
  | "planning"
  | "waiting_approval"
  | "running"
  | "completed"
  | "failed"
  | "canceled"
  | "interrupted";

export interface SlotUtilizationDto {
  local_in_use: number;
  local_max: number;
  cloud_in_use: number;
  cloud_max: number;
}

export interface TaskNodeDto {
  id: string;
  title: string;
  description: string;
  role: OrchestratorRole;
  deps: string[];
  status: TaskNodeStatus;
  worktree_branch?: string | null;
  artifact_ids: string[];
  retry_count: number;
  max_retries: number;
  output_summary?: string | null;
  error?: string | null;
  created_at: string;
  updated_at: string;
}

export interface OrchestrationRunDto {
  id: string;
  session_id: string;
  workspace: string;
  goal: string;
  status: OrchestrationRunStatus;
  auto_approve_plan: boolean;
  max_local_slots: number;
  max_cloud_slots: number;
  plan_artifact_id?: string | null;
  error?: string | null;
  created_at: string;
  updated_at: string;
}

export interface OrchestratorRunResult {
  run: OrchestrationRunDto;
  nodes: TaskNodeDto[];
  slots: SlotUtilizationDto;
}

export interface OrchestratorGetResult {
  run: OrchestrationRunDto;
  nodes: TaskNodeDto[];
  artifacts: ArtifactSummaryDto[];
  slots: SlotUtilizationDto;
}

export interface OrchestratorRunUpdatedData {
  run: OrchestrationRunDto;
  slots: SlotUtilizationDto;
}

export interface OrchestratorNodeUpdatedData {
  run_id: string;
  session_id: string;
  node: TaskNodeDto;
  slots: SlotUtilizationDto;
}

export interface ArtifactCreatedData {
  artifact: ArtifactSummaryDto;
}

export interface ArtifactUpdatedData {
  artifact_id: string;
  kind: string;
  title: string;
  body: string;
  run_id?: string | null;
  node_id?: string | null;
  version?: number | null;
  status?: ArtifactStatus | null;
  body_hash?: string | null;
}

export type SettingsTab =
  | "general"
  | "models"
  | "providers"
  | "extensions"
  | "usage"
  | "permissions"
  | "hooks_lsp"
  | "appearance"
  | "shortcuts";

export interface ToolRunEntry {
  sessionId: string;
  callId: string;
  name: string;
  status: "running" | "ok" | "error";
  summary?: string;
  ts: string;
}

export type TimelineItem =
  | {
      kind: "user";
      id: string;
      text: string;
      files?: string[];
      ts: string;
    }
  | {
      kind: "assistant";
      id: string;
      turnId?: string;
      text: string;
      reasoning: string;
      streaming: boolean;
      ts: string;
    }
  | {
      kind: "tool";
      id: string;
      callId: string;
      name: string;
      args: unknown;
      status: "running" | "ok" | "error";
      summary?: string;
      blob?: string | null;
      lsp_errors?: number | null;
      lsp_warnings?: number | null;
      hooks_ran?: string[];
      ts: string;
    }
  | {
      kind: "approval";
      id: string;
      requestId: string;
      tool: string;
      args: unknown;
      reason: string;
      risk: RiskLevel;
      resolution?: {
        decision: ApprovalDecision;
        scope: ApprovalScope;
      };
      submitting?: boolean;
      ts: string;
    }
  | {
      kind: "artifact";
      id: string;
      artifactId: string;
      artifactKind: string;
      title: string;
      version?: number;
      status?: string;
      ts: string;
    }
  | {
      kind: "notice";
      id: string;
      level: "info" | "error";
      message: string;
      ts: string;
    };

export interface BrowserViewportDto {
  width: number;
  height: number;
}

export interface BrowserPageInfoDto {
  session_id: string;
  url: string;
  title: string;
  viewport: BrowserViewportDto;
  can_go_back?: boolean;
  can_go_forward?: boolean;
}

export interface BrowserElementDto {
  index: number;
  tag: string;
  role?: string | null;
  selector: string;
  text: string;
  href?: string | null;
  input_type?: string | null;
  value?: string | null;
  disabled: boolean;
}

export interface BrowserConsoleEntryDto {
  ts: string;
  level: string;
  text: string;
  source?: string | null;
  is_error: boolean;
}

export interface BrowserNetworkEntryDto {
  ts: string;
  request_id: string;
  method: string;
  url: string;
  status?: number | null;
  status_text?: string | null;
  resource_type?: string | null;
  failed: boolean;
  error_text?: string | null;
}

export type BrowserActionKind =
  | "click"
  | "type"
  | "eval"
  | "reload"
  | "back"
  | "forward";

export interface BrowserPageResult {
  page: BrowserPageInfoDto;
}

export interface BrowserActionResult {
  page: BrowserPageInfoDto;
  result?: unknown;
}

export interface BrowserSnapshotResult {
  url: string;
  title: string;
  text: string;
  elements: BrowserElementDto[];
}

export interface BrowserScreenshotResult {
  blob_hash: string;
  mime: string;
  width: number;
  height: number;
  data_base64: string;
}

export interface BrowserConsoleResult {
  entries: BrowserConsoleEntryDto[];
}

export interface BrowserNetworkResult {
  entries: BrowserNetworkEntryDto[];
}

export interface BrowserStatusResult {
  active: boolean;
  url?: string | null;
  title?: string | null;
  console_errors: number;
  network_errors: number;
  can_go_back?: boolean;
  can_go_forward?: boolean;
}

export interface BrowserCloseResult {
  closed: boolean;
}

export interface BrowserUpdatedData {
  session_id: string;
  active: boolean;
  url?: string | null;
  title?: string | null;
  console_errors: number;
  network_errors: number;
  can_go_back?: boolean;
  can_go_forward?: boolean;
}

export interface BrowserConsoleEntryData {
  session_id: string;
  entry: BrowserConsoleEntryDto;
}

export interface BrowserNetworkEntryData {
  session_id: string;
  entry: BrowserNetworkEntryDto;
}

export type BrowserViewMode = "live" | "dom" | "agent";

export interface EmbeddedBrowserEventDto {
  active: boolean;
  url: string;
  title: string;
  loading: boolean;
  can_go_back: boolean;
  can_go_forward: boolean;
}

export interface BrowserSessionState {
  active: boolean;
  url: string;
  title: string;
  viewport: BrowserViewportDto;
  canGoBack: boolean;
  canGoForward: boolean;
  cdpActive: boolean;
  cdpSyncedUrl: string | null;
  cdpSyncing: boolean;
  cdpError: string | null;
  screenshotDataUrl: string | null;
  snapshot: BrowserSnapshotResult | null;
  consoleEntries: BrowserConsoleEntryDto[];
  networkEntries: BrowserNetworkEntryDto[];
  consoleErrorCount: number;
  networkErrorCount: number;
  loading: boolean;
  error: string | null;
}

export interface WorkspaceSummaryDto {
  id: string;
  name: string;
  root_path: string;
  last_opened_at: string;
  is_worktree: boolean;
  parent_repo_path?: string | null;
  pinned: boolean;
  active: boolean;
  is_git_repo: boolean;
  branch?: string | null;
  dirty_count: number;
  exists: boolean;
}

export interface WorkspaceListResult {
  workspaces: WorkspaceSummaryDto[];
  active_workspace_id?: string | null;
  active_root_path?: string | null;
}

export interface WorkspaceSwitchResult {
  workspace: WorkspaceSummaryDto;
  switched: boolean;
}

export interface WorkspaceChangedData {
  id: string;
  name: string;
  root_path: string;
  is_worktree: boolean;
  parent_repo_path?: string | null;
  pinned: boolean;
  branch?: string | null;
  dirty_count: number;
  previous_root_path?: string | null;
}

export interface WorktreeItemDto {
  path: string;
  branch?: string | null;
  head_short?: string | null;
  is_main: boolean;
  is_active: boolean;
  dirty: boolean;
  dirty_count: number;
  prunable: boolean;
}

export interface WorktreeListResult {
  is_git_repo: boolean;
  repo_root?: string | null;
  worktrees: WorktreeItemDto[];
}

export interface WorktreeCreateResult {
  worktree: WorktreeItemDto;
  workspace: WorkspaceSummaryDto;
  switched: boolean;
}
