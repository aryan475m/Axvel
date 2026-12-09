import {
  approveOrchestrationPlan,
  askSideQuestion,
  base64ToBytes,
  browserAction,
  browserClose,
  browserConsole,
  browserNavigate,
  browserNetwork,
  browserOpen,
  browserScreenshot,
  browserSnapshot,
  browserStatus,
  cancelModelDownload,
  cancelOrchestration,
  cancelTurn,
  closeTerminal,
  commentArtifact,
  commitGitChanges,
  connectEventStream,
  createCheckpoint,
  createSession,
  createTerminal,
  createWorktree,
  deleteDaemonProfile,
  deleteSession,
  discoverLocalProviders,
  embeddedBrowserClose,
  embeddedBrowserNav,
  embeddedBrowserOpen,
  fetchCheckpointDiff,
  fetchCheckpoints,
  fetchDoctor,
  fetchGitDiff,
  fetchGitStatus,
  fetchGitWorktrees,
  fetchHardwareSnapshot,
  fetchHooksList,
  fetchInstalledModels,
  fetchLspDiagnostics,
  fetchLspStatus,
  fetchMcpList,
  fetchModelDownloads,
  fetchModelRecommendations,
  fetchPolicy,
  fetchProviderRouting,
  fetchProviders,
  fetchRuntimeList,
  fetchRuntimeLogs,
  fetchRuntimeStatus,
  fetchSessionMessages,
  fetchSkillsList,
  fetchUsageSummary,
  getArtifact,
  getDaemonStatus,
  getDefaultWorkspaceDir,
  getOrchestration,
  getWorkspaceGitBranch,
  isConnectionError,
  isTauriRuntime,
  listArtifacts,
  listDaemonProfiles,
  listOrchestrations,
  listSessions,
  listTerminals,
  listWorkspaceFiles,
  listWorkspaces,
  listWorktrees,
  onConnectionStatusChange,
  onDaemonChanged,
  onEmbeddedBrowserState,
  openWorkspace,
  pickFileRef,
  pickGgufFiles,
  pickModelFolder,
  pickRuntimeBinary,
  pickWorkspaceDir,
  pinWorkspace,
  pruneEmptySessions,
  reconnectDaemon,
  reloadMcpServers,
  reloadSkills,
  removeMcpServer,
  removeProvider,
  removeSkill,
  removeWorkspace,
  removeWorktree,
  renameSession,
  requestOrchestrationPlanChanges,
  resolveArtifactComment,
  respondApproval,
  restartMcpServer,
  restartRuntime,
  retryOrchestrationNode,
  revertGitFiles,
  rewindTurn,
  scanLocalModels,
  setArtifactStatus,
  setPolicy,
  setProviderRouting,
  stageGitFiles,
  startModelDownload,
  startOrchestration,
  startRuntime,
  stopRuntime,
  submitTurn,
  switchDaemonLocal,
  switchDaemonRemote,
  switchWorkspace,
  syncProviderModels,
  testDaemonConnection,
  testMcpServer,
  testProvider,
  toggleMcpServer,
  toggleSkill,
  updateSession,
  upsertDaemonProfile,
  upsertMcpServer,
  upsertProvider,
  upsertSkill,
} from "./ipc";
import { splitFilePath } from "./fileIcons";
import { isAutoSyncLocalDevUrl, normalizeBrowserUrl, urlsHaveSameTarget } from "./url";
import {
  checkForUpdate,
  downloadAndInstallUpdate,
  getCurrentAppVersion,
  restartApp,
  type AvailableUpdateInfo,
  type Update,
  type UpdateProgress,
  type UpdaterStatus,
} from "./updater";
import pkg from "../../package.json";
import type {
  ApprovalDecision,
  ApprovalRequestedData,
  ApprovalScope,
  ArtifactCreatedData,
  ArtifactDocumentDto,
  ArtifactStatus,
  ArtifactSummaryDto,
  ArtifactUpdatedData,
  AutonomyLevel,
  BackgroundTaskEntry,
  BrowserActionKind,
  BrowserConsoleEntryData,
  BrowserNetworkEntryData,
  BrowserNetworkEntryDto,
  BrowserSessionState,
  BrowserUpdatedData,
  BrowserViewMode,
  CheckpointSummary,
  ConfigScope,
  ConnectionStatus,
  ContentPart,
  ContextUsageData,
  DaemonDoctorResult,
  DaemonTestResult,
  DiagnosticItem,
  DiagnosticsUpdatedData,
  DiscoveredLocalServerDto,
  DownloadProgressData,
  DownloadStatusDto,
  EmbeddedBrowserEventDto,
  EventEnvelope,
  GitStatusResult,
  GitWorktreeDto,
  HardwareSnapshot,
  HardwareTelemetry,
  HookEntryDto,
  InstalledModelDto,
  IsolationLevel,
  LspServerStatusDto,
  MainView,
  McpKeyValueInput,
  McpServerDto,
  McpTestResult,
  McpTransportKind,
  MessageDeltaData,
  ModelOption,
  ModelRecommendationDto,
  ModelScanLocalResult,
  OrchestrationRunDto,
  OrchestratorGetResult,
  OrchestratorNodeUpdatedData,
  OrchestratorRunUpdatedData,
  ProviderEndpointDto,
  ProviderSyncModelsResult,
  ProviderTestResult,
  RemoteDaemonProfileDto,
  RemoteDaemonProfileUpsert,
  RewindScope,
  RoutingPolicyDto,
  RuntimeDescriptorDto,
  RuntimeLogData,
  RuntimeStateData,
  RuntimeStatusResult,
  SessionDiffResult,
  SessionMode,
  SessionSummary,
  SessionUpdatedData,
  SettingsTab,
  SideQuestionMessage,
  SideQuestionTabState,
  SkillDto,
  SlotUtilizationDto,
  TaskUpdatedData,
  TerminalExitData,
  TerminalOutputData,
  TerminalSessionDto,
  TimelineItem,
  ToolFinishedData,
  ToolRunEntry,
  ToolStartedData,
  TurnCompletedData,
  TurnFailedData,
  TurnStartedData,
  TurnUsageItemDto,
  UsageSummaryResult,
  SessionUsageSummaryDto,
  WorkbenchTab,
  WorkbenchTabKind,
  WorkspaceChangedData,
  WorkspaceFileEntry,
  WorkspaceSummaryDto,
  WorktreeItemDto,
} from "./types";

const PINNED_STORAGE_KEY = "axvel.pinned_sessions.v1";
const DENSITY_STORAGE_KEY = "axvel.ui_density.v1";
const WORKBENCH_WIDTH_STORAGE_KEY = "axvel.workbench_width_pct.v1";
const RECENT_FILES_STORAGE_KEY = "axvel.recent_files.v1";
const RECENT_MODELS_STORAGE_KEY = "axvel.recent_models.v1";
const MAX_BROWSER_LOG_ENTRIES = 200;
const LOCAL_BROWSER_KEY = "__local__";

function defaultBrowserState(): BrowserSessionState {
  return {
    active: false,
    url: "",
    title: "",
    viewport: { width: 1280, height: 800 },
    canGoBack: false,
    canGoForward: false,
    cdpActive: false,
    cdpSyncedUrl: null,
    cdpSyncing: false,
    cdpError: null,
    screenshotDataUrl: null,
    snapshot: null,
    consoleEntries: [],
    networkEntries: [],
    consoleErrorCount: 0,
    networkErrorCount: 0,
    loading: false,
    error: null,
  };
}

function countNetworkErrors(entries: BrowserNetworkEntryDto[]): number {
  return entries.filter((e) => e.failed || (e.status != null && e.status >= 400)).length;
}

let nextLocalId = 1;
function uid(prefix: string): string {
  nextLocalId += 1;
  return `${prefix}_${nextLocalId}_${Date.now().toString(36)}`;
}

function loadPinned(): string[] {
  if (typeof localStorage === "undefined") return [];
  try {
    const raw = localStorage.getItem(PINNED_STORAGE_KEY);
    const parsed = raw ? (JSON.parse(raw) as unknown) : [];
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

function loadDensity(): "comfortable" | "compact" {
  if (typeof localStorage === "undefined") return "comfortable";
  const val = localStorage.getItem(DENSITY_STORAGE_KEY);
  return val === "compact" ? "compact" : "comfortable";
}

function loadWorkbenchWidthPct(): number {
  if (typeof localStorage === "undefined") return 52;
  const raw = Number(localStorage.getItem(WORKBENCH_WIDTH_STORAGE_KEY));
  if (!Number.isFinite(raw) || raw < 25 || raw > 80) return 52;
  return raw;
}

function loadRecentFiles(): string[] {
  if (typeof localStorage === "undefined") return [];
  try {
    const raw = localStorage.getItem(RECENT_FILES_STORAGE_KEY);
    const parsed = raw ? (JSON.parse(raw) as unknown) : [];
    return Array.isArray(parsed)
      ? parsed.filter((x): x is string => typeof x === "string").slice(0, 30)
      : [];
  } catch {
    return [];
  }
}

function loadRecentModels(): string[] {
  if (typeof localStorage === "undefined") return [];
  try {
    const raw = localStorage.getItem(RECENT_MODELS_STORAGE_KEY);
    const parsed = raw ? (JSON.parse(raw) as unknown) : [];
    return Array.isArray(parsed)
      ? parsed.filter((x): x is string => typeof x === "string" && x !== "orchestrator").slice(0, 5)
      : [];
  } catch {
    return [];
  }
}

function toUiMode(mode: SessionMode): "auto" | "plan" {
  return mode === "plan" ? "plan" : "auto";
}

function targetSignature(status: ConnectionStatus): string {
  return `${status.target_kind}:${status.profile_id ?? ""}`;
}

class AxvelStore {
  connection = $state<ConnectionStatus>({
    connected: false,
    mode: "disconnected",
    target_kind: "local",
    connection_state: "disconnected",
    profile_id: null,
    profile_name: null,
    url: null,
    host_os: null,
    latency_ms: null,
    capabilities: [],
    error: null,
  });
  connecting = $state(true);
  daemonModalOpen = $state(false);
  remoteProfiles = $state<RemoteDaemonProfileDto[]>([]);
  remoteProfilesLoading = $state(false);
  daemonSwitching = $state(false);

  /* Shell layout & overlays */
  sidebarOpen = $state(true);
  workbenchOpen = $state(false);
  workbenchExpanded = $state(false);
  workbenchWidthPct = $state<number>(loadWorkbenchWidthPct());
  workbenchTabs = $state<WorkbenchTab[]>([
    { id: "tab_launcher", kind: "launcher", title: "Workbench" },
  ]);
  activeWorkbenchTabId = $state<string>("tab_launcher");
  quickOpenOpen = $state(false);
  activeView = $state<MainView>("session");
  settingsOpen = $state(false);
  settingsTab = $state<SettingsTab>("general");
  commandPaletteOpen = $state(false);
  workspaceSwitcherOpen = $state(false);
  density = $state<"comfortable" | "compact">(loadDensity());

  /* Workspace, Git & sessions */
  workspaces = $state<string[]>([]);
  registeredWorkspaces = $state<WorkspaceSummaryDto[]>([]);
  activeWorkspace = $state<string>("");
  gitBranch = $state<string | null>(null);
  gitStatus = $state<GitStatusResult | null>(null);
  gitDiff = $state<SessionDiffResult | null>(null);
  worktrees = $state<GitWorktreeDto[]>([]);
  worktreeItems = $state<WorktreeItemDto[]>([]);
  isGitRepo = $state(false);
  workspaceFiles = $state<WorkspaceFileEntry[]>([]);
  workspaceFilesTruncated = $state(false);
  workspaceFilesLoading = $state(false);
  recentFiles = $state<string[]>(loadRecentFiles());
  recentModels = $state<string[]>(loadRecentModels());
  sideQuestions = $state<Record<string, SideQuestionTabState>>({});
  terminals = $state<TerminalSessionDto[]>([]);
  defaultIsolation = $state<IsolationLevel | null>(null);
  sessions = $state<SessionSummary[]>([]);
  activeSessionId = $state<string | null>(null);
  pinnedSessionIds = $state<string[]>(loadPinned());
  draftMode = $state<"auto" | "plan">("auto");
  draftProfile = $state<string | null>(null);
  draftWorktreePath = $state<string | null>(null);
  composerFocusSeq = $state<number>(0);
  submittingTurn = $state<boolean>(false);
  autonomy = $state<AutonomyLevel>("ask");
  policyRulesCount = $state<number>(0);
  attachedFiles = $state<string[]>([]);

  /* Timeline, diffs, checkpoints & turn state */
  timelines = $state<Record<string, TimelineItem[]>>({});
  activeTurns = $state<Record<string, string | null>>({});
  agentTasks = $state<Record<string, TaskUpdatedData>>({});
  contextUsage = $state<Record<string, ContextUsageData>>({});
  usageSummary = $state<UsageSummaryResult | null>(null);
  sessionUsage = $state<Record<string, SessionUsageSummaryDto>>({});
  turnUsage = $state<Record<string, TurnUsageItemDto>>({});
  usageLoading = $state(false);
  sessionDiffs = $state<Record<string, SessionDiffResult>>({});
  sessionCheckpoints = $state<Record<string, CheckpointSummary[]>>({});

  /* Orchestration & versioned artifacts */
  orchestrationRuns = $state<OrchestrationRunDto[]>([]);
  orchestrationDetails = $state<Record<string, OrchestratorGetResult>>({});
  selectedRunId = $state<string | null>(null);
  slotUtilization = $state<SlotUtilizationDto>({
    local_in_use: 0,
    local_max: 1,
    cloud_in_use: 0,
    cloud_max: 3,
  });
  artifacts = $state<ArtifactSummaryDto[]>([]);
  artifactDocs = $state<Record<string, ArtifactDocumentDto>>({});
  orchestrationBusy = $state(false);
  browserStates = $state<Record<string, BrowserSessionState>>({});
  browserViewMode = $state<BrowserViewMode>("live");
  embeddedLiveUrl = $state<string>("");
  pendingLiveNav = $state<{ url: string; nonce: number } | null>(null);
  activeOverlayCount = $state<number>(0);

  /* Telemetry, models, runtimes, providers, skills, MCP */
  hwSnapshot = $state<HardwareSnapshot | null>(null);
  hwTelemetry = $state<HardwareTelemetry | null>(null);
  runtimeStatus = $state<RuntimeStatusResult | null>(null);
  runtimeLogs = $state<string[]>([]);
  runtimes = $state<RuntimeDescriptorDto[]>([]);
  installedModels = $state<InstalledModelDto[]>([]);
  recommendedModels = $state<ModelRecommendationDto[]>([]);
  downloads = $state<Record<string, DownloadStatusDto>>({});
  providers = $state<ProviderEndpointDto[]>([]);
  discoveredLocalServers = $state<DiscoveredLocalServerDto[]>([]);
  scanningLocalServers = $state(false);
  scanningLocalModels = $state(false);
  routingPolicy = $state<RoutingPolicyDto>("prefer_local");
  skills = $state<SkillDto[]>([]);
  mcpServers = $state<McpServerDto[]>([]);

  activeMcpCount = $derived(this.mcpServers.filter((m) => m.enabled && m.connected).length);
  enabledMcpCount = $derived(this.mcpServers.filter((m) => m.enabled).length);
  mcpErrorCount = $derived(
    this.mcpServers.filter((m) => m.enabled && m.status === "error").length,
  );
  activeSkillsCount = $derived(this.skills.filter((s) => s.enabled).length);
  diagnostics = $state<DiagnosticItem[]>([]);
  diagnosticsErrors = $state<number>(0);
  diagnosticsWarnings = $state<number>(0);
  lspServers = $state<LspServerStatusDto[]>([]);
  hooks = $state<HookEntryDto[]>([]);
  doctorResult = $state<DaemonDoctorResult | null>(null);
  lastSeq = $state<number>(0);
  globalError = $state<string | null>(null);

  /* App updates */
  appVersion = $state<string>(pkg.version);
  updateStatus = $state<UpdaterStatus>("idle");
  updateInfo = $state<AvailableUpdateInfo | null>(null);
  updateProgress = $state<UpdateProgress | null>(null);
  updateError = $state<string | null>(null);
  updateBannerDismissed = $state(false);

  private initialized = false;
  private eventStreamAttached = false;
  private draftExplicit = false;
  private hasHydratedSessions = false;
  private hasPrunedEmptySessions = false;
  private refreshTimer: ReturnType<typeof setInterval> | null = null;
  private unlistenStatus: (() => void) | null = null;
  private unlistenDaemonChanged: (() => void) | null = null;
  private unlistenEmbeddedBrowser: (() => void) | null = null;
  private hydratedTargetSig = "local:";
  private handledDaemonChangedInListener = false;
  private visibilityHandler: (() => void) | null = null;
  private focusHandler: (() => void) | null = null;
  private recoverPromise: Promise<boolean> | null = null;
  private lastFocusCheckMs = 0;
  private terminalOutputListeners = new Map<string, Set<(bytes: Uint8Array) => void>>();
  private browserRefreshTimers = new Map<string, ReturnType<typeof setTimeout>>();
  private cdpSyncedUrls = new Map<string, string>();
  private cdpSyncingUrls = new Map<string, string>();
  private pendingLiveNavSeq = 0;
  private pendingUpdate: Update | null = null;

  hasBlockingOverlay = $derived(
    this.commandPaletteOpen ||
      this.workspaceSwitcherOpen ||
      this.daemonModalOpen ||
      this.settingsOpen ||
      this.quickOpenOpen ||
      this.activeOverlayCount > 0,
  );

  registerBlockingOverlay(): () => void {
    this.activeOverlayCount += 1;
    let released = false;
    return () => {
      if (released) return;
      released = true;
      this.activeOverlayCount = Math.max(0, this.activeOverlayCount - 1);
    };
  }

  consumePendingLiveNav(): { url: string; nonce: number } | null {
    const next = this.pendingLiveNav;
    this.pendingLiveNav = null;
    return next;
  }

  applyEmbeddedBrowserSnapshot(ev: EmbeddedBrowserEventDto): void {
    this.handleEmbeddedBrowserEvent(ev);
  }

  currentBrowserKey = $derived(this.activeSessionId ?? LOCAL_BROWSER_KEY);

  isConnectionIssue = $derived.by(
    () => !this.connection.connected || isConnectionError(this.globalError),
  );

  activeSession = $derived.by(
    () => this.sessions.find((s) => s.id === this.activeSessionId) ?? null,
  );

  activeWorkbenchTab = $derived.by<WorkbenchTab>(
    () =>
      this.workbenchTabs.find((t) => t.id === this.activeWorkbenchTabId) ??
      this.workbenchTabs[0] ?? { id: "tab_launcher", kind: "launcher", title: "Workbench" },
  );

  workspaceSessions = $derived.by(() => {
    if (!this.activeWorkspace) return this.sessions;
    const activeNorm = normalizePath(this.activeWorkspace);
    return this.sessions.filter((s) => normalizePath(s.workspace_root) === activeNorm);
  });

  activeSessions = $derived.by(() => {
    return this.workspaceSessions.filter(
      (s) =>
        s.id === this.activeSessionId ||
        this.pinnedSessionIds.includes(s.id) ||
        Boolean(this.activeTurns[s.id]) ||
        this.sessionStatus(s.id) === "approval",
    );
  });

  recentSessions = $derived.by(() => {
    const activeIds = new Set(this.activeSessions.map((s) => s.id));
    return this.workspaceSessions.filter((s) => !activeIds.has(s.id));
  });

  activeTimeline = $derived.by(() => {
    if (!this.activeSessionId) return [];
    return this.timelines[this.activeSessionId] ?? [];
  });

  isTurnRunning = $derived.by(() => {
    if (!this.activeSessionId) return false;
    return Boolean(this.activeTurns[this.activeSessionId]);
  });

  activeContextUsage = $derived.by(() => {
    if (!this.activeSessionId) return null;
    return this.contextUsage[this.activeSessionId] ?? null;
  });

  activeSessionUsage = $derived.by(() => {
    if (!this.activeSessionId) return null;
    return this.sessionUsage[this.activeSessionId] ?? null;
  });

  activeSessionDiff = $derived.by<SessionDiffResult | null>(() => {
    if (!this.activeSessionId) return null;
    return this.sessionDiffs[this.activeSessionId] ?? null;
  });

  activeCheckpoints = $derived.by<CheckpointSummary[]>(() => {
    if (!this.activeSessionId) return [];
    return this.sessionCheckpoints[this.activeSessionId] ?? [];
  });

  activeBrowserState = $derived.by<BrowserSessionState>(() => {
    return this.browserStates[this.currentBrowserKey] ?? defaultBrowserState();
  });

  shouldShowEmbeddedBrowser = $derived(
    this.workbenchOpen &&
      this.activeWorkbenchTab.kind === "browser" &&
      !this.hasBlockingOverlay &&
      this.browserViewMode === "live" &&
      this.activeBrowserState.active,
  );

  pendingApprovalCount = $derived.by(() => {
    if (!this.activeSessionId) return 0;
    const items = this.timelines[this.activeSessionId] ?? [];
    return items.filter((item) => item.kind === "approval" && !item.resolution).length;
  });

  toolRuns = $derived.by<ToolRunEntry[]>(() => {
    const entries: ToolRunEntry[] = [];
    for (const [sessionId, items] of Object.entries(this.timelines)) {
      for (const item of items) {
        if (item.kind === "tool") {
          entries.push({
            sessionId,
            callId: item.callId,
            name: item.name,
            status: item.status,
            summary: item.summary,
            ts: item.ts,
          });
        }
      }
    }
    return entries.sort((a, b) => Date.parse(b.ts) - Date.parse(a.ts)).slice(0, 30);
  });

  downloadList = $derived.by<DownloadStatusDto[]>(() => Object.values(this.downloads));

  backgroundTasks = $derived.by<BackgroundTaskEntry[]>(() => {
    const tasks: BackgroundTaskEntry[] = [];
    for (const dl of Object.values(this.downloads)) {
      const pct =
        dl.total_bytes && dl.total_bytes > 0
          ? Math.min(100, Math.round((dl.bytes_done / dl.total_bytes) * 100))
          : null;
      tasks.push({
        id: `dl_${dl.download_id}`,
        kind: "download",
        title: `Download ${dl.file}`,
        status: dl.status === "failed" ? "error" : dl.status === "completed" ? "ok" : "running",
        detail:
          dl.status === "downloading" && pct !== null
            ? `${pct}% · ${formatBytes(dl.bytes_done)} / ${formatBytes(dl.total_bytes ?? 0)}`
            : (dl.error ?? dl.status),
        progressPct: dl.status === "downloading" ? pct : null,
        cancellableId: dl.status === "downloading" ? dl.download_id : undefined,
        ts: new Date().toISOString(),
      });
    }

    if (this.runtimeStatus && this.runtimeStatus.state !== "stopped") {
      tasks.push({
        id: "runtime_sidecar",
        kind: "runtime",
        title: `Runtime ${this.runtimeStatus.active_runtime_id ?? "sidecar"}`,
        status:
          this.runtimeStatus.state === "failed"
            ? "error"
            : this.runtimeStatus.state === "ready"
              ? "ok"
              : "running",
        detail:
          this.runtimeStatus.active_model_id ??
          this.runtimeStatus.base_url ??
          this.runtimeStatus.state,
        ts: new Date().toISOString(),
      });
    }

    for (const [sid, turnId] of Object.entries(this.activeTurns)) {
      if (!turnId) continue;
      const agentTask = this.agentTasks[sid];
      const sess = this.sessions.find((s) => s.id === sid);
      tasks.push({
        id: `turn_${sid}`,
        kind: "agent",
        title: sess?.title ?? "Agent turn",
        status: "running",
        detail: agentTask ? `${agentTask.role} (${agentTask.phase})` : "Running turn",
        ts: new Date().toISOString(),
      });
    }

    for (const run of this.orchestrationRuns) {
      const active =
        run.status === "planning" ||
        run.status === "running" ||
        run.status === "waiting_approval";
      tasks.push({
        id: `orch_${run.id}`,
        kind: "orchestrator",
        title: `Run: ${run.goal.slice(0, 48)}${run.goal.length > 48 ? "…" : ""}`,
        status:
          run.status === "failed" || run.status === "interrupted"
            ? "error"
            : run.status === "completed"
              ? "ok"
              : "running",
        detail: run.status.replace(/_/g, " "),
        cancellableId: active ? run.id : undefined,
        runId: run.id,
        ts: run.updated_at,
      });
    }

    for (const run of this.toolRuns) {
      tasks.push({
        id: `tool_${run.callId}`,
        kind: "tool",
        title: run.name,
        status: run.status,
        detail: run.summary,
        ts: run.ts,
      });
    }

    return tasks.slice(0, 40);
  });

  modelOptions = $derived.by<ModelOption[]>(() => {
    const out: ModelOption[] = [];
    for (const p of this.providers) {
      const names =
        p.models.length > 0 ? p.models : p.default_model ? [p.default_model] : ["default"];
      for (const m of names) {
        out.push({
          spec: `${p.id}::${m}`,
          label: `${m}`,
          providerId: p.id,
          isLocal: p.is_local,
          providerKind: p.kind,
        });
      }
    }
    return out;
  });

  selectedProfile = $derived.by(() => this.activeSession?.profile ?? this.draftProfile);

  roleMapping = $derived.by<{ planner: string; executor: string }>(() => {
    if (typeof this.routingPolicy === "object" && "role_map" in this.routingPolicy) {
      return {
        planner: this.routingPolicy.role_map.planner ?? "",
        executor:
          this.routingPolicy.role_map.executor ?? this.routingPolicy.role_map.coder ?? "",
      };
    }
    return { planner: "", executor: "" };
  });

  activeModelLabel = $derived.by(() => {
    const prof = this.selectedProfile;
    if (prof === "orchestrator") {
      return "Orchestrator";
    }
    if (prof) {
      const parts = prof.split("::");
      return parts.length === 2 ? parts[1] : prof;
    }
    if (typeof this.routingPolicy === "object" && "role_map" in this.routingPolicy) {
      return "Orchestrator";
    }
    const healthy = this.providers.find((p) => p.healthy) ?? this.providers[0];
    if (healthy) {
      return healthy.default_model ?? healthy.models[0] ?? healthy.id;
    }
    if (this.runtimeStatus?.state === "ready") {
      return this.runtimeStatus.active_model_id ?? "local-runtime";
    }
    if (this.installedModels.length > 0) {
      return this.installedModels[0].file;
    }
    return "No model";
  });

  sessionStatus(sessionId: string): "approval" | "running" | "idle" {
    const items = this.timelines[sessionId] ?? [];
    if (items.some((i) => i.kind === "approval" && !i.resolution)) {
      return "approval";
    }
    if (this.activeTurns[sessionId]) {
      return "running";
    }
    return "idle";
  }

  async init(): Promise<void> {
    if (this.initialized) return;
    this.initialized = true;
    this.connecting = true;
    this.applyDensityAttr();
    void getCurrentAppVersion().then((v) => {
      this.appVersion = v;
    });
    void this.checkForUpdates(false);

    try {
      const defaultWs = await getDefaultWorkspaceDir();
      if (!this.activeWorkspace && defaultWs) {
        this.activeWorkspace = defaultWs;
        this.addWorkspace(defaultWs);
        void this.refreshGitState(defaultWs);
      }

      let status = await getDaemonStatus();
      if (!status.connected) {
        status = await reconnectDaemon().catch(() => status);
      }
      this.connection = status;
      this.hydratedTargetSig = targetSignature(status);

      if (status.connected) {
        if (status.target_kind === "remote") {
          this.activeWorkspace = "";
          this.workspaces = [];
        }
        await this.attachStreamAndHydrate();
      }
    } catch (err) {
      this.globalError = formatErr(err);
    } finally {
      this.connecting = false;
    }

    this.unlistenEmbeddedBrowser = await onEmbeddedBrowserState((ev) => {
      this.handleEmbeddedBrowserEvent(ev);
    });

    this.unlistenDaemonChanged = await onDaemonChanged((status) => {
      this.handledDaemonChangedInListener = true;
      void this.handleDaemonChanged(status);
    });

    this.unlistenStatus = await onConnectionStatusChange((status) => {
      const wasConnected = this.connection.connected;
      this.connection = status;
      if (this.daemonSwitching) {
        return;
      }
      if (!wasConnected && status.connected) {
        if (isConnectionError(this.globalError)) {
          this.globalError = null;
        }
        if (targetSignature(status) !== this.hydratedTargetSig) {
          void this.handleDaemonChanged(status);
        } else {
          void this.attachStreamAndHydrate();
        }
      }
    });

    if (typeof document !== "undefined") {
      this.visibilityHandler = () => {
        if (document.visibilityState === "visible") {
          void this.handleWindowWake();
        }
      };
      document.addEventListener("visibilitychange", this.visibilityHandler);
    }

    if (typeof window !== "undefined") {
      this.focusHandler = () => {
        void this.handleWindowWake();
      };
      window.addEventListener("focus", this.focusHandler);
    }

    if (!this.refreshTimer) {
      this.refreshTimer = setInterval(() => {
        if (this.connection.connected) {
          void this.refreshTelemetry();
          if (this.activeWorkspace) {
            void this.refreshGitState(this.activeWorkspace);
          }
        } else if (!this.connecting) {
          void getDaemonStatus()
            .then((status) => {
              this.connection = status;
              if (status.connected) {
                if (isConnectionError(this.globalError)) {
                  this.globalError = null;
                }
                void this.attachStreamAndHydrate();
              }
            })
            .catch(() => {});
        }
      }, 5000);
    }
  }

  destroy(): void {
    if (this.refreshTimer) {
      clearInterval(this.refreshTimer);
      this.refreshTimer = null;
    }
    if (this.unlistenStatus) {
      this.unlistenStatus();
      this.unlistenStatus = null;
    }
    if (this.unlistenDaemonChanged) {
      this.unlistenDaemonChanged();
      this.unlistenDaemonChanged = null;
    }
    if (this.unlistenEmbeddedBrowser) {
      this.unlistenEmbeddedBrowser();
      this.unlistenEmbeddedBrowser = null;
    }
    if (this.visibilityHandler && typeof document !== "undefined") {
      document.removeEventListener("visibilitychange", this.visibilityHandler);
      this.visibilityHandler = null;
    }
    if (this.focusHandler && typeof window !== "undefined") {
      window.removeEventListener("focus", this.focusHandler);
      this.focusHandler = null;
    }
    for (const timer of this.browserRefreshTimers.values()) {
      clearTimeout(timer);
    }
    this.browserRefreshTimers.clear();
    if (this.pendingUpdate) {
      void this.pendingUpdate.close().catch(() => {});
      this.pendingUpdate = null;
    }
  }

  async checkForUpdates(manual = false): Promise<void> {
    if (this.updateStatus === "checking" || this.updateStatus === "downloading") {
      return;
    }
    if (!isTauriRuntime()) {
      if (manual) {
        this.updateStatus = "error";
        this.updateError = "Updates are only available in the Axvel desktop app.";
      }
      return;
    }
    if (import.meta.env.DEV && !manual) {
      return;
    }

    this.updateStatus = "checking";
    this.updateError = null;
    try {
      const update = await checkForUpdate({ manual });
      if (update) {
        if (this.pendingUpdate) {
          void this.pendingUpdate.close().catch(() => {});
        }
        this.pendingUpdate = update;
        this.updateInfo = {
          version: update.version,
          currentVersion: update.currentVersion,
          date: update.date ?? null,
          body: update.body ?? null,
        };
        this.updateProgress = null;
        this.updateStatus = "available";
        this.updateBannerDismissed = false;
      } else {
        if (this.pendingUpdate) {
          void this.pendingUpdate.close().catch(() => {});
          this.pendingUpdate = null;
        }
        this.updateInfo = null;
        this.updateProgress = null;
        this.updateStatus = manual ? "up_to_date" : "idle";
      }
    } catch (err) {
      if (manual) {
        this.updateStatus = "error";
        this.updateError = formatErr(err);
      } else {
        this.updateStatus = "idle";
      }
    }
  }

  async installAvailableUpdate(): Promise<void> {
    if (!this.pendingUpdate || this.updateStatus === "downloading") {
      return;
    }
    this.updateStatus = "downloading";
    this.updateError = null;
    this.updateProgress = { downloaded: 0, total: null, pct: null };

    try {
      await downloadAndInstallUpdate(this.pendingUpdate, (progress) => {
        this.updateProgress = progress;
      });
      this.updateStatus = "ready_to_restart";
    } catch (err) {
      this.updateStatus = "error";
      this.updateError = formatErr(err);
    }
  }

  async confirmRestartForUpdate(): Promise<void> {
    await restartApp();
  }

  dismissUpdateBanner(): void {
    this.updateBannerDismissed = true;
  }

  clearError(): void {
    this.globalError = null;
  }

  private async handleWindowWake(): Promise<void> {
    const now = Date.now();
    if (this.connection.connected && now - this.lastFocusCheckMs < 1500) {
      return;
    }
    this.lastFocusCheckMs = now;

    try {
      const status = await getDaemonStatus();
      const wasConnected = this.connection.connected;
      this.connection = status;
      if (!status.connected) {
        await this.recoverConnection(true);
      } else if (!wasConnected) {
        if (isConnectionError(this.globalError)) {
          this.globalError = null;
        }
        await this.attachStreamAndHydrate();
      }
    } catch {
      if (!this.connection.connected) {
        await this.recoverConnection(true);
      }
    }
  }

  async recoverConnection(forceReconnect = false): Promise<boolean> {
    if (this.recoverPromise) {
      return this.recoverPromise;
    }

    this.recoverPromise = (async () => {
      try {
        if (!forceReconnect) {
          const current = await getDaemonStatus().catch(() => this.connection);
          this.connection = current;
          if (current.connected) {
            if (isConnectionError(this.globalError)) {
              this.globalError = null;
            }
            await this.attachStreamAndHydrate();
            return true;
          }
        }

        this.connecting = true;
        const status = await reconnectDaemon();
        this.connection = status;
        if (status.connected) {
          if (forceReconnect || isConnectionError(this.globalError)) {
            this.globalError = null;
          }
          this.eventStreamAttached = false;
          await this.attachStreamAndHydrate();
          return true;
        }
        return false;
      } catch (err) {
        const msg = formatErr(err);
        this.connection = {
          ...this.connection,
          connected: false,
          mode: "disconnected",
          error: msg,
        };
        this.globalError = msg;
        return false;
      } finally {
        this.connecting = false;
        this.recoverPromise = null;
      }
    })();

    return this.recoverPromise;
  }

  toggleSidebar(): void {
    this.sidebarOpen = !this.sidebarOpen;
  }

  toggleWorkbench(): void {
    this.workbenchOpen = !this.workbenchOpen;
    if (this.workbenchOpen) {
      const tab = this.activeWorkbenchTab;
      if (tab.kind === "review") {
        void this.refreshReviewDiff();
      } else if (tab.kind === "checkpoints" && this.activeSessionId) {
        void this.refreshCheckpoints();
      } else if (tab.kind === "hardware") {
        void this.refreshTelemetry();
      } else if (tab.kind === "mission_control") {
        void this.refreshOrchestrations();
      } else if (tab.kind === "artifact") {
        if (tab.artifactId) {
          void this.loadArtifact(tab.artifactId);
        } else {
          void this.refreshArtifacts();
        }
      } else if (tab.kind === "browser" && this.activeSessionId) {
        void this.refreshBrowserState(this.activeSessionId);
      }
    }
  }

  closeWorkbench(): void {
    this.workbenchOpen = false;
    this.workbenchExpanded = false;
  }

  toggleWorkbenchExpanded(): void {
    if (!this.workbenchOpen) {
      this.workbenchOpen = true;
    }
    this.workbenchExpanded = !this.workbenchExpanded;
  }

  setWorkbenchWidthPct(pct: number): void {
    const clamped = Math.max(25, Math.min(80, Math.round(pct * 10) / 10));
    this.workbenchWidthPct = clamped;
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(WORKBENCH_WIDTH_STORAGE_KEY, String(clamped));
    }
  }

  private ensureWorkbenchTab(
    kind: WorkbenchTabKind,
    title: string,
    opts?: { filePath?: string; artifactId?: string; runId?: string; forceNew?: boolean },
  ): WorkbenchTab {
    const existing = opts?.forceNew
      ? undefined
      : this.workbenchTabs.find((t) => {
          if (kind === "file") return t.kind === "file" && t.filePath === opts?.filePath;
          if (kind === "artifact") {
            return t.kind === "artifact" && t.artifactId === opts?.artifactId;
          }
          return t.kind === kind;
        });
    if (existing) {
      if (opts?.runId && existing.runId !== opts.runId) {
        this.workbenchTabs = this.workbenchTabs.map((t) =>
          t.id === existing.id ? { ...t, runId: opts.runId } : t,
        );
      }
      this.activeWorkbenchTabId = existing.id;
      this.workbenchOpen = true;
      return existing;
    }

    const tab: WorkbenchTab = {
      id: uid("wbtab"),
      kind,
      title,
      filePath: opts?.filePath,
      artifactId: opts?.artifactId,
      runId: opts?.runId,
    };

    // If the currently active tab is a clean launcher tab and not forced new, replace it or append
    const active = this.activeWorkbenchTab;
    if (!opts?.forceNew && active.kind === "launcher" && this.workbenchTabs.length === 1) {
      this.workbenchTabs = [tab];
    } else {
      this.workbenchTabs = [...this.workbenchTabs, tab];
    }
    this.activeWorkbenchTabId = tab.id;
    this.workbenchOpen = true;
    return tab;
  }

  openNewLauncherTab(): void {
    const existingLauncher = this.workbenchTabs.find((t) => t.kind === "launcher");
    if (existingLauncher) {
      this.activeWorkbenchTabId = existingLauncher.id;
      this.workbenchOpen = true;
      return;
    }
    const tab: WorkbenchTab = {
      id: uid("wbtab"),
      kind: "launcher",
      title: "Workbench",
    };
    this.workbenchTabs = [...this.workbenchTabs, tab];
    this.activeWorkbenchTabId = tab.id;
    this.workbenchOpen = true;
  }

  selectWorkbenchTab(tabId: string): void {
    const found = this.workbenchTabs.find((t) => t.id === tabId);
    if (!found) return;
    this.activeWorkbenchTabId = tabId;
    this.workbenchOpen = true;
    if (found.kind === "review") {
      void this.refreshReviewDiff();
    } else if (found.kind === "checkpoints" && this.activeSessionId) {
      void this.refreshCheckpoints();
    } else if (found.kind === "hardware") {
      void this.refreshTelemetry();
    } else if (found.kind === "mission_control") {
      void this.refreshOrchestrations();
    } else if (found.kind === "artifact") {
      if (found.artifactId) {
        void this.loadArtifact(found.artifactId);
      } else {
        void this.refreshArtifacts();
      }
    } else if (found.kind === "browser" && this.activeSessionId) {
      void this.refreshBrowserState(this.activeSessionId);
    }
  }

  closeWorkbenchTab(tabId: string): void {
    const idx = this.workbenchTabs.findIndex((t) => t.id === tabId);
    if (idx < 0) return;
    const target = this.workbenchTabs[idx];
    const remaining = this.workbenchTabs.filter((t) => t.id !== tabId);

    if (target.kind === "side_question") {
      const nextSq = { ...this.sideQuestions };
      delete nextSq[tabId];
      this.sideQuestions = nextSq;
    } else if (target.kind === "terminal" && target.terminalId) {
      const termId = target.terminalId;
      this.terminals = this.terminals.filter((t) => t.id !== termId);
      if (this.connection.connected) {
        void closeTerminal(termId).catch(() => {});
      }
    }

    if (remaining.length === 0) {
      const launcher: WorkbenchTab = {
        id: uid("wbtab"),
        kind: "launcher",
        title: "Workbench",
      };
      this.workbenchTabs = [launcher];
      this.activeWorkbenchTabId = launcher.id;
      return;
    }

    this.workbenchTabs = remaining;
    if (this.activeWorkbenchTabId === tabId) {
      const nextIdx = Math.min(idx, remaining.length - 1);
      this.activeWorkbenchTabId = remaining[nextIdx].id;
    }
  }

  openDiffReview(): void {
    this.ensureWorkbenchTab("review", "Review");
    void this.refreshReviewDiff();
  }

  openCheckpoints(): void {
    this.ensureWorkbenchTab("checkpoints", "Checkpoints");
    if (this.activeSessionId) {
      void this.refreshCheckpoints();
    }
  }

  openHardwareTab(): void {
    this.ensureWorkbenchTab("hardware", "Hardware");
    if (this.connection.connected) {
      void this.refreshTelemetry();
    }
  }

  openMissionControl(runId?: string): void {
    if (runId) {
      this.selectedRunId = runId;
    }
    this.ensureWorkbenchTab("mission_control", "Mission Control", { runId });
    if (this.connection.connected) {
      void this.refreshOrchestrations().then(() => {
        const target = runId ?? this.selectedRunId ?? this.orchestrationRuns[0]?.id;
        if (target) {
          this.selectedRunId = target;
          void this.refreshOrchestrationDetail(target);
        }
      });
    }
  }

  openArtifactTab(artifactId?: string, title?: string): void {
    const label = title?.trim() || "Artifacts";
    this.ensureWorkbenchTab("artifact", label, { artifactId });
    if (this.connection.connected) {
      if (artifactId) {
        void this.loadArtifact(artifactId);
      }
      void this.refreshArtifacts();
    }
  }

  openBrowserTab(initialUrl?: string): void {
    this.ensureWorkbenchTab("browser", "Browser");
    if (initialUrl && initialUrl.trim()) {
      this.browserViewMode = "live";
      void this.openOrNavigateBrowser(initialUrl);
      return;
    }
    if (this.connection.connected && this.activeSessionId) {
      void this.refreshBrowserState(this.activeSessionId);
    }
  }

  openSideQuestion(forceNew = false): void {
    const tab = this.ensureWorkbenchTab("side_question", "Side Question", { forceNew });
    if (!this.sideQuestions[tab.id]) {
      this.sideQuestions = {
        ...this.sideQuestions,
        [tab.id]: { messages: [], profile: null, busy: false },
      };
    }
  }

  subscribeTerminalOutput(
    terminalId: string,
    listener: (bytes: Uint8Array) => void,
  ): () => void {
    let set = this.terminalOutputListeners.get(terminalId);
    if (!set) {
      set = new Set();
      this.terminalOutputListeners.set(terminalId, set);
    }
    set.add(listener);
    return () => {
      const current = this.terminalOutputListeners.get(terminalId);
      if (!current) return;
      current.delete(listener);
      if (current.size === 0) {
        this.terminalOutputListeners.delete(terminalId);
      }
    };
  }

  async refreshTerminals(): Promise<void> {
    if (!this.connection.connected) return;
    try {
      const res = await listTerminals();
      this.terminals = res.terminals;
      this.defaultIsolation = res.default_isolation;
    } catch {
      // Ignore transient errors
    }
  }

  async openTerminalTab(opts?: {
    cwd?: string;
    shell?: string;
    forceNew?: boolean;
  }): Promise<WorkbenchTab | null> {
    await this.ensureConnectedForAction();
    const ws =
      this.activeWorkspace ||
      (this.connection.target_kind === "remote" ? "" : await getDefaultWorkspaceDir());
    const cwd = opts?.cwd ?? (ws || undefined);

    const created = await createTerminal({
      workspace: ws,
      cwd,
      shell: opts?.shell,
      cols: 120,
      rows: 30,
    });

    const dto: TerminalSessionDto = {
      id: created.id,
      shell: created.shell,
      cwd: created.cwd,
      pid: created.pid ?? null,
      cols: 120,
      rows: 30,
      isolation: created.isolation,
      running: true,
      exit_code: null,
      created_at: new Date().toISOString(),
      exited_at: null,
    };
    this.terminals = [...this.terminals, dto];
    this.defaultIsolation = created.isolation;

    const tab: WorkbenchTab = {
      id: uid("wbtab"),
      kind: "terminal",
      title: shortShellLabel(created.shell),
      terminalId: created.id,
    };

    const active = this.activeWorkbenchTab;
    if (!opts?.forceNew && active.kind === "launcher" && this.workbenchTabs.length === 1) {
      this.workbenchTabs = [tab];
    } else {
      this.workbenchTabs = [...this.workbenchTabs, tab];
    }
    this.activeWorkbenchTabId = tab.id;
    this.workbenchOpen = true;
    return tab;
  }

  async focusOrCreateTerminalTab(): Promise<void> {
    const terminalTabs = this.workbenchTabs.filter((t) => t.kind === "terminal");
    if (terminalTabs.length === 0) {
      await this.openTerminalTab({ forceNew: true });
      return;
    }

    const active = this.activeWorkbenchTab;
    if (this.workbenchOpen && active.kind === "terminal") {
      const activeEl = typeof document !== "undefined" ? document.activeElement : null;
      if (activeEl instanceof Element && activeEl.closest(".terminal-surface, .xterm")) {
        this.closeWorkbench();
        return;
      }
      // Re-focus existing active terminal
      const textarea = document.querySelector<HTMLTextAreaElement>(
        ".terminal-surface .xterm-helper-textarea",
      );
      textarea?.focus();
      return;
    }

    const target = terminalTabs[terminalTabs.length - 1];
    this.activeWorkbenchTabId = target.id;
    this.workbenchOpen = true;
  }

  selectOrOpenTerminalById(terminalId: string): void {
    const existingTab = this.workbenchTabs.find(
      (t) => t.kind === "terminal" && t.terminalId === terminalId,
    );
    if (existingTab) {
      this.activeWorkbenchTabId = existingTab.id;
      this.workbenchOpen = true;
      return;
    }
    const info = this.terminals.find((t) => t.id === terminalId);
    if (!info) return;
    const tab: WorkbenchTab = {
      id: uid("wbtab"),
      kind: "terminal",
      title: shortShellLabel(info.shell),
      terminalId: info.id,
    };
    this.workbenchTabs = [...this.workbenchTabs, tab];
    this.activeWorkbenchTabId = tab.id;
    this.workbenchOpen = true;
  }

  async killTerminal(terminalId: string): Promise<void> {
    const matchingTab = this.workbenchTabs.find(
      (t) => t.kind === "terminal" && t.terminalId === terminalId,
    );
    if (matchingTab) {
      this.closeWorkbenchTab(matchingTab.id);
      return;
    }
    this.terminals = this.terminals.filter((t) => t.id !== terminalId);
    if (this.connection.connected) {
      await closeTerminal(terminalId).catch(() => {});
    }
  }

  openFileTab(filePath: string, line?: number): void {
    const clean = filePath.trim();
    if (!clean) return;
    const { base } = splitFilePath(clean);
    this.recordRecentFile(clean);
    const tab = this.ensureWorkbenchTab("file", base || clean, { filePath: clean });
    if (line !== undefined && line > 0) {
      const nextSeq = (tab.targetLineSeq ?? 0) + 1;
      this.workbenchTabs = this.workbenchTabs.map((t) =>
        t.id === tab.id ? { ...t, targetLine: line, targetLineSeq: nextSeq } : t,
      );
    }
  }

  private recordRecentFile(filePath: string): void {
    const next = [filePath, ...this.recentFiles.filter((f) => f !== filePath)].slice(0, 30);
    this.recentFiles = next;
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(RECENT_FILES_STORAGE_KEY, JSON.stringify(next));
    }
  }

  openQuickOpen(): void {
    this.quickOpenOpen = true;
    void this.refreshWorkspaceFiles();
  }

  closeQuickOpen(): void {
    this.quickOpenOpen = false;
  }

  async refreshWorkspaceFiles(query?: string): Promise<void> {
    if (!this.activeWorkspace || !this.connection.connected) return;
    this.workspaceFilesLoading = true;
    try {
      const res = await listWorkspaceFiles({
        workspace: this.activeWorkspace,
        query: query?.trim() || undefined,
        limit: 2000,
      });
      this.workspaceFiles = res.files;
      this.workspaceFilesTruncated = res.truncated;
    } catch {
      // Ignore transient errors
    } finally {
      this.workspaceFilesLoading = false;
    }
  }

  openSkillsMcp(): void {
    this.activeView = "skills_mcp";
    if (this.connection.connected) {
      void this.refreshSkillsAndMcp();
    }
  }

  openModelsRuntime(): void {
    this.activeView = "models_runtime";
    if (this.connection.connected) {
      void this.refreshModelsAndRuntime();
      void this.refreshRuntimeLogs();
      void this.scanLocalModels([], true);
    }
  }

  backToSession(): void {
    this.activeView = "session";
  }

  openSettings(tab: SettingsTab = "general"): void {
    this.settingsTab = tab;
    this.settingsOpen = true;
    const loadSettingsData = () => {
      void this.refreshModelsAndRuntime();
      void this.refreshRuntimeLogs();
      void this.refreshPolicy();
      void this.refreshLspAndHooks();
      void this.refreshSkillsAndMcp();
      void this.refreshUsageSummary();
      void this.runDoctor();
      if (tab === "models") {
        void this.scanLocalModels([], true);
      } else if (tab === "providers") {
        void this.discoverLocalServers();
      }
    };

    if (this.connection.connected) {
      loadSettingsData();
    } else {
      void this.recoverConnection().then((ok) => {
        if (ok) {
          loadSettingsData();
        }
      });
    }
  }

  closeSettings(): void {
    this.settingsOpen = false;
  }

  setDensity(next: "comfortable" | "compact"): void {
    this.density = next;
    this.applyDensityAttr();
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(DENSITY_STORAGE_KEY, next);
    }
  }

  private applyDensityAttr(): void {
    if (typeof document !== "undefined") {
      document.documentElement.dataset.density = this.density;
    }
  }

  togglePinSession(sessionId: string): void {
    if (this.pinnedSessionIds.includes(sessionId)) {
      this.pinnedSessionIds = this.pinnedSessionIds.filter((id) => id !== sessionId);
    } else {
      this.pinnedSessionIds = [sessionId, ...this.pinnedSessionIds];
    }
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(PINNED_STORAGE_KEY, JSON.stringify(this.pinnedSessionIds));
    }
  }

  isSessionPinned(sessionId: string): boolean {
    return this.pinnedSessionIds.includes(sessionId);
  }

  async reconnect(): Promise<void> {
    this.globalError = null;
    await this.recoverConnection(true);
  }

  openDaemonModal(): void {
    this.daemonModalOpen = true;
    void this.refreshRemoteProfiles();
  }

  closeDaemonModal(): void {
    this.daemonModalOpen = false;
  }

  async refreshRemoteProfiles(): Promise<void> {
    this.remoteProfilesLoading = true;
    try {
      this.remoteProfiles = await listDaemonProfiles();
    } catch (err) {
      this.globalError = formatErr(err);
    } finally {
      this.remoteProfilesLoading = false;
    }
  }

  async saveRemoteProfile(profile: RemoteDaemonProfileUpsert): Promise<RemoteDaemonProfileDto> {
    const saved = await upsertDaemonProfile(profile);
    await this.refreshRemoteProfiles();
    return saved;
  }

  async removeRemoteProfile(id: string): Promise<boolean> {
    const ok = await deleteDaemonProfile(id);
    await this.refreshRemoteProfiles();
    return ok;
  }

  async testRemoteDaemon(params: {
    url?: string;
    token?: string;
    profileId?: string;
  }): Promise<DaemonTestResult> {
    return testDaemonConnection(params);
  }

  async connectRemoteProfile(profileId: string): Promise<ConnectionStatus> {
    this.daemonSwitching = true;
    this.handledDaemonChangedInListener = false;
    this.globalError = null;
    try {
      const status = await switchDaemonRemote(profileId);
      if (!this.handledDaemonChangedInListener) {
        await this.handleDaemonChanged(status);
      }
      await this.refreshRemoteProfiles();
      return status;
    } catch (err) {
      const msg = formatErr(err);
      this.globalError = msg;
      throw err;
    } finally {
      this.daemonSwitching = false;
    }
  }

  async switchToLocalDaemon(): Promise<ConnectionStatus> {
    this.daemonSwitching = true;
    this.handledDaemonChangedInListener = false;
    this.globalError = null;
    try {
      const status = await switchDaemonLocal();
      if (!this.handledDaemonChangedInListener) {
        await this.handleDaemonChanged(status);
      }
      return status;
    } catch (err) {
      const msg = formatErr(err);
      this.globalError = msg;
      throw err;
    } finally {
      this.daemonSwitching = false;
    }
  }

  private async handleDaemonChanged(status: ConnectionStatus): Promise<void> {
    this.hydratedTargetSig = targetSignature(status);
    this.resetDaemonBoundState();
    this.connection = status;
    if (status.connected) {
      this.globalError = null;
      await this.attachStreamAndHydrate();
    } else if (status.error) {
      this.globalError = status.error;
    }
  }

  private resetDaemonBoundState(): void {
    this.hasHydratedSessions = false;
    this.hasPrunedEmptySessions = false;
    this.draftExplicit = false;
    this.lastSeq = 0;
    this.globalError = null;

    this.workspaces = [];
    this.registeredWorkspaces = [];
    this.activeWorkspace = "";
    this.gitBranch = null;
    this.gitStatus = null;
    this.gitDiff = null;
    this.worktrees = [];
    this.worktreeItems = [];
    this.isGitRepo = false;
    this.workspaceFiles = [];
    this.workspaceFilesTruncated = false;
    this.workspaceFilesLoading = false;

    this.sessions = [];
    this.activeSessionId = null;
    this.draftWorktreePath = null;
    this.attachedFiles = [];
    this.timelines = {};
    this.activeTurns = {};
    this.agentTasks = {};
    this.contextUsage = {};
    this.usageSummary = null;
    this.sessionUsage = {};
    this.turnUsage = {};
    this.sessionDiffs = {};
    this.sessionCheckpoints = {};

    this.terminals = [];
    this.sideQuestions = {};
    this.orchestrationRuns = [];
    this.orchestrationDetails = {};
    this.selectedRunId = null;
    this.artifacts = [];
    this.artifactDocs = {};
    this.browserStates = {};
    this.embeddedLiveUrl = "";
    this.workbenchTabs = [{ id: "tab_launcher", kind: "launcher", title: "Workbench" }];
    this.activeWorkbenchTabId = "tab_launcher";
    this.activeView = "session";

    this.hwSnapshot = null;
    this.hwTelemetry = null;
    this.runtimeStatus = null;
    this.runtimeLogs = [];
    this.runtimes = [];
    this.installedModels = [];
    this.recommendedModels = [];
    this.downloads = {};
    this.providers = [];
    this.discoveredLocalServers = [];
    this.skills = [];
    this.mcpServers = [];
    this.lspServers = [];
    this.hooks = [];
    this.diagnostics = [];
    this.diagnosticsErrors = 0;
    this.diagnosticsWarnings = 0;
    this.doctorResult = null;
  }

  private async attachStreamAndHydrate(): Promise<void> {
    if (!this.eventStreamAttached) {
      await connectEventStream((ev) => this.handleEvent(ev));
      this.eventStreamAttached = true;
    }

    try {
      const wsList = await listWorkspaces();
      this.registeredWorkspaces = wsList.workspaces;
      if (wsList.active_root_path) {
        this.activeWorkspace = wsList.active_root_path;
        this.addWorkspace(wsList.active_root_path);
      } else if (this.activeWorkspace && this.connection.target_kind !== "remote") {
        const opened = await openWorkspace({ path: this.activeWorkspace }).catch(() => null);
        if (opened) {
          this.activeWorkspace = opened.workspace.root_path;
          await this.refreshWorkspaces();
        }
      } else if (wsList.workspaces.length > 0) {
        const first = wsList.workspaces.find((w) => w.exists);
        if (first) {
          const switched = await switchWorkspace({ workspaceId: first.id }).catch(() => null);
          if (switched) {
            this.activeWorkspace = switched.workspace.root_path;
          }
        }
      } else if (this.connection.target_kind === "remote") {
        this.activeWorkspace = "";
      }
      for (const w of this.registeredWorkspaces) {
        this.addWorkspace(w.root_path);
      }
    } catch {
      // Fall back to existing default workspace behavior
    }

    await Promise.all([
      this.pruneAndLoadSessions(),
      this.refreshTelemetry(),
      this.refreshPolicy(),
      this.refreshSkillsAndMcp(),
      this.refreshModelsAndRuntime(),
      this.refreshTerminals(),
      this.refreshLspAndHooks(),
      this.refreshOrchestrations(),
      this.refreshArtifacts(),
    ]);
    if (this.activeWorkspace) {
      await Promise.all([
        this.refreshGitState(this.activeWorkspace),
        this.refreshGitDiff(this.activeWorkspace),
      ]);
    }
    if (this.activeSessionId) {
      await Promise.all([
        this.loadSessionMessages(this.activeSessionId),
        this.refreshSessionDiff(this.activeSessionId),
        this.refreshCheckpoints(this.activeSessionId),
        this.refreshUsageSummary(this.activeSessionId),
        this.refreshBrowserState(this.activeSessionId),
      ]);
    } else {
      void this.refreshUsageSummary(null);
    }
  }

  async refreshTelemetry(): Promise<void> {
    if (!this.connection.connected) return;
    const [hw, rt, prov, routing, terms] = await Promise.allSettled([
      fetchHardwareSnapshot(),
      fetchRuntimeStatus(),
      fetchProviders(),
      fetchProviderRouting(),
      listTerminals(),
    ]);
    if (hw.status === "fulfilled") this.hwSnapshot = hw.value;
    if (rt.status === "fulfilled") this.runtimeStatus = rt.value;
    if (prov.status === "fulfilled") this.providers = prov.value;
    if (routing.status === "fulfilled") this.routingPolicy = routing.value;
    if (terms.status === "fulfilled") {
      this.terminals = terms.value.terminals;
      this.defaultIsolation = terms.value.default_isolation;
    }
  }

  async refreshLspAndHooks(workspaceOverride?: string): Promise<void> {
    if (!this.connection.connected) return;
    const ws = workspaceOverride ?? this.activeWorkspace;
    const [statusRes, hooksRes, diagRes] = await Promise.allSettled([
      fetchLspStatus(ws || undefined),
      fetchHooksList(ws || undefined),
      ws ? fetchLspDiagnostics(ws) : Promise.resolve(null),
    ]);
    if (statusRes.status === "fulfilled") {
      this.lspServers = statusRes.value.servers;
      this.diagnosticsErrors = statusRes.value.total_errors;
      this.diagnosticsWarnings = statusRes.value.total_warnings;
    }
    if (hooksRes.status === "fulfilled") {
      this.hooks = hooksRes.value.hooks;
    }
    if (diagRes.status === "fulfilled" && diagRes.value) {
      this.diagnostics = diagRes.value.diagnostics;
      this.diagnosticsErrors = diagRes.value.total_errors;
      this.diagnosticsWarnings = diagRes.value.total_warnings;
    }
  }

  async refreshPolicy(): Promise<void> {
    if (!this.connection.connected) return;
    try {
      const res = await fetchPolicy();
      this.autonomy = res.autonomy;
      this.policyRulesCount = res.rules_count;
    } catch {
      // Ignore transient errors
    }
  }

  async setAutonomy(level: AutonomyLevel): Promise<void> {
    this.autonomy = level;
    if (!this.connection.connected) return;
    try {
      const res = await setPolicy(level);
      this.autonomy = res.autonomy;
      this.policyRulesCount = res.rules_count;
    } catch (err) {
      this.globalError = formatErr(err);
    }
  }

  async refreshSkillsAndMcp(workspaceOverride?: string): Promise<void> {
    if (!this.connection.connected) return;
    const ws = (workspaceOverride ?? this.activeWorkspace) || undefined;
    const [sk, mcp] = await Promise.allSettled([fetchSkillsList(ws), fetchMcpList(ws)]);
    if (sk.status === "fulfilled") this.skills = sk.value;
    if (mcp.status === "fulfilled") this.mcpServers = mcp.value;
  }

  async reloadSkillsList(): Promise<void> {
    if (!this.connection.connected) return;
    const ws = this.activeWorkspace || undefined;
    const res = await reloadSkills(ws);
    this.skills = res.skills;
  }

  async saveSkill(params: {
    id?: string;
    name: string;
    description: string;
    scope: ConfigScope;
    triggers?: string[];
    body: string;
    enabled?: boolean;
  }): Promise<SkillDto> {
    const ws = this.activeWorkspace || undefined;
    const saved = await upsertSkill({ ...params, workspace: ws });
    this.skills = await fetchSkillsList(ws);
    return saved;
  }

  async toggleSkillEnabled(id: string, enabled: boolean, scope: ConfigScope): Promise<void> {
    if (!this.connection.connected) return;
    const ws = this.activeWorkspace || undefined;
    await toggleSkill({ id, enabled, scope, workspace: ws });
    this.skills = await fetchSkillsList(ws);
  }

  async deleteSkill(id: string, scope: ConfigScope): Promise<void> {
    if (!this.connection.connected) return;
    const ws = this.activeWorkspace || undefined;
    await removeSkill({ id, scope, workspace: ws });
    this.skills = await fetchSkillsList(ws);
  }

  async saveMcpServer(params: {
    name: string;
    scope: ConfigScope;
    transport: McpTransportKind;
    command?: string;
    args?: string[];
    env?: McpKeyValueInput[];
    url?: string;
    headers?: McpKeyValueInput[];
    enabled?: boolean;
  }): Promise<McpServerDto> {
    const ws = this.activeWorkspace || undefined;
    const saved = await upsertMcpServer({ ...params, workspace: ws });
    this.mcpServers = await fetchMcpList(ws);
    return saved;
  }

  async deleteMcpServer(name: string, scope?: ConfigScope): Promise<void> {
    if (!this.connection.connected) return;
    const ws = this.activeWorkspace || undefined;
    await removeMcpServer({ name, scope, workspace: ws });
    this.mcpServers = await fetchMcpList(ws);
  }

  async toggleMcp(name: string, enabled: boolean, scope?: ConfigScope): Promise<void> {
    if (!this.connection.connected) return;
    const ws = this.activeWorkspace || undefined;
    await toggleMcpServer({ name, enabled, scope, workspace: ws });
    this.mcpServers = await fetchMcpList(ws);
  }

  async testMcp(server: string): Promise<McpTestResult> {
    const ws = this.activeWorkspace || undefined;
    const res = await testMcpServer(server, ws);
    this.mcpServers = await fetchMcpList(ws);
    return res;
  }

  async reloadMcp(server?: string): Promise<void> {
    if (!this.connection.connected) return;
    const ws = this.activeWorkspace || undefined;
    this.mcpServers = await reloadMcpServers(server, ws);
  }

  async restartMcp(server: string): Promise<void> {
    if (!this.connection.connected) return;
    const ws = this.activeWorkspace || undefined;
    await restartMcpServer(server);
    this.mcpServers = await fetchMcpList(ws);
  }

  async refreshModelsAndRuntime(): Promise<void> {
    if (!this.connection.connected) return;
    const [rtList, installed, rec, dls, routing, prov] = await Promise.allSettled([
      fetchRuntimeList(),
      fetchInstalledModels(),
      fetchModelRecommendations(),
      fetchModelDownloads(),
      fetchProviderRouting(),
      fetchProviders(),
    ]);
    if (rtList.status === "fulfilled") this.runtimes = rtList.value;
    if (installed.status === "fulfilled") this.installedModels = installed.value;
    if (rec.status === "fulfilled") this.recommendedModels = rec.value;
    if (routing.status === "fulfilled") this.routingPolicy = routing.value;
    if (prov.status === "fulfilled") this.providers = prov.value;
    if (dls.status === "fulfilled") {
      const map: Record<string, DownloadStatusDto> = {};
      for (const d of dls.value) {
        map[d.download_id] = d;
      }
      this.downloads = map;
    }
  }

  async refreshRuntimeLogs(): Promise<void> {
    if (!this.connection.connected) return;
    try {
      this.runtimeLogs = await fetchRuntimeLogs();
    } catch {
      // Ignore
    }
  }

  async startLocalRuntime(params: {
    id: string;
    modelPath: string;
    binaryPath?: string;
    modelId?: string;
    ctxSize?: number;
    profile?: string;
  }): Promise<void> {
    this.globalError = null;
    try {
      this.runtimeStatus = await startRuntime(params);
      await Promise.all([this.refreshTelemetry(), this.refreshRuntimeLogs()]);
    } catch (err) {
      this.globalError = formatErr(err);
      await this.refreshRuntimeLogs();
      throw err;
    }
  }

  async stopLocalRuntime(): Promise<void> {
    this.globalError = null;
    await stopRuntime();
    await Promise.all([this.refreshTelemetry(), this.refreshRuntimeLogs()]);
  }

  async restartLocalRuntime(): Promise<void> {
    this.globalError = null;
    this.runtimeStatus = await restartRuntime();
    await Promise.all([this.refreshTelemetry(), this.refreshRuntimeLogs()]);
  }

  async startDownload(params: {
    repo: string;
    file: string;
    id?: string;
    quant?: string;
  }): Promise<void> {
    this.globalError = null;
    const res = await startModelDownload(params);
    this.downloads = {
      ...this.downloads,
      [res.download_id]: {
        download_id: res.download_id,
        repo: params.repo,
        file: params.file,
        dest_path: res.dest_path,
        bytes_done: 0,
        total_bytes: null,
        rate: 0,
        status: res.status,
        error: null,
      },
    };
  }

  async cancelDownload(downloadId: string): Promise<void> {
    await cancelModelDownload(downloadId);
    const cur = this.downloads[downloadId];
    if (cur) {
      this.downloads = {
        ...this.downloads,
        [downloadId]: { ...cur, status: "cancelled" },
      };
    }
  }

  async saveProvider(params: {
    id: string;
    kind: string;
    baseUrl?: string;
    apiKey?: string;
    isLocal: boolean;
    defaultModel?: string;
    models: string[];
    autoSync?: boolean;
  }): Promise<ProviderEndpointDto> {
    await this.ensureConnectedForAction();
    try {
      const ep = await upsertProvider(params);
      await this.refreshTelemetry();
      return ep;
    } catch (err) {
      await this.handleActionError(err);
      throw err;
    }
  }

  async deleteProvider(id: string): Promise<void> {
    await this.ensureConnectedForAction();
    try {
      await removeProvider(id);
      await this.refreshTelemetry();
    } catch (err) {
      await this.handleActionError(err);
      throw err;
    }
  }

  async syncProvider(id: string): Promise<ProviderSyncModelsResult> {
    await this.ensureConnectedForAction();
    try {
      const res = await syncProviderModels(id);
      await this.refreshTelemetry();
      return res;
    } catch (err) {
      await this.handleActionError(err);
      throw err;
    }
  }

  async probeProvider(id: string): Promise<ProviderTestResult> {
    await this.ensureConnectedForAction();
    try {
      const res = await testProvider(id);
      await this.refreshTelemetry();
      return res;
    } catch (err) {
      await this.handleActionError(err);
      throw err;
    }
  }

  async discoverLocalServers(): Promise<DiscoveredLocalServerDto[]> {
    if (!this.connection.connected) {
      const ok = await this.recoverConnection();
      if (!ok) return [];
    }
    this.scanningLocalServers = true;
    try {
      const servers = await discoverLocalProviders();
      this.discoveredLocalServers = servers;
      return servers;
    } catch (err) {
      await this.handleActionError(err);
      throw err;
    } finally {
      this.scanningLocalServers = false;
    }
  }

  async scanLocalModels(
    paths: string[] = [],
    includeDefaultDir = true,
  ): Promise<ModelScanLocalResult | null> {
    if (!this.connection.connected) {
      const ok = await this.recoverConnection();
      if (!ok) return null;
    }
    this.scanningLocalModels = true;
    try {
      const res = await scanLocalModels(paths, includeDefaultDir);
      this.installedModels = res.models;
      return res;
    } catch (err) {
      await this.handleActionError(err);
      throw err;
    } finally {
      this.scanningLocalModels = false;
    }
  }

  private async ensureConnectedForAction(): Promise<void> {
    if (this.connection.connected) return;
    const ok = await this.recoverConnection();
    if (!ok) {
      throw new Error(this.connection.error ?? "Not connected to axveld daemon.");
    }
  }

  private async handleActionError(err: unknown): Promise<void> {
    if (isConnectionError(err)) {
      const status = await getDaemonStatus().catch(() => this.connection);
      this.connection = status;
      this.globalError = formatErr(err);
    }
  }

  async addLocalModelFolder(): Promise<ModelScanLocalResult | null> {
    const folder = await pickModelFolder();
    if (!folder) return null;
    return this.scanLocalModels([folder], true);
  }

  async addLocalGgufFiles(): Promise<ModelScanLocalResult | null> {
    const files = await pickGgufFiles();
    if (files.length === 0) return null;
    return this.scanLocalModels(files, true);
  }

  async pickBinaryOverride(current?: string): Promise<string | null> {
    return pickRuntimeBinary(current || undefined);
  }

  async updateRoutingPolicy(policy: RoutingPolicyDto): Promise<void> {
    await setProviderRouting(policy);
    this.routingPolicy = policy;
  }

  async saveRoleMapping(planner: string, executor: string): Promise<void> {
    const role_map: Record<string, string> = {};
    if (planner.trim()) role_map.planner = planner.trim();
    if (executor.trim()) {
      role_map.executor = executor.trim();
      role_map.coder = executor.trim();
    }
    const policy: RoutingPolicyDto =
      Object.keys(role_map).length > 0 ? { role_map } : "prefer_local";
    await this.updateRoutingPolicy(policy);
  }

  recordRecentModel(spec: string): void {
    const trimmed = spec.trim();
    if (!trimmed || trimmed === "orchestrator") return;
    const next = [trimmed, ...this.recentModels.filter((m) => m !== trimmed)].slice(0, 5);
    this.recentModels = next;
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(RECENT_MODELS_STORAGE_KEY, JSON.stringify(next));
    }
  }

  async refreshUsageSummary(sessionIdOverride?: string | null, days = 7): Promise<void> {
    if (!this.connection.connected) return;
    const targetSessionId =
      sessionIdOverride === undefined ? this.activeSessionId : sessionIdOverride;
    this.usageLoading = true;
    try {
      const res = await fetchUsageSummary({
        sessionId: targetSessionId,
        days,
      });
      this.usageSummary = res;
      if (res.session) {
        this.sessionUsage = {
          ...this.sessionUsage,
          [res.session.session_id]: res.session,
        };
        if (res.session.turns.length > 0) {
          const nextTurns = { ...this.turnUsage };
          for (const t of res.session.turns) {
            nextTurns[t.turn_id] = t;
          }
          this.turnUsage = nextTurns;
        }
      }
    } catch {
      // Ignore transient usage fetch errors
    } finally {
      this.usageLoading = false;
    }
  }

  async setSessionProfile(profile: string | null): Promise<void> {
    this.draftProfile = profile;
    if (profile && profile !== "orchestrator") {
      this.recordRecentModel(profile);
    }
    const current = this.activeSession;
    if (!current || !this.connection.connected) return;
    const updated = await updateSession({
      sessionId: current.id,
      profile: profile ?? undefined,
      clearProfile: !profile,
    });
    this.sessions = this.sessions.map((s) => (s.id === updated.id ? updated : s));
  }

  async runDoctor(): Promise<void> {
    if (!this.connection.connected) return;
    try {
      this.doctorResult = await fetchDoctor();
    } catch {
      // Ignore transient errors inside modal diagnostics
    }
  }

  async refreshGitState(path: string): Promise<void> {
    if (!path) return;
    if (this.connection.connected) {
      try {
        const [status, wtRes] = await Promise.all([
          fetchGitStatus(path),
          listWorktrees(path).catch(() => null),
        ]);
        this.gitStatus = status;
        this.gitBranch = status.branch ?? null;
        this.isGitRepo = wtRes ? wtRes.is_git_repo : status.is_repo;
        if (wtRes) {
          this.worktreeItems = wtRes.worktrees;
        } else if (!status.is_repo) {
          this.worktreeItems = [];
        }
        if (status.is_repo) {
          this.worktrees = await fetchGitWorktrees(path).catch(() => []);
        } else {
          this.worktrees = [];
        }
        return;
      } catch {
        // Fallback to local branch read
      }
    }
    if (this.connection.target_kind === "remote") {
      this.gitBranch = null;
      return;
    }
    this.gitBranch = await getWorkspaceGitBranch(path).catch(() => null);
  }

  async refreshWorktrees(workspace?: string): Promise<void> {
    const ws = workspace ?? this.activeWorkspace;
    if (!ws || !this.connection.connected) {
      this.worktreeItems = [];
      this.isGitRepo = false;
      return;
    }
    try {
      const res = await listWorktrees(ws);
      this.isGitRepo = res.is_git_repo;
      this.worktreeItems = res.worktrees;
    } catch {
      // Ignore transient worktree list errors
    }
  }

  async refreshGitDiff(workspace?: string): Promise<void> {
    const ws = workspace ?? this.activeWorkspace;
    if (!ws || !this.connection.connected) return;
    try {
      this.gitDiff = await fetchGitDiff(ws);
    } catch {
      // Ignore transient git diff errors
    }
  }

  async refreshReviewDiff(): Promise<void> {
    await Promise.all([
      this.refreshGitDiff(),
      this.activeSessionId ? this.refreshSessionDiff(this.activeSessionId) : Promise.resolve(),
      this.activeWorkspace ? this.refreshGitState(this.activeWorkspace) : Promise.resolve(),
    ]);
  }

  async stageFiles(paths: string[], unstage = false): Promise<void> {
    if (!this.activeWorkspace || !this.connection.connected || paths.length === 0) return;
    const res = await stageGitFiles({
      workspace: this.activeWorkspace,
      paths,
      unstage,
      all: false,
    });
    this.gitStatus = res.status;
    await this.refreshReviewDiff();
  }

  async stageAllFiles(unstage = false): Promise<void> {
    if (!this.activeWorkspace || !this.connection.connected) return;
    const res = await stageGitFiles({
      workspace: this.activeWorkspace,
      paths: [],
      unstage,
      all: true,
    });
    this.gitStatus = res.status;
    await this.refreshReviewDiff();
  }

  async revertFile(path: string): Promise<void> {
    if (!this.activeWorkspace || !this.connection.connected || !path) return;
    const res = await revertGitFiles({
      workspace: this.activeWorkspace,
      paths: [path],
    });
    this.gitStatus = res.status;
    await this.refreshReviewDiff();
  }

  async commitChanges(
    message: string,
    stageAll = false,
  ): Promise<{ commit_oid: string; summary: string }> {
    if (!this.activeWorkspace || !this.connection.connected) {
      throw new Error("No active workspace or daemon connection.");
    }
    const res = await commitGitChanges({
      workspace: this.activeWorkspace,
      message,
      stageAll,
    });
    this.gitStatus = res.status;
    await this.refreshReviewDiff();
    return { commit_oid: res.commit_oid, summary: res.summary };
  }

  setSideQuestionProfile(tabId: string, profile: string | null): void {
    const cur = this.sideQuestions[tabId] ?? { messages: [], profile: null, busy: false };
    this.sideQuestions = {
      ...this.sideQuestions,
      [tabId]: { ...cur, profile },
    };
  }

  clearSideQuestion(tabId: string): void {
    const cur = this.sideQuestions[tabId] ?? { messages: [], profile: null, busy: false };
    this.sideQuestions = {
      ...this.sideQuestions,
      [tabId]: { ...cur, messages: [], busy: false },
    };
  }

  async sendSideQuestion(tabId: string, rawPrompt: string): Promise<void> {
    const prompt = rawPrompt.trim();
    if (!prompt) return;

    if (!this.connection.connected) {
      const ok = await this.recoverConnection();
      if (!ok) {
        const cur = this.sideQuestions[tabId] ?? { messages: [], profile: null, busy: false };
        this.sideQuestions = {
          ...this.sideQuestions,
          [tabId]: {
            ...cur,
            messages: [
              ...cur.messages,
              {
                id: uid("sq_err"),
                role: "error",
                content: this.connection.error ?? "Not connected to axveld daemon.",
                ts: new Date().toISOString(),
              },
            ],
          },
        };
        return;
      }
    }

    const cur = this.sideQuestions[tabId] ?? { messages: [], profile: null, busy: false };
    if (cur.busy) return;

    const history: SideQuestionMessage[] = cur.messages
      .filter((m): m is typeof m & { role: "user" | "assistant" } =>
        m.role === "user" || m.role === "assistant",
      )
      .map((m) => ({ role: m.role, content: m.content }));

    const userMsg = {
      id: uid("sq_u"),
      role: "user" as const,
      content: prompt,
      ts: new Date().toISOString(),
    };

    this.sideQuestions = {
      ...this.sideQuestions,
      [tabId]: {
        ...cur,
        busy: true,
        messages: [...cur.messages, userMsg],
      },
    };

    try {
      const profileToUse = cur.profile ?? this.selectedProfile ?? null;
      const res = await askSideQuestion({
        prompt,
        history,
        profile: profileToUse,
        workspace: this.activeWorkspace || null,
      });
      const latest = this.sideQuestions[tabId] ?? { messages: [userMsg], profile: cur.profile, busy: false };
      this.sideQuestions = {
        ...this.sideQuestions,
        [tabId]: {
          ...latest,
          busy: false,
          messages: [
            ...latest.messages,
            {
              id: uid("sq_a"),
              role: "assistant",
              content: res.answer,
              reasoning: res.reasoning ?? null,
              model: res.model,
              ts: new Date().toISOString(),
            },
          ],
        },
      };
    } catch (err) {
      const latest = this.sideQuestions[tabId] ?? { messages: [userMsg], profile: cur.profile, busy: false };
      this.sideQuestions = {
        ...this.sideQuestions,
        [tabId]: {
          ...latest,
          busy: false,
          messages: [
            ...latest.messages,
            {
              id: uid("sq_err"),
              role: "error",
              content: formatErr(err),
              ts: new Date().toISOString(),
            },
          ],
        },
      };
    }
  }

  async createNewWorktree(
    branch: string,
    baseRef?: string,
    switchNow = true,
  ): Promise<void> {
    if (!this.connection.connected || !this.activeWorkspace) return;
    const res = await createWorktree({
      workspace: this.activeWorkspace,
      branch,
      baseRef,
      switchNow,
    });
    await this.refreshWorkspaces();
    await this.refreshWorktrees(this.activeWorkspace);
    if (res.switched) {
      await this.applyWorkspaceSwitch(res.workspace.root_path);
    }
  }

  async removeExistingWorktree(
    worktreePath: string,
    force = false,
    deleteBranch = false,
  ): Promise<void> {
    if (!this.connection.connected || !this.activeWorkspace) return;
    const base = this.gitStatus?.repo_root ?? this.activeWorkspace;
    const wasActive = normalizePath(this.activeWorkspace) === normalizePath(worktreePath);
    await removeWorktree({
      workspace: base,
      path: worktreePath,
      force,
      deleteBranch,
    });
    if (
      this.draftWorktreePath &&
      normalizePath(this.draftWorktreePath) === normalizePath(worktreePath)
    ) {
      this.draftWorktreePath = null;
    }
    if (wasActive && base) {
      await this.applyWorkspaceSwitch(base);
    } else {
      await Promise.all([this.refreshWorkspaces(), this.refreshWorktrees(this.activeWorkspace)]);
    }
  }

  async refreshSessionDiff(sessionId?: string): Promise<void> {
    const sid = sessionId ?? this.activeSessionId;
    if (!sid || !this.connection.connected) return;
    try {
      const diff = await fetchCheckpointDiff({ sessionId: sid });
      this.sessionDiffs = { ...this.sessionDiffs, [sid]: diff };
    } catch {
      // Ignore transient diff fetch errors
    }
  }

  async refreshCheckpoints(sessionId?: string): Promise<void> {
    const sid = sessionId ?? this.activeSessionId;
    if (!sid || !this.connection.connected) return;
    try {
      const list = await fetchCheckpoints(sid);
      this.sessionCheckpoints = { ...this.sessionCheckpoints, [sid]: list };
    } catch {
      // Ignore
    }
  }

  async createManualCheckpoint(): Promise<void> {
    if (!this.activeSessionId || !this.connection.connected) return;
    await createCheckpoint(this.activeSessionId);
    await this.refreshCheckpoints(this.activeSessionId);
  }

  async rewindSession(checkpointId: string, scope: RewindScope): Promise<void> {
    if (!this.activeSessionId || !this.connection.connected) return;
    const sid = this.activeSessionId;
    await rewindTurn({ sessionId: sid, checkpointId, scope });
    await Promise.all([
      this.loadSessionMessages(sid, true),
      this.refreshCheckpoints(sid),
      this.refreshSessionDiff(sid),
      this.refreshGitState(this.activeWorkspace),
    ]);
  }

  async loadSessionMessages(sessionId: string, force = false): Promise<void> {
    if (!this.connection.connected) return;
    if (!force && (this.timelines[sessionId]?.length ?? 0) > 0) return;
    try {
      const rows = await fetchSessionMessages(sessionId);
      const items: TimelineItem[] = [];
      for (const row of rows) {
        const parts = row.content?.parts ?? [];
        const text = parts
          .filter((p) => p.type === "text" && typeof p.text === "string")
          .map((p) => p.text ?? "")
          .join("\n");
        if (row.role === "user") {
          if (text.trim()) {
            items.push({
              kind: "user",
              id: `msg_${row.seq}`,
              text,
              ts: new Date().toISOString(),
            });
          }
        } else if (row.role === "assistant") {
          if (text.trim()) {
            items.push({
              kind: "assistant",
              id: `msg_${row.seq}`,
              turnId: row.turn_id ?? undefined,
              text,
              reasoning: "",
              streaming: false,
              ts: new Date().toISOString(),
            });
          }
        }
      }
      this.timelines = { ...this.timelines, [sessionId]: items };
    } catch {
      // Ignore
    }
  }

  private async pruneAndLoadSessions(): Promise<void> {
    if (!this.hasPrunedEmptySessions) {
      this.hasPrunedEmptySessions = true;
      await pruneEmptySessions().catch(() => 0);
    }
    await this.loadSessions();
  }

  async loadSessions(): Promise<void> {
    if (!this.connection.connected) return;
    const list = await listSessions();
    this.sessions = list;

    for (const s of list) {
      this.addWorkspace(s.workspace_root);
    }

    if (!this.activeWorkspace && list.length > 0) {
      this.activeWorkspace = list[0].workspace_root;
      void this.refreshGitState(this.activeWorkspace);
    }

    if (this.activeSessionId && !list.some((s) => s.id === this.activeSessionId)) {
      this.activeSessionId = null;
    }

    if (!this.hasHydratedSessions && !this.activeSessionId && !this.draftExplicit) {
      const match = this.activeWorkspace
        ? (this.workspaceSessions[0] ?? null)
        : (list[0] ?? null);
      if (match) {
        this.activeSessionId = match.id;
        this.draftMode = toUiMode(match.mode);
      }
    }
    this.hasHydratedSessions = true;
  }

  private addWorkspace(path: string): void {
    const trimmed = path.trim();
    if (!trimmed) return;
    const norm = normalizePath(trimmed);
    if (!this.workspaces.some((w) => normalizePath(w) === norm)) {
      this.workspaces = [trimmed, ...this.workspaces];
    }
  }

  openWorkspaceSwitcher(): void {
    this.workspaceSwitcherOpen = true;
    void this.refreshWorkspaces();
  }

  closeWorkspaceSwitcher(): void {
    this.workspaceSwitcherOpen = false;
  }

  async refreshWorkspaces(): Promise<void> {
    if (!this.connection.connected) return;
    try {
      const res = await listWorkspaces();
      this.registeredWorkspaces = res.workspaces;
      for (const w of res.workspaces) {
        this.addWorkspace(w.root_path);
      }
      if (res.active_root_path && !this.activeWorkspace) {
        this.activeWorkspace = res.active_root_path;
      }
    } catch {
      // Ignore transient errors
    }
  }

  async openWorkspacePath(path: string): Promise<void> {
    const clean = path.trim();
    if (!clean) return;
    if (!this.connection.connected) {
      this.setActiveWorkspace(clean);
      return;
    }
    try {
      const res = await openWorkspace({ path: clean });
      await this.applyWorkspaceSwitch(res.workspace.root_path);
    } catch (err) {
      this.globalError = formatErr(err);
    }
  }

  async switchToWorkspace(target: { workspaceId?: string; path?: string }): Promise<void> {
    if (!this.connection.connected) {
      if (target.path) this.setActiveWorkspace(target.path);
      return;
    }
    try {
      const res = await switchWorkspace(target);
      await this.applyWorkspaceSwitch(res.workspace.root_path);
    } catch (err) {
      this.globalError = formatErr(err);
    }
  }

  async togglePinWorkspace(ws: WorkspaceSummaryDto): Promise<void> {
    if (!this.connection.connected) return;
    try {
      await pinWorkspace({ workspaceId: ws.id, pinned: !ws.pinned });
      await this.refreshWorkspaces();
    } catch (err) {
      this.globalError = formatErr(err);
    }
  }

  async removeRecentWorkspace(ws: WorkspaceSummaryDto): Promise<void> {
    if (!this.connection.connected) return;
    try {
      await removeWorkspace({ workspaceId: ws.id });
      const norm = normalizePath(ws.root_path);
      this.workspaces = this.workspaces.filter((p) => normalizePath(p) !== norm);
      await this.refreshWorkspaces();
    } catch (err) {
      this.globalError = formatErr(err);
    }
  }

  private async applyWorkspaceSwitch(rootPath: string, preserveSessionId?: string): Promise<void> {
    this.addWorkspace(rootPath);
    this.activeWorkspace = rootPath;
    this.draftWorktreePath = null;
    this.workspaceFiles = [];
    this.gitDiff = null;
    this.attachedFiles = [];

    await Promise.all([
      this.refreshWorkspaces(),
      this.loadSessions(),
      this.refreshWorkspaceFiles(),
      this.refreshGitState(rootPath),
      this.refreshGitDiff(rootPath),
      this.refreshLspAndHooks(rootPath),
      this.refreshSkillsAndMcp(rootPath),
    ]);

    const scoped = this.workspaceSessions;
    const kept =
      preserveSessionId && scoped.some((s) => s.id === preserveSessionId)
        ? scoped.find((s) => s.id === preserveSessionId) ?? null
        : (scoped[0] ?? null);

    this.activeSessionId = kept ? kept.id : null;
    if (kept) {
      this.draftMode = toUiMode(kept.mode);
      await Promise.all([
        this.loadSessionMessages(kept.id),
        this.refreshSessionDiff(kept.id),
        this.refreshCheckpoints(kept.id),
        this.refreshUsageSummary(kept.id),
        this.refreshArtifacts(),
        this.refreshBrowserState(kept.id),
      ]);
    } else {
      this.draftMode = "auto";
      await Promise.all([this.refreshUsageSummary(null), this.refreshArtifacts()]);
    }
  }

  setActiveWorkspace(path: string): void {
    if (this.connection.connected) {
      void this.openWorkspacePath(path);
      return;
    }
    this.addWorkspace(path);
    this.activeWorkspace = path;
    this.draftWorktreePath = null;
    this.workspaceFiles = [];
    void this.refreshGitState(path);
    void this.refreshGitDiff(path);
    void this.refreshLspAndHooks(path);
    void this.refreshSkillsAndMcp(path);
    if (this.activeSessionId === null) {
      return;
    }
    const first = this.workspaceSessions[0] ?? null;
    this.activeSessionId = first ? first.id : null;
    if (first) {
      this.draftMode = toUiMode(first.mode);
      void this.loadSessionMessages(first.id);
      void this.refreshSessionDiff(first.id);
      void this.refreshCheckpoints(first.id);
    } else {
      this.draftMode = "auto";
    }
  }

  async browseWorkspace(): Promise<void> {
    const picked = await pickWorkspaceDir(this.activeWorkspace || undefined);
    if (picked) {
      await this.openWorkspacePath(picked);
    }
  }

  async attachFile(): Promise<void> {
    const picked = await pickFileRef(this.activeWorkspace || undefined);
    if (picked) {
      this.attachFilePath(picked);
    }
  }

  attachFilePath(path: string): void {
    const clean = path.trim();
    if (clean && !this.attachedFiles.includes(clean)) {
      this.attachedFiles = [...this.attachedFiles, clean];
    }
  }

  removeAttachedFile(path: string): void {
    this.attachedFiles = this.attachedFiles.filter((f) => f !== path);
  }

  selectSession(sessionId: string): void {
    this.activeSessionId = sessionId;
    this.draftExplicit = false;
    this.draftWorktreePath = null;
    this.activeView = "session";
    const found = this.sessions.find((s) => s.id === sessionId);
    if (found) {
      const sameWs =
        this.activeWorkspace &&
        normalizePath(this.activeWorkspace) === normalizePath(found.workspace_root);
      if (!sameWs && this.connection.connected) {
        void switchWorkspace({ path: found.workspace_root })
          .then((res) => this.applyWorkspaceSwitch(res.workspace.root_path, sessionId))
          .catch(() => {});
        return;
      }
      this.activeWorkspace = found.workspace_root;
      void this.refreshGitState(found.workspace_root);
      this.draftMode = toUiMode(found.mode);
      void this.loadSessionMessages(sessionId);
      void this.refreshSessionDiff(sessionId);
      void this.refreshCheckpoints(sessionId);
      void this.refreshUsageSummary(sessionId);
      void this.refreshOrchestrations();
      void this.refreshArtifacts();
      void this.refreshBrowserState(sessionId);
    }
  }

  async refreshOrchestrations(): Promise<void> {
    if (!this.connection.connected) return;
    try {
      const res = await listOrchestrations(this.activeSessionId);
      this.orchestrationRuns = res.runs;
      this.applySlots(res.slots);
      if (!this.selectedRunId && res.runs.length > 0) {
        this.selectedRunId = res.runs[0].id;
      }
      if (this.selectedRunId && res.runs.some((r) => r.id === this.selectedRunId)) {
        await this.refreshOrchestrationDetail(this.selectedRunId);
      }
    } catch {
      /* ignore transient refresh failure */
    }
  }

  async refreshOrchestrationDetail(runId: string): Promise<OrchestratorGetResult | null> {
    if (!this.connection.connected) return null;
    try {
      const detail = await getOrchestration(runId);
      this.orchestrationDetails = { ...this.orchestrationDetails, [runId]: detail };
      this.applySlots(detail.slots);
      this.orchestrationRuns = this.orchestrationRuns.some((r) => r.id === runId)
        ? this.orchestrationRuns.map((r) => (r.id === runId ? detail.run : r))
        : [detail.run, ...this.orchestrationRuns];
      return detail;
    } catch {
      return null;
    }
  }

  async refreshArtifacts(runId?: string | null): Promise<void> {
    if (!this.connection.connected) return;
    try {
      const list = await listArtifacts({
        sessionId: runId ? null : this.activeSessionId,
        runId: runId ?? null,
      });
      this.artifacts = list;
    } catch {
      /* ignore transient refresh failure */
    }
  }

  async loadArtifact(artifactId: string, version?: number | null): Promise<ArtifactDocumentDto | null> {
    if (!this.connection.connected) return null;
    try {
      const doc = await getArtifact(artifactId, version);
      this.artifactDocs = { ...this.artifactDocs, [artifactId]: doc };
      this.workbenchTabs = this.workbenchTabs.map((t) =>
        t.kind === "artifact" && t.artifactId === artifactId
          ? { ...t, title: doc.title }
          : t,
      );
      return doc;
    } catch (err) {
      this.globalError = `Failed to load artifact: ${formatErr(err)}`;
      return null;
    }
  }

  async startOrchestrationRun(goal: string, autoApprovePlan: boolean): Promise<void> {
    const cleanGoal = goal.trim();
    if (!cleanGoal || !this.connection.connected || !this.activeWorkspace) return;
    this.orchestrationBusy = true;
    try {
      let sid = this.activeSessionId;
      if (!sid) {
        const created = await createSession({
          workspace: this.activeWorkspace,
          mode: "orchestrate",
          title: cleanGoal.slice(0, 48),
          profile: this.draftProfile ?? undefined,
        });
        this.sessions = [created, ...this.sessions];
        this.activeSessionId = created.id;
        this.draftExplicit = false;
        sid = created.id;
      }
      const res = await startOrchestration({
        sessionId: sid,
        workspace: this.activeWorkspace,
        goal: cleanGoal,
        autoApprovePlan,
      });
      this.applySlots(res.slots);
      this.selectedRunId = res.run.id;
      this.orchestrationRuns = [
        res.run,
        ...this.orchestrationRuns.filter((r) => r.id !== res.run.id),
      ];
      this.orchestrationDetails = {
        ...this.orchestrationDetails,
        [res.run.id]: {
          run: res.run,
          nodes: res.nodes,
          artifacts: [],
          slots: res.slots,
        },
      };
    } catch (err) {
      this.globalError = `Failed to start orchestration: ${formatErr(err)}`;
    } finally {
      this.orchestrationBusy = false;
    }
  }

  async approvePlan(runId: string): Promise<void> {
    if (!this.connection.connected) return;
    try {
      const res = await approveOrchestrationPlan(runId);
      this.applyOrchestratorRunResult(res);
      await this.refreshOrchestrationDetail(runId);
    } catch (err) {
      this.globalError = `Approve plan failed: ${formatErr(err)}`;
    }
  }

  async requestPlanChanges(runId: string, feedback: string): Promise<void> {
    const clean = feedback.trim();
    if (!clean || !this.connection.connected) return;
    try {
      const res = await requestOrchestrationPlanChanges(runId, clean);
      this.applyOrchestratorRunResult(res);
      await this.refreshOrchestrationDetail(runId);
    } catch (err) {
      this.globalError = `Request plan changes failed: ${formatErr(err)}`;
    }
  }

  async retryNode(runId: string, nodeId: string): Promise<void> {
    if (!this.connection.connected) return;
    try {
      const res = await retryOrchestrationNode(runId, nodeId);
      this.applyOrchestratorRunResult(res);
    } catch (err) {
      this.globalError = `Retry node failed: ${formatErr(err)}`;
    }
  }

  async cancelRun(runId: string): Promise<void> {
    if (!this.connection.connected) return;
    try {
      const res = await cancelOrchestration(runId);
      this.applySlots(res.slots);
      this.orchestrationRuns = this.orchestrationRuns.map((r) =>
        r.id === runId ? res.run : r,
      );
      await this.refreshOrchestrationDetail(runId);
    } catch (err) {
      this.globalError = `Cancel run failed: ${formatErr(err)}`;
    }
  }

  async addArtifactComment(params: {
    artifactId: string;
    version?: number | null;
    lineStart?: number | null;
    lineEnd?: number | null;
    section?: string | null;
    body: string;
  }): Promise<void> {
    if (!this.connection.connected || !params.body.trim()) return;
    try {
      await commentArtifact(params);
      await Promise.all([
        this.loadArtifact(params.artifactId, params.version ?? null),
        this.refreshArtifacts(),
      ]);
    } catch (err) {
      this.globalError = `Add comment failed: ${formatErr(err)}`;
    }
  }

  async toggleArtifactCommentResolved(
    artifactId: string,
    commentId: string,
    resolved: boolean,
    version?: number | null,
  ): Promise<void> {
    if (!this.connection.connected) return;
    try {
      await resolveArtifactComment(commentId, resolved);
      await Promise.all([
        this.loadArtifact(artifactId, version ?? null),
        this.refreshArtifacts(),
      ]);
    } catch (err) {
      this.globalError = `Update comment failed: ${formatErr(err)}`;
    }
  }

  async updateArtifactStatus(artifactId: string, status: ArtifactStatus): Promise<void> {
    if (!this.connection.connected) return;
    try {
      await setArtifactStatus(artifactId, status);
      await Promise.all([this.loadArtifact(artifactId), this.refreshArtifacts()]);
    } catch (err) {
      this.globalError = `Update artifact status failed: ${formatErr(err)}`;
    }
  }

  private applySlots(slots: SlotUtilizationDto | null | undefined): void {
    if (!slots) return;
    this.slotUtilization = {
      local_in_use: slots.local_in_use,
      local_max: slots.local_max,
      cloud_in_use: slots.cloud_in_use,
      cloud_max: slots.cloud_max,
    };
  }

  private applyOrchestratorRunResult(res: {
    run: OrchestrationRunDto;
    nodes: OrchestratorGetResult["nodes"];
    slots: SlotUtilizationDto;
  }): void {
    this.applySlots(res.slots);
    this.orchestrationRuns = this.orchestrationRuns.some((r) => r.id === res.run.id)
      ? this.orchestrationRuns.map((r) => (r.id === res.run.id ? res.run : r))
      : [res.run, ...this.orchestrationRuns];
    const prev = this.orchestrationDetails[res.run.id];
    this.orchestrationDetails = {
      ...this.orchestrationDetails,
      [res.run.id]: {
        run: res.run,
        nodes: res.nodes,
        artifacts: prev?.artifacts ?? [],
        slots: res.slots,
      },
    };
  }

  focusComposer(): void {
    this.composerFocusSeq += 1;
  }

  isSessionEmpty(sessionId: string): boolean {
    return (this.timelines[sessionId]?.length ?? 0) === 0 && !this.activeTurns[sessionId];
  }

  startNewSession(): void {
    this.activeView = "session";
    if (this.activeSessionId === null || this.isSessionEmpty(this.activeSessionId)) {
      this.focusComposer();
      return;
    }
    this.activeSessionId = null;
    this.draftExplicit = true;
    this.draftMode = "auto";
    this.draftWorktreePath = null;
    this.attachedFiles = [];
    this.focusComposer();
  }

  async renameActiveSession(title: string): Promise<void> {
    if (!this.activeSessionId || !title.trim()) return;
    const updated = await renameSession(this.activeSessionId, title.trim());
    this.sessions = this.sessions.map((s) => (s.id === updated.id ? updated : s));
  }

  async removeSession(sessionId: string): Promise<void> {
    await deleteSession(sessionId);
    this.sessions = this.sessions.filter((s) => s.id !== sessionId);
    this.pinnedSessionIds = this.pinnedSessionIds.filter((id) => id !== sessionId);
    const nextTimelines = { ...this.timelines };
    delete nextTimelines[sessionId];
    this.timelines = nextTimelines;

    const timer = this.browserRefreshTimers.get(sessionId);
    if (timer) {
      clearTimeout(timer);
      this.browserRefreshTimers.delete(sessionId);
    }
    if (sessionId in this.browserStates) {
      const nextBrowser = { ...this.browserStates };
      delete nextBrowser[sessionId];
      this.browserStates = nextBrowser;
    }

    if (this.activeSessionId === sessionId) {
      const fallback = this.workspaceSessions[0] ?? this.sessions[0] ?? null;
      this.activeSessionId = fallback ? fallback.id : null;
      if (fallback) {
        this.draftMode = toUiMode(fallback.mode);
      } else {
        this.draftMode = "auto";
      }
    }
  }

  async setMode(mode: "auto" | "plan"): Promise<void> {
    this.draftMode = mode;
    const current = this.activeSession;
    if (!current || toUiMode(current.mode) === mode || !this.connection.connected) return;

    const updated = await updateSession({
      sessionId: current.id,
      mode,
    });
    this.sessions = this.sessions.map((s) => (s.id === updated.id ? updated : s));
  }

  async sendMessage(rawText: string): Promise<boolean> {
    const text = rawText.trim();
    const files = [...this.attachedFiles];
    if ((!text && files.length === 0) || this.submittingTurn) return false;
    if (!this.connection.connected) {
      const ok = await this.recoverConnection();
      if (!ok) {
        this.globalError = this.connection.error ?? "Not connected to axveld daemon.";
        return false;
      }
    }

    this.submittingTurn = true;
    this.globalError = null;
    this.activeView = "session";

    let createdDraftSession: SessionSummary | null = null;
    let session = this.activeSession;
    let sessionId: string | null = session?.id ?? null;
    let optimisticUserId: string | null = null;

    try {
      if (!session) {
        const ws =
          this.draftWorktreePath ||
          this.activeWorkspace ||
          (this.connection.target_kind === "remote" ? "" : await getDefaultWorkspaceDir());
        const initialTitle = deriveSessionTitle(text, files);
        const created = await createSession({
          workspace: ws,
          mode: this.draftMode,
          title: initialTitle,
          profile: this.draftProfile ?? undefined,
        });
        createdDraftSession = created;
        this.addWorkspace(created.workspace_root);
        this.activeWorkspace = created.workspace_root;
        this.draftWorktreePath = null;
        this.draftExplicit = false;
        void this.refreshGitState(created.workspace_root);
        this.sessions = [created, ...this.sessions];
        this.activeSessionId = created.id;
        this.draftMode = toUiMode(created.mode);
        this.timelines = { ...this.timelines, [created.id]: [] };
        session = created;
        sessionId = created.id;
      }

      const targetSessionId = session.id;
      optimisticUserId = uid("usr");
      this.appendTimelineItem(targetSessionId, {
        kind: "user",
        id: optimisticUserId,
        text,
        files: files.length > 0 ? files : undefined,
        ts: new Date().toISOString(),
      });

      const parts: ContentPart[] = [];
      for (const path of files) {
        parts.push({ type: "file_ref", path });
      }
      if (text) {
        parts.push({ type: "text", text });
      }

      const res = await submitTurn(targetSessionId, parts);
      this.attachedFiles = [];
      this.activeTurns = { ...this.activeTurns, [targetSessionId]: res.turn_id };
      return true;
    } catch (err) {
      await this.handleActionError(err);
      this.globalError = formatErr(err);

      if (sessionId && optimisticUserId) {
        const currentItems = this.timelines[sessionId] ?? [];
        this.timelines = {
          ...this.timelines,
          [sessionId]: currentItems.filter((item) => item.id !== optimisticUserId),
        };
      }

      if (createdDraftSession) {
        const createdId = createdDraftSession.id;
        this.sessions = this.sessions.filter((s) => s.id !== createdId);
        const nextTimelines = { ...this.timelines };
        delete nextTimelines[createdId];
        this.timelines = nextTimelines;
        if (this.activeSessionId === createdId) {
          this.activeSessionId = null;
          this.draftExplicit = true;
        }
        void deleteSession(createdId).catch(() => {});
      }

      return false;
    } finally {
      this.submittingTurn = false;
    }
  }

  async stopActiveTurn(): Promise<void> {
    if (!this.activeSessionId) return;
    const turnId = this.activeTurns[this.activeSessionId] ?? undefined;
    try {
      await cancelTurn(this.activeSessionId, turnId);
    } catch (err) {
      this.globalError = formatErr(err);
    }
  }

  private patchBrowserState(
    sessionId: string,
    updater: (prev: BrowserSessionState) => BrowserSessionState,
  ): void {
    const prev = this.browserStates[sessionId] ?? defaultBrowserState();
    this.browserStates = {
      ...this.browserStates,
      [sessionId]: updater(prev),
    };
  }

  private async ensureBrowserSessionId(): Promise<string> {
    if (this.activeSessionId) return this.activeSessionId;
    const ws =
      this.draftWorktreePath ||
      this.activeWorkspace ||
      (this.connection.target_kind === "remote" ? "" : await getDefaultWorkspaceDir());
    const created = await createSession({
      workspace: ws,
      mode: this.draftMode,
      title: "Browser session",
      profile: this.draftProfile ?? undefined,
    });
    this.addWorkspace(created.workspace_root);
    this.activeWorkspace = created.workspace_root;
    this.draftWorktreePath = null;
    this.draftExplicit = false;
    void this.refreshGitState(created.workspace_root);
    this.sessions = [created, ...this.sessions];
    this.activeSessionId = created.id;
    this.draftMode = toUiMode(created.mode);
    this.timelines = { ...this.timelines, [created.id]: [] };
    return created.id;
  }

  private scheduleBrowserVisualRefresh(sessionId: string): void {
    const existing = this.browserRefreshTimers.get(sessionId);
    if (existing) {
      clearTimeout(existing);
    }
    const timer = setTimeout(() => {
      this.browserRefreshTimers.delete(sessionId);
      const current = this.browserStates[sessionId];
      if (!current?.active || !current.cdpActive || !this.connection.connected) return;
      if (this.browserViewMode === "agent") {
        void this.refreshBrowserScreenshot(sessionId);
      } else if (this.browserViewMode === "dom") {
        void this.refreshBrowserSnapshot(sessionId);
      }
    }, 200);
    this.browserRefreshTimers.set(sessionId, timer);
  }

  private isExternalLiveUnattached(state: BrowserSessionState): boolean {
    if (this.browserViewMode !== "live" || !state.active || !state.url) {
      return false;
    }
    if (isAutoSyncLocalDevUrl(state.url)) {
      return false;
    }
    return !state.cdpActive || !urlsHaveSameTarget(state.url, state.cdpSyncedUrl);
  }

  private handleEmbeddedBrowserEvent(ev: EmbeddedBrowserEventDto): void {
    const key = this.currentBrowserKey;
    this.embeddedLiveUrl = ev.active ? ev.url : "";
    // Incoming native WebView2 events ONLY update reactive display state and never trigger
    // any navigation or CDP RPC calls.
    this.patchBrowserState(key, (prev) => {
      const nextUrl = ev.active ? ev.url || prev.url : prev.cdpActive ? prev.url : "";
      const clearStaleCdp =
        this.browserViewMode === "live" &&
        ev.active &&
        Boolean(nextUrl) &&
        !isAutoSyncLocalDevUrl(nextUrl) &&
        (!prev.cdpActive || !urlsHaveSameTarget(nextUrl, prev.cdpSyncedUrl));
      return {
        ...prev,
        active: ev.active || prev.cdpActive,
        url: nextUrl,
        title: ev.active ? ev.title || prev.title : prev.cdpActive ? prev.title : "",
        loading: ev.active ? ev.loading : false,
        canGoBack: this.browserViewMode === "live" ? ev.can_go_back : prev.canGoBack,
        canGoForward: this.browserViewMode === "live" ? ev.can_go_forward : prev.canGoForward,
        consoleEntries: clearStaleCdp ? [] : prev.consoleEntries,
        networkEntries: clearStaleCdp ? [] : prev.networkEntries,
        consoleErrorCount: clearStaleCdp ? 0 : prev.consoleErrorCount,
        networkErrorCount: clearStaleCdp ? 0 : prev.networkErrorCount,
        cdpError: clearStaleCdp ? null : prev.cdpError,
        screenshotDataUrl: clearStaleCdp ? null : prev.screenshotDataUrl,
        snapshot: clearStaleCdp ? null : prev.snapshot,
      };
    });
  }

  private async syncBrowserCdp(
    sid: string,
    url: string,
    silentInLive: boolean,
  ): Promise<void> {
    if (this.cdpSyncingUrls.get(sid) === url) {
      return;
    }
    this.cdpSyncingUrls.set(sid, url);
    const current = this.browserStates[sid] ?? defaultBrowserState();
    this.patchBrowserState(sid, (prev) => ({
      ...prev,
      cdpSyncing: true,
      cdpError: null,
    }));
    try {
      const res = current.cdpActive
        ? await browserNavigate({ sessionId: sid, url, userInitiated: true })
        : await browserOpen({ sessionId: sid, url, userInitiated: true });
      const syncedUrl = res.page.url || url;
      this.cdpSyncedUrls.set(sid, syncedUrl);
      this.patchBrowserState(sid, (prev) => ({
        ...prev,
        active: true,
        cdpActive: true,
        cdpSyncedUrl: syncedUrl,
        cdpSyncing: false,
        cdpError: null,
        url: this.browserViewMode === "live" && prev.url ? prev.url : res.page.url,
        title: this.browserViewMode === "live" && prev.title ? prev.title : res.page.title,
        viewport: res.page.viewport,
        canGoBack:
          this.browserViewMode === "live" ? prev.canGoBack : Boolean(res.page.can_go_back),
        canGoForward:
          this.browserViewMode === "live" ? prev.canGoForward : Boolean(res.page.can_go_forward),
        loading: this.browserViewMode === "live" ? prev.loading : false,
        error: null,
      }));
      const tasks: Promise<void>[] = [this.refreshBrowserLogs(sid)];
      if (this.browserViewMode === "agent") {
        tasks.push(this.refreshBrowserScreenshot(sid));
      } else if (this.browserViewMode === "dom") {
        tasks.push(this.refreshBrowserSnapshot(sid));
      }
      await Promise.allSettled(tasks);
    } catch (err) {
      const msg = formatErr(err);
      this.cdpSyncedUrls.set(sid, url);
      const suppressTopError = silentInLive || this.browserViewMode === "live";
      this.patchBrowserState(sid, (prev) => ({
        ...prev,
        cdpActive: false,
        cdpSyncing: false,
        cdpError: msg,
        loading: this.browserViewMode === "live" ? prev.loading : false,
        error: suppressTopError ? prev.error : msg,
      }));
    } finally {
      if (this.cdpSyncingUrls.get(sid) === url) {
        this.cdpSyncingUrls.delete(sid);
      }
    }
  }

  async setBrowserViewMode(mode: BrowserViewMode): Promise<void> {
    this.browserViewMode = mode;
    if (mode === "live") {
      return;
    }
    const activeState = this.activeBrowserState;
    const prevKey = this.currentBrowserKey;
    if (!activeState.active || !activeState.url || !this.connection.connected) {
      return;
    }
    const sid = await this.ensureBrowserSessionId();
    if (sid !== prevKey && !this.browserStates[sid]?.active) {
      this.patchBrowserState(sid, (prev) => ({
        ...prev,
        active: true,
        url: activeState.url,
        title: activeState.title,
        canGoBack: activeState.canGoBack,
        canGoForward: activeState.canGoForward,
      }));
    }
    if (
      !this.browserStates[sid]?.cdpActive ||
      !urlsHaveSameTarget(activeState.url, this.cdpSyncedUrls.get(sid) ?? null)
    ) {
      await this.syncBrowserCdp(sid, activeState.url, true);
      return;
    }
    if (mode === "dom") {
      await this.refreshBrowserSnapshot(sid);
    } else {
      await this.refreshBrowserScreenshot(sid);
    }
  }

  async refreshBrowserState(sessionId?: string): Promise<void> {
    const sid = sessionId ?? this.activeSessionId;
    if (!sid || !this.connection.connected) return;
    try {
      const status = await browserStatus(sid);
      const prevSnapshot = this.browserStates[sid];
      const keepLive = this.browserViewMode === "live" && Boolean(prevSnapshot?.active);
      const suppressExternal =
        keepLive &&
        Boolean(prevSnapshot?.url) &&
        !isAutoSyncLocalDevUrl(prevSnapshot.url) &&
        (!status.active || !urlsHaveSameTarget(prevSnapshot.url, status.url ?? null));

      this.patchBrowserState(sid, (prev) => ({
        ...prev,
        active: status.active || (this.browserViewMode === "live" && prev.active),
        cdpActive: status.active,
        cdpSyncedUrl: status.active ? (status.url ?? prev.cdpSyncedUrl) : null,
        url:
          this.browserViewMode === "live" && prev.active && prev.url
            ? prev.url
            : (status.url ?? (status.active ? prev.url : "")),
        title:
          this.browserViewMode === "live" && prev.active && prev.title
            ? prev.title
            : (status.title ?? (status.active ? prev.title : "")),
        canGoBack:
          this.browserViewMode === "live" && prev.active
            ? prev.canGoBack
            : Boolean(status.can_go_back),
        canGoForward:
          this.browserViewMode === "live" && prev.active
            ? prev.canGoForward
            : Boolean(status.can_go_forward),
        consoleEntries: suppressExternal ? [] : prev.consoleEntries,
        networkEntries: suppressExternal ? [] : prev.networkEntries,
        consoleErrorCount: suppressExternal ? 0 : status.console_errors,
        networkErrorCount: suppressExternal ? 0 : status.network_errors,
        screenshotDataUrl: !suppressExternal && status.active ? prev.screenshotDataUrl : null,
        snapshot: !suppressExternal && status.active ? prev.snapshot : null,
      }));
      if (status.active && !suppressExternal) {
        const tasks: Promise<void>[] = [this.refreshBrowserLogs(sid)];
        if (this.browserViewMode === "agent") {
          tasks.push(this.refreshBrowserScreenshot(sid));
        }
        await Promise.allSettled(tasks);
      }
    } catch {
      // Ignore transient browser status errors
    }
  }

  async refreshBrowserScreenshot(sessionId?: string, fullPage = false): Promise<void> {
    const sid = sessionId ?? this.activeSessionId;
    if (!sid || !this.connection.connected) return;
    try {
      const res = await browserScreenshot(sid, fullPage);
      const mime = res.mime || "image/png";
      this.patchBrowserState(sid, (prev) => ({
        ...prev,
        screenshotDataUrl: `data:${mime};base64,${res.data_base64}`,
        viewport: { width: res.width, height: res.height },
      }));
    } catch (err) {
      this.patchBrowserState(sid, (prev) => ({
        ...prev,
        error: formatErr(err),
      }));
    }
  }

  async refreshBrowserSnapshot(sessionId?: string): Promise<void> {
    const sid = sessionId ?? this.activeSessionId;
    if (!sid || !this.connection.connected) return;
    try {
      const snap = await browserSnapshot(sid);
      this.patchBrowserState(sid, (prev) => ({
        ...prev,
        url: snap.url || prev.url,
        title: snap.title || prev.title,
        snapshot: snap,
      }));
    } catch (err) {
      this.patchBrowserState(sid, (prev) => ({
        ...prev,
        error: formatErr(err),
      }));
    }
  }

  async refreshBrowserLogs(sessionId?: string): Promise<void> {
    const sid = sessionId ?? this.activeSessionId;
    if (!sid || !this.connection.connected) return;
    const [conRes, netRes] = await Promise.allSettled([
      browserConsole(sid, MAX_BROWSER_LOG_ENTRIES),
      browserNetwork(sid, { limit: MAX_BROWSER_LOG_ENTRIES }),
    ]);
    this.patchBrowserState(sid, (prev) => {
      const consoleEntries =
        conRes.status === "fulfilled"
          ? conRes.value.entries.slice(-MAX_BROWSER_LOG_ENTRIES)
          : prev.consoleEntries;
      const networkEntries =
        netRes.status === "fulfilled"
          ? netRes.value.entries.slice(-MAX_BROWSER_LOG_ENTRIES)
          : prev.networkEntries;
      return {
        ...prev,
        consoleEntries,
        networkEntries,
        consoleErrorCount:
          conRes.status === "fulfilled"
            ? consoleEntries.filter((e) => e.is_error).length
            : prev.consoleErrorCount,
        networkErrorCount:
          netRes.status === "fulfilled"
            ? countNetworkErrors(networkEntries)
            : prev.networkErrorCount,
      };
    });
  }

  async openOrNavigateBrowser(
    rawUrl: string,
    bounds?: { x: number; y: number; width: number; height: number },
  ): Promise<void> {
    const url = normalizeBrowserUrl(rawUrl);
    if (this.browserViewMode === "live" && isTauriRuntime()) {
      const key = this.currentBrowserKey;
      const autoSyncCdp = isAutoSyncLocalDevUrl(url);
      this.patchBrowserState(key, (prev) => ({
        ...prev,
        active: true,
        url,
        loading: true,
        error: null,
        cdpError: null,
        consoleEntries: autoSyncCdp ? prev.consoleEntries : [],
        networkEntries: autoSyncCdp ? prev.networkEntries : [],
        consoleErrorCount: autoSyncCdp ? prev.consoleErrorCount : 0,
        networkErrorCount: autoSyncCdp ? prev.networkErrorCount : 0,
        screenshotDataUrl: autoSyncCdp ? prev.screenshotDataUrl : null,
        snapshot: autoSyncCdp ? prev.snapshot : null,
      }));
      if (bounds) {
        this.pendingLiveNav = null;
        this.embeddedLiveUrl = url;
        try {
          const ev = await embeddedBrowserOpen({ url, ...bounds });
          if (ev) {
            this.handleEmbeddedBrowserEvent(ev);
          }
        } catch (err) {
          this.embeddedLiveUrl = "";
          this.patchBrowserState(key, (prev) => ({
            ...prev,
            loading: false,
            error: formatErr(err),
          }));
        }
      } else {
        this.pendingLiveNav = { url, nonce: ++this.pendingLiveNavSeq };
      }
      if (autoSyncCdp && this.connection.connected && this.activeSessionId) {
        void this.syncBrowserCdp(this.activeSessionId, url, true);
      }
      return;
    }

    await this.ensureConnectedForAction();
    const sid = await this.ensureBrowserSessionId();
    this.patchBrowserState(sid, (prev) => ({
      ...prev,
      loading: true,
      error: null,
      cdpError: null,
    }));
    await this.syncBrowserCdp(sid, url, false);
  }

  async runBrowserNav(action: "back" | "forward" | "reload"): Promise<void> {
    if (this.browserViewMode === "live" && isTauriRuntime()) {
      const key = this.currentBrowserKey;
      try {
        await embeddedBrowserNav(action);
      } catch (err) {
        this.patchBrowserState(key, (prev) => ({
          ...prev,
          error: formatErr(err),
        }));
      }
      return;
    }
    await this.runBrowserAction(action);
  }

  async runBrowserAction(
    action: BrowserActionKind,
    opts?: { selector?: string; text?: string; submit?: boolean; script?: string },
  ): Promise<void> {
    if (!this.activeSessionId) return;
    const sid = this.activeSessionId;
    await this.ensureConnectedForAction();
    this.patchBrowserState(sid, (prev) => ({
      ...prev,
      loading: true,
      error: null,
    }));
    try {
      const res = await browserAction({
        sessionId: sid,
        action,
        selector: opts?.selector,
        text: opts?.text,
        submit: opts?.submit,
        script: opts?.script,
      });
      this.cdpSyncedUrls.set(sid, res.page.url);
      this.patchBrowserState(sid, (prev) => ({
        ...prev,
        active: true,
        cdpActive: true,
        cdpSyncedUrl: res.page.url,
        cdpError: null,
        url: res.page.url,
        title: res.page.title,
        viewport: res.page.viewport,
        canGoBack: Boolean(res.page.can_go_back),
        canGoForward: Boolean(res.page.can_go_forward),
        loading: false,
        error: null,
      }));
      const tasks: Promise<void>[] = [this.refreshBrowserLogs(sid)];
      if (this.browserViewMode === "agent") {
        tasks.push(this.refreshBrowserScreenshot(sid));
      } else if (this.browserViewMode === "dom") {
        tasks.push(this.refreshBrowserSnapshot(sid));
      }
      await Promise.allSettled(tasks);
    } catch (err) {
      await this.handleActionError(err);
      this.patchBrowserState(sid, (prev) => ({
        ...prev,
        loading: false,
        error: formatErr(err),
      }));
    }
  }

  async closeBrowserSession(): Promise<void> {
    const key = this.currentBrowserKey;
    const sid = this.activeSessionId;
    if (sid) {
      const timer = this.browserRefreshTimers.get(sid);
      if (timer) {
        clearTimeout(timer);
        this.browserRefreshTimers.delete(sid);
      }
    }
    this.patchBrowserState(key, (prev) => ({
      ...prev,
      loading: true,
      error: null,
    }));
    try {
      this.pendingLiveNav = null;
      if (isTauriRuntime()) {
        await embeddedBrowserClose();
      }
      this.embeddedLiveUrl = "";
      if (sid && this.connection.connected && this.browserStates[sid]?.cdpActive) {
        await browserClose(sid);
      }
      if (sid) {
        this.cdpSyncedUrls.delete(sid);
      }
      this.browserStates = {
        ...this.browserStates,
        [key]: defaultBrowserState(),
      };
    } catch (err) {
      this.patchBrowserState(key, (prev) => ({
        ...prev,
        loading: false,
        error: formatErr(err),
      }));
    }
  }

  clearBrowserLogs(kind: "console" | "network" | "all"): void {
    const sid = this.currentBrowserKey;
    this.patchBrowserState(sid, (prev) => ({
      ...prev,
      consoleEntries: kind === "console" || kind === "all" ? [] : prev.consoleEntries,
      consoleErrorCount:
        kind === "console" || kind === "all" ? 0 : prev.consoleErrorCount,
      networkEntries: kind === "network" || kind === "all" ? [] : prev.networkEntries,
      networkErrorCount:
        kind === "network" || kind === "all" ? 0 : prev.networkErrorCount,
    }));
  }

  dismissBrowserError(): void {
    const sid = this.currentBrowserKey;
    this.patchBrowserState(sid, (prev) => ({
      ...prev,
      error: null,
    }));
  }

  async resolveApproval(
    sessionId: string,
    requestId: string,
    decision: ApprovalDecision,
    scope: ApprovalScope,
  ): Promise<void> {
    this.updateApprovalItem(sessionId, requestId, (item) => ({
      ...item,
      submitting: true,
    }));

    try {
      await respondApproval({ requestId, decision, scope });
      this.updateApprovalItem(sessionId, requestId, (item) => ({
        ...item,
        submitting: false,
        resolution: { decision, scope },
      }));
    } catch (err) {
      this.updateApprovalItem(sessionId, requestId, (item) => ({
        ...item,
        submitting: false,
      }));
      this.appendTimelineItem(sessionId, {
        kind: "notice",
        id: uid("err"),
        level: "error",
        message: `Approval response failed: ${formatErr(err)}`,
        ts: new Date().toISOString(),
      });
    }
  }

  private handleEvent(ev: EventEnvelope): void {
    if (ev.seq > this.lastSeq) {
      this.lastSeq = ev.seq;
    }

    if (ev.topic === "hw.telemetry") {
      this.hwTelemetry = ev.data as HardwareTelemetry;
      return;
    }

    if (ev.topic === "download.progress") {
      const d = ev.data as DownloadProgressData;
      const existing = this.downloads[d.download_id];
      this.downloads = {
        ...this.downloads,
        [d.download_id]: {
          download_id: d.download_id,
          repo: d.repo || existing?.repo || "",
          file: d.file || existing?.file || "",
          dest_path: existing?.dest_path ?? "",
          bytes_done: d.bytes,
          total_bytes: d.total ?? existing?.total_bytes ?? null,
          rate: d.rate,
          status: d.status || "downloading",
          error: d.error ?? null,
        },
      };
      if (d.status === "completed") {
        void this.refreshModelsAndRuntime();
      }
      return;
    }

    if (ev.topic === "runtime.log") {
      const log = ev.data as RuntimeLogData;
      this.runtimeLogs = [...this.runtimeLogs.slice(-499), log.line];
      return;
    }

    if (ev.topic === "runtime.state") {
      const data = ev.data as RuntimeStateData;
      this.runtimeStatus = {
        state: data.state,
        detail: data.detail ?? null,
        base_url:
          data.state === "ready" ? (data.detail ?? this.runtimeStatus?.base_url ?? null) : null,
        port: this.runtimeStatus?.port ?? null,
        effective_kv_profile: this.runtimeStatus?.effective_kv_profile ?? null,
        active_runtime_id: data.runtime_id,
        active_model_id: this.runtimeStatus?.active_model_id ?? null,
        active_model_path: this.runtimeStatus?.active_model_path ?? null,
      };
      void this.refreshTelemetry();
      return;
    }

    if (ev.topic === "terminal.output") {
      const data = ev.data as TerminalOutputData;
      const listeners = this.terminalOutputListeners.get(data.id);
      if (listeners && listeners.size > 0) {
        const bytes = base64ToBytes(data.data_b64);
        for (const cb of listeners) {
          cb(bytes);
        }
      }
      return;
    }

    if (ev.topic === "terminal.exit") {
      const data = ev.data as TerminalExitData;
      this.terminals = this.terminals.map((t) =>
        t.id === data.id
          ? {
              ...t,
              running: false,
              exit_code: data.exit_code ?? t.exit_code ?? null,
              exited_at: ev.ts,
            }
          : t,
      );
      return;
    }

    if (ev.topic === "workspace.changed") {
      const data = ev.data as WorkspaceChangedData;
      const alreadyActive =
        this.activeWorkspace && normalizePath(this.activeWorkspace) === normalizePath(data.root_path);
      if (!alreadyActive) {
        void this.applyWorkspaceSwitch(data.root_path, this.activeSessionId ?? undefined);
      } else {
        void this.refreshWorkspaces();
      }
      return;
    }

    if (ev.topic === "diagnostics.updated") {
      const data = ev.data as DiagnosticsUpdatedData;
      if (data.path) {
        const normTarget = normalizePath(data.path);
        const others = this.diagnostics.filter((d) => normalizePath(d.file) !== normTarget);
        this.diagnostics = [...others, ...data.diagnostics];
      } else {
        this.diagnostics = data.diagnostics;
      }
      this.diagnosticsErrors = data.total_errors;
      this.diagnosticsWarnings = data.total_warnings;
      void this.refreshLspAndHooks(data.workspace);
      return;
    }

    if (ev.topic === "browser.updated") {
      const data = ev.data as BrowserUpdatedData;
      const sid = ev.session_id ?? data.session_id;
      if (!sid) return;
      if (data.active && data.url) {
        this.cdpSyncedUrls.set(sid, data.url);
      } else if (!data.active) {
        this.cdpSyncedUrls.delete(sid);
      }
      const prevState = this.browserStates[sid];
      const keepLive = this.browserViewMode === "live" && Boolean(prevState?.active);
      const suppressExternal =
        keepLive &&
        Boolean(prevState?.url) &&
        !isAutoSyncLocalDevUrl(prevState.url) &&
        (!data.active || !urlsHaveSameTarget(prevState.url, data.url ?? null));

      this.patchBrowserState(sid, (prev) => ({
        ...prev,
        active: data.active || (this.browserViewMode === "live" && prev.active),
        cdpActive: data.active,
        cdpSyncedUrl: data.active ? (data.url ?? prev.cdpSyncedUrl) : null,
        url:
          keepLive && prev.url
            ? prev.url
            : (data.url ?? (data.active ? prev.url : prev.active ? prev.url : "")),
        title:
          keepLive && prev.title
            ? prev.title
            : (data.title ?? (data.active ? prev.title : prev.active ? prev.title : "")),
        canGoBack: keepLive ? prev.canGoBack : Boolean(data.can_go_back),
        canGoForward: keepLive ? prev.canGoForward : Boolean(data.can_go_forward),
        consoleEntries: suppressExternal ? [] : prev.consoleEntries,
        networkEntries: suppressExternal ? [] : prev.networkEntries,
        consoleErrorCount: suppressExternal ? 0 : data.console_errors,
        networkErrorCount: suppressExternal ? 0 : data.network_errors,
        loading: keepLive ? prev.loading : false,
        error: null,
        screenshotDataUrl: !suppressExternal && data.active ? prev.screenshotDataUrl : null,
        snapshot: !suppressExternal && data.active ? prev.snapshot : null,
      }));
      if (
        data.active &&
        !suppressExternal &&
        this.workbenchTabs.some((t) => t.kind === "browser")
      ) {
        this.scheduleBrowserVisualRefresh(sid);
      }
      return;
    }

    if (ev.topic === "browser.console_entry") {
      const data = ev.data as BrowserConsoleEntryData;
      const sid = ev.session_id ?? data.session_id;
      if (!sid) return;
      this.patchBrowserState(sid, (prev) => {
        if (this.isExternalLiveUnattached(prev)) {
          return prev;
        }
        const consoleEntries = [...prev.consoleEntries, data.entry].slice(
          -MAX_BROWSER_LOG_ENTRIES,
        );
        return {
          ...prev,
          consoleEntries,
          consoleErrorCount: consoleEntries.filter((e) => e.is_error).length,
        };
      });
      return;
    }

    if (ev.topic === "browser.network_entry") {
      const data = ev.data as BrowserNetworkEntryData;
      const sid = ev.session_id ?? data.session_id;
      if (!sid) return;
      this.patchBrowserState(sid, (prev) => {
        if (this.isExternalLiveUnattached(prev)) {
          return prev;
        }
        const networkEntries = [...prev.networkEntries, data.entry].slice(
          -MAX_BROWSER_LOG_ENTRIES,
        );
        return {
          ...prev,
          networkEntries,
          networkErrorCount: countNetworkErrors(networkEntries),
        };
      });
      return;
    }

    const sessionId = ev.session_id;
    if (!sessionId) return;

    switch (ev.topic) {
      case "turn.started": {
        const data = ev.data as TurnStartedData;
        this.activeTurns = { ...this.activeTurns, [sessionId]: data.turn_id };
        this.ensureStreamingAssistant(sessionId, data.turn_id, ev.ts);
        break;
      }
      case "task.updated": {
        const data = ev.data as TaskUpdatedData;
        this.agentTasks = { ...this.agentTasks, [sessionId]: data };
        break;
      }
      case "checkpoint.created": {
        void this.refreshCheckpoints(sessionId);
        break;
      }
      case "message.delta": {
        const data = ev.data as MessageDeltaData;
        const item = this.ensureStreamingAssistant(
          sessionId,
          this.activeTurns[sessionId] ?? undefined,
          ev.ts,
        );
        this.updateTimelineItem(sessionId, item.id, (prev) =>
          prev.kind === "assistant" ? { ...prev, text: prev.text + data.text } : prev,
        );
        break;
      }
      case "reasoning.delta": {
        const data = ev.data as MessageDeltaData;
        const item = this.ensureStreamingAssistant(
          sessionId,
          this.activeTurns[sessionId] ?? undefined,
          ev.ts,
        );
        this.updateTimelineItem(sessionId, item.id, (prev) =>
          prev.kind === "assistant"
            ? { ...prev, reasoning: prev.reasoning + data.text }
            : prev,
        );
        break;
      }
      case "tool.started": {
        const data = ev.data as ToolStartedData;
        this.finishStreamingAssistant(sessionId);
        this.appendTimelineItem(sessionId, {
          kind: "tool",
          id: uid("tool"),
          callId: data.call_id,
          name: data.name,
          args: data.args,
          status: "running",
          ts: ev.ts,
        });
        break;
      }
      case "tool.finished": {
        const data = ev.data as ToolFinishedData;
        const items = this.timelines[sessionId] ?? [];
        const found = items.find((i) => i.kind === "tool" && i.callId === data.call_id);
        if (found) {
          this.updateTimelineItem(sessionId, found.id, (prev) =>
            prev.kind === "tool"
              ? {
                  ...prev,
                  status: data.ok ? "ok" : "error",
                  summary: data.summary,
                  blob: data.blob ?? null,
                  lsp_errors: data.lsp_errors ?? null,
                  lsp_warnings: data.lsp_warnings ?? null,
                  hooks_ran: data.hooks_ran ?? [],
                }
              : prev,
          );
          if (found.kind === "tool" && (found.name === "edit_file" || found.name === "write_file")) {
            void this.refreshSessionDiff(sessionId);
            void this.refreshGitDiff();
          }
          if ((data.hooks_ran?.length ?? 0) > 0) {
            void this.refreshLspAndHooks();
          }
          if (
            found.kind === "tool" &&
            found.name.startsWith("browser_") &&
            this.workbenchTabs.some((t) => t.kind === "browser")
          ) {
            this.scheduleBrowserVisualRefresh(sessionId);
          }
        }
        break;
      }
      case "approval.requested": {
        const data = ev.data as ApprovalRequestedData;
        this.finishStreamingAssistant(sessionId);
        this.appendTimelineItem(sessionId, {
          kind: "approval",
          id: uid("apr"),
          requestId: data.request_id,
          tool: data.tool,
          args: data.args,
          reason: data.reason,
          risk: data.risk,
          ts: ev.ts,
        });
        break;
      }
      case "context.usage": {
        const data = ev.data as ContextUsageData;
        this.contextUsage = { ...this.contextUsage, [sessionId]: data };
        break;
      }
      case "turn.completed": {
        const data = ev.data as TurnCompletedData;
        this.finishStreamingAssistant(sessionId);
        this.activeTurns = { ...this.activeTurns, [sessionId]: null };
        const nextTasks = { ...this.agentTasks };
        delete nextTasks[sessionId];
        this.agentTasks = nextTasks;
        if (data?.turn_id && data.usage && typeof data.usage === "object") {
          const raw = data.usage as Record<string, unknown>;
          const input = Number(raw.input_tokens ?? raw.prompt_tokens ?? 0) || 0;
          const output = Number(raw.output_tokens ?? raw.completion_tokens ?? 0) || 0;
          const cached = Number(raw.cached_tokens ?? raw.cached_prompt_tokens ?? 0) || 0;
          const total = Number(raw.total_tokens ?? input + output) || input + output;
          this.turnUsage = {
            ...this.turnUsage,
            [data.turn_id]: {
              turn_id: data.turn_id,
              idx: 0,
              status: data.status || "completed",
              input_tokens: input,
              output_tokens: output,
              cached_tokens: cached,
              total_tokens: total,
              model: typeof raw.model === "string" ? raw.model : null,
              provider_id: typeof raw.provider_id === "string" ? raw.provider_id : null,
              started_at: ev.ts,
              ended_at: ev.ts,
            },
          };
        }
        void this.refreshUsageSummary(sessionId);
        void this.refreshSessionDiff(sessionId);
        void this.refreshCheckpoints(sessionId);
        if (this.activeWorkspace) {
          void this.refreshGitState(this.activeWorkspace);
          void this.refreshGitDiff(this.activeWorkspace);
        }
        break;
      }
      case "turn.failed": {
        const data = ev.data as TurnFailedData;
        this.finishStreamingAssistant(sessionId);
        this.activeTurns = { ...this.activeTurns, [sessionId]: null };
        const nextTasks = { ...this.agentTasks };
        delete nextTasks[sessionId];
        this.agentTasks = nextTasks;
        this.appendTimelineItem(sessionId, {
          kind: "notice",
          id: uid("fail"),
          level: data.cancelled ? "info" : "error",
          message: data.cancelled ? "Turn cancelled." : data.error,
          ts: ev.ts,
        });
        void this.refreshSessionDiff(sessionId);
        break;
      }
      case "session.updated": {
        const data = ev.data as SessionUpdatedData;
        const exists = this.sessions.some((s) => s.id === data.session_id);
        if (exists) {
          this.sessions = this.sessions.map((s) =>
            s.id === data.session_id
              ? { ...s, title: data.title, updated_at: data.updated_at }
              : s,
          );
        } else {
          void this.loadSessions();
        }
        break;
      }
      case "orchestrator.run_updated": {
        const data = ev.data as OrchestratorRunUpdatedData;
        this.applySlots(data.slots);
        const exists = this.orchestrationRuns.some((r) => r.id === data.run.id);
        this.orchestrationRuns = exists
          ? this.orchestrationRuns.map((r) => (r.id === data.run.id ? data.run : r))
          : [data.run, ...this.orchestrationRuns];
        const prev = this.orchestrationDetails[data.run.id];
        if (prev) {
          this.orchestrationDetails = {
            ...this.orchestrationDetails,
            [data.run.id]: {
              ...prev,
              run: data.run,
              slots: data.slots,
            },
          };
        } else {
          void this.refreshOrchestrationDetail(data.run.id);
        }
        break;
      }
      case "orchestrator.node_updated": {
        const data = ev.data as OrchestratorNodeUpdatedData;
        this.applySlots(data.slots);
        const prev = this.orchestrationDetails[data.run_id];
        if (prev) {
          const exists = prev.nodes.some((n) => n.id === data.node.id);
          const nextNodes = exists
            ? prev.nodes.map((n) => (n.id === data.node.id ? data.node : n))
            : [...prev.nodes, data.node];
          this.orchestrationDetails = {
            ...this.orchestrationDetails,
            [data.run_id]: {
              ...prev,
              nodes: nextNodes,
              slots: data.slots,
            },
          };
        } else {
          void this.refreshOrchestrationDetail(data.run_id);
        }
        break;
      }
      case "artifact.created": {
        const data = ev.data as ArtifactCreatedData;
        const sum = data.artifact;
        this.artifacts = [
          sum,
          ...this.artifacts.filter((a) => a.artifact_id !== sum.artifact_id),
        ];
        if (sum.run_id && this.orchestrationDetails[sum.run_id]) {
          const prev = this.orchestrationDetails[sum.run_id];
          this.orchestrationDetails = {
            ...this.orchestrationDetails,
            [sum.run_id]: {
              ...prev,
              artifacts: [
                sum,
                ...prev.artifacts.filter((a) => a.artifact_id !== sum.artifact_id),
              ],
            },
          };
        }
        if (this.artifactDocs[sum.artifact_id]) {
          void this.loadArtifact(sum.artifact_id);
        }
        const items = this.timelines[sessionId] ?? [];
        if (!items.some((i) => i.kind === "artifact" && i.artifactId === sum.artifact_id)) {
          this.appendTimelineItem(sessionId, {
            kind: "artifact",
            id: uid("art"),
            artifactId: sum.artifact_id,
            artifactKind: sum.kind,
            title: sum.title,
            version: sum.version,
            status: sum.status,
            ts: ev.ts,
          });
        }
        break;
      }
      case "artifact.updated": {
        const data = ev.data as ArtifactUpdatedData;
        void this.refreshArtifacts();
        if (this.artifactDocs[data.artifact_id]) {
          void this.loadArtifact(data.artifact_id);
        }
        if (data.run_id) {
          void this.refreshOrchestrationDetail(data.run_id);
        }
        const items = this.timelines[sessionId] ?? [];
        const existing = items.find(
          (i) => i.kind === "artifact" && i.artifactId === data.artifact_id,
        );
        if (existing) {
          this.updateTimelineItem(sessionId, existing.id, (prev) =>
            prev.kind === "artifact"
              ? {
                  ...prev,
                  title: data.title || prev.title,
                  version: data.version ?? prev.version,
                  status: data.status ?? prev.status,
                }
              : prev,
          );
        } else if (data.artifact_id.startsWith("art_")) {
          this.appendTimelineItem(sessionId, {
            kind: "artifact",
            id: uid("art"),
            artifactId: data.artifact_id,
            artifactKind: data.kind,
            title: data.title,
            version: data.version ?? 1,
            status: data.status ?? undefined,
            ts: ev.ts,
          });
        }
        break;
      }
      default:
        break;
    }
  }

  private ensureStreamingAssistant(
    sessionId: string,
    turnId: string | undefined,
    ts: string,
  ): Extract<TimelineItem, { kind: "assistant" }> {
    const items = this.timelines[sessionId] ?? [];
    const last = items[items.length - 1];
    if (last && last.kind === "assistant" && last.streaming) {
      return last;
    }
    const created: Extract<TimelineItem, { kind: "assistant" }> = {
      kind: "assistant",
      id: uid("ast"),
      turnId,
      text: "",
      reasoning: "",
      streaming: true,
      ts,
    };
    this.appendTimelineItem(sessionId, created);
    return created;
  }

  private finishStreamingAssistant(sessionId: string): void {
    const items = this.timelines[sessionId] ?? [];
    let changed = false;
    const next = items.flatMap((item) => {
      if (item.kind === "assistant" && item.streaming) {
        changed = true;
        if (!item.text && !item.reasoning) {
          return [];
        }
        return [{ ...item, streaming: false }];
      }
      return [item];
    });
    if (changed) {
      this.timelines = { ...this.timelines, [sessionId]: next };
    }
  }

  private appendTimelineItem(sessionId: string, item: TimelineItem): void {
    const existing = this.timelines[sessionId] ?? [];
    this.timelines = {
      ...this.timelines,
      [sessionId]: [...existing, item],
    };
  }

  private updateTimelineItem(
    sessionId: string,
    itemId: string,
    updater: (item: TimelineItem) => TimelineItem,
  ): void {
    const existing = this.timelines[sessionId] ?? [];
    this.timelines = {
      ...this.timelines,
      [sessionId]: existing.map((item) => (item.id === itemId ? updater(item) : item)),
    };
  }

  private updateApprovalItem(
    sessionId: string,
    requestId: string,
    updater: (
      item: Extract<TimelineItem, { kind: "approval" }>,
    ) => Extract<TimelineItem, { kind: "approval" }>,
  ): void {
    const existing = this.timelines[sessionId] ?? [];
    this.timelines = {
      ...this.timelines,
      [sessionId]: existing.map((item) =>
        item.kind === "approval" && item.requestId === requestId ? updater(item) : item,
      ),
    };
  }
}

function deriveSessionTitle(text: string, files: string[]): string | undefined {
  let collapsed = text.replace(/\s+/g, " ").trim();
  while (collapsed.length > 0) {
    const before = collapsed;
    collapsed = collapsed.replace(/^[\s#>*+•~`_]+/, "");
    if (/^\[[ xX]\]$/.test(collapsed)) {
      collapsed = "";
    } else {
      collapsed = collapsed.replace(/^\[[ xX]\]\s+/, "");
    }
    collapsed = collapsed.replace(/^[\s!"#$%&'()*+,\-./:;<=>?@[\\\]^_`{|}~•–—“”‘’]+/, "");
    if (collapsed === before) break;
  }

  let source = collapsed;
  if (!source && files.length > 0) {
    const clean = files[0].replace(/\\/g, "/").replace(/\/+$/, "");
    const parts = clean.split("/");
    source = (parts[parts.length - 1] || files[0]).trim();
  }
  if (!source) return undefined;

  const maxChars = 56;
  const minWordBoundary = 24;
  const chars = Array.from(source);
  if (chars.length <= maxChars) return source;

  const prefix = chars.slice(0, maxChars - 1).join("");
  const lastSpace = prefix.lastIndexOf(" ");
  const sliced =
    lastSpace >= 0 && Array.from(prefix.slice(0, lastSpace)).length >= minWordBoundary
      ? prefix.slice(0, lastSpace)
      : prefix;
  const trimmed = sliced.replace(/[\s.,:;!?_\-/\\(\[{"']+$/, "");
  const base = trimmed || prefix.trimEnd();
  return `${base}…`;
}

function normalizePath(p: string): string {
  return p.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
}

function shortShellLabel(shell: string): string {
  const clean = shell.replace(/\\/g, "/");
  const parts = clean.split("/");
  return parts[parts.length - 1] || shell;
}

function formatBytes(bytes: number): string {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${bytes} B`;
}

function formatErr(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (typeof err === "string") return err;
  return JSON.stringify(err);
}

export const store = new AxvelStore();
