import {
  cancelTurn,
  connectEventStream,
  createSession,
  deleteSession,
  fetchDoctor,
  fetchHardwareSnapshot,
  fetchInstalledModels,
  fetchMcpList,
  fetchModelRecommendations,
  fetchProviders,
  fetchRuntimeList,
  fetchRuntimeStatus,
  fetchSkillsList,
  getDaemonStatus,
  getDefaultWorkspaceDir,
  getWorkspaceGitBranch,
  listSessions,
  pickFileRef,
  pickWorkspaceDir,
  reconnectDaemon,
  reloadSkills,
  renameSession,
  respondApproval,
  restartMcpServer,
  submitTurn,
} from "./ipc";
import type {
  ApprovalDecision,
  ApprovalRequestedData,
  ApprovalScope,
  ConnectionStatus,
  ContentPart,
  ContextUsageData,
  DaemonDoctorResult,
  EventEnvelope,
  HardwareSnapshot,
  HardwareTelemetry,
  InstalledModelDto,
  MainView,
  McpServerDto,
  MessageDeltaData,
  ModelRecommendationDto,
  ProviderEndpointDto,
  RuntimeDescriptorDto,
  RuntimeStateData,
  RuntimeStatusResult,
  SessionMode,
  SessionSummary,
  SettingsTab,
  SkillPointerDto,
  TimelineItem,
  ToolFinishedData,
  ToolRunEntry,
  ToolStartedData,
  TurnFailedData,
  TurnStartedData,
} from "./types";

const PINNED_STORAGE_KEY = "axvel.pinned_sessions.v1";
const DENSITY_STORAGE_KEY = "axvel.ui_density.v1";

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

class AxvelStore {
  connection = $state<ConnectionStatus>({
    connected: false,
    mode: "disconnected",
    capabilities: [],
    error: null,
  });
  connecting = $state(true);

  /* Shell layout & overlays */
  sidebarOpen = $state(true);
  inspectorOpen = $state(false);
  activeView = $state<MainView>("session");
  settingsOpen = $state(false);
  settingsTab = $state<SettingsTab>("general");
  commandPaletteOpen = $state(false);
  density = $state<"comfortable" | "compact">(loadDensity());

  /* Workspace & sessions */
  workspaces = $state<string[]>([]);
  activeWorkspace = $state<string>("");
  gitBranch = $state<string | null>(null);
  sessions = $state<SessionSummary[]>([]);
  activeSessionId = $state<string | null>(null);
  pinnedSessionIds = $state<string[]>(loadPinned());
  draftMode = $state<SessionMode>("direct");
  attachedFiles = $state<string[]>([]);

  /* Timeline & turn state */
  timelines = $state<Record<string, TimelineItem[]>>({});
  activeTurns = $state<Record<string, string | null>>({});
  contextUsage = $state<Record<string, ContextUsageData>>({});

  /* Telemetry, models, skills, MCP */
  hwSnapshot = $state<HardwareSnapshot | null>(null);
  hwTelemetry = $state<HardwareTelemetry | null>(null);
  runtimeStatus = $state<RuntimeStatusResult | null>(null);
  runtimes = $state<RuntimeDescriptorDto[]>([]);
  installedModels = $state<InstalledModelDto[]>([]);
  recommendedModels = $state<ModelRecommendationDto[]>([]);
  providers = $state<ProviderEndpointDto[]>([]);
  skills = $state<SkillPointerDto[]>([]);
  mcpServers = $state<McpServerDto[]>([]);
  doctorResult = $state<DaemonDoctorResult | null>(null);
  lastSeq = $state<number>(0);
  globalError = $state<string | null>(null);

  private initialized = false;
  private eventStreamAttached = false;
  private refreshTimer: ReturnType<typeof setInterval> | null = null;

  activeSession = $derived.by(
    () => this.sessions.find((s) => s.id === this.activeSessionId) ?? null,
  );

  workspaceSessions = $derived.by(() => {
    if (!this.activeWorkspace) return this.sessions;
    return this.sessions.filter(
      (s) => normalizePath(s.workspace_root) === normalizePath(this.activeWorkspace),
    );
  });

  activeSessions = $derived.by(() => {
    return this.workspaceSessions.filter(
      (s) =>
        s.id === this.activeSessionId ||
        this.pinnedSessionIds.includes(s.id) ||
        Boolean(this.activeTurns[s.id]),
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

  activeModelLabel = $derived.by(() => {
    const healthy = this.providers.find((p) => p.healthy) ?? this.providers[0];
    if (healthy) {
      return healthy.default_model ?? healthy.models[0] ?? healthy.id;
    }
    if (this.runtimeStatus?.state === "ready") {
      return "local-runtime";
    }
    if (this.installedModels.length > 0) {
      return this.installedModels[0].file;
    }
    return "No model";
  });

  async init(): Promise<void> {
    if (this.initialized) return;
    this.initialized = true;
    this.connecting = true;
    this.applyDensityAttr();

    try {
      const defaultWs = await getDefaultWorkspaceDir();
      if (!this.activeWorkspace && defaultWs) {
        this.activeWorkspace = defaultWs;
        this.addWorkspace(defaultWs);
        void this.refreshGitBranch(defaultWs);
      }

      let status = await getDaemonStatus();
      if (!status.connected) {
        status = await reconnectDaemon().catch(() => status);
      }
      this.connection = status;

      if (status.connected) {
        await this.attachStreamAndHydrate();
      }
    } catch (err) {
      this.globalError = formatErr(err);
    } finally {
      this.connecting = false;
    }

    if (!this.refreshTimer) {
      this.refreshTimer = setInterval(() => {
        if (this.connection.connected) {
          void this.refreshTelemetry();
        }
      }, 5000);
    }
  }

  destroy(): void {
    if (this.refreshTimer) {
      clearInterval(this.refreshTimer);
      this.refreshTimer = null;
    }
  }

  toggleSidebar(): void {
    this.sidebarOpen = !this.sidebarOpen;
  }

  toggleInspector(): void {
    this.inspectorOpen = !this.inspectorOpen;
  }

  openSkillsMcp(): void {
    this.activeView = "skills_mcp";
    if (this.connection.connected) {
      void this.refreshSkillsAndMcp();
    }
  }

  backToSession(): void {
    this.activeView = "session";
  }

  openSettings(tab: SettingsTab = "general"): void {
    this.settingsTab = tab;
    this.settingsOpen = true;
    if (this.connection.connected) {
      void this.refreshModelsAndRuntime();
      void this.runDoctor();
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
    this.connecting = true;
    this.globalError = null;
    try {
      const status = await reconnectDaemon();
      this.connection = status;
      if (status.connected) {
        this.eventStreamAttached = false;
        await this.attachStreamAndHydrate();
      }
    } catch (err) {
      this.globalError = formatErr(err);
    } finally {
      this.connecting = false;
    }
  }

  private async attachStreamAndHydrate(): Promise<void> {
    if (!this.eventStreamAttached) {
      await connectEventStream((ev) => this.handleEvent(ev));
      this.eventStreamAttached = true;
    }
    await Promise.all([
      this.loadSessions(),
      this.refreshTelemetry(),
      this.refreshSkillsAndMcp(),
      this.refreshModelsAndRuntime(),
    ]);
  }

  async refreshTelemetry(): Promise<void> {
    if (!this.connection.connected) return;
    const [hw, rt, prov] = await Promise.allSettled([
      fetchHardwareSnapshot(),
      fetchRuntimeStatus(),
      fetchProviders(),
    ]);
    if (hw.status === "fulfilled") this.hwSnapshot = hw.value;
    if (rt.status === "fulfilled") this.runtimeStatus = rt.value;
    if (prov.status === "fulfilled") this.providers = prov.value;
  }

  async refreshSkillsAndMcp(): Promise<void> {
    if (!this.connection.connected) return;
    const [sk, mcp] = await Promise.allSettled([fetchSkillsList(), fetchMcpList()]);
    if (sk.status === "fulfilled") this.skills = sk.value;
    if (mcp.status === "fulfilled") this.mcpServers = mcp.value;
  }

  async reloadSkillsList(): Promise<void> {
    if (!this.connection.connected) return;
    await reloadSkills();
    this.skills = await fetchSkillsList();
  }

  async restartMcp(server: string): Promise<void> {
    if (!this.connection.connected) return;
    await restartMcpServer(server);
    this.mcpServers = await fetchMcpList();
  }

  async refreshModelsAndRuntime(): Promise<void> {
    if (!this.connection.connected) return;
    const [rtList, installed, rec] = await Promise.allSettled([
      fetchRuntimeList(),
      fetchInstalledModels(),
      fetchModelRecommendations(),
    ]);
    if (rtList.status === "fulfilled") this.runtimes = rtList.value;
    if (installed.status === "fulfilled") this.installedModels = installed.value;
    if (rec.status === "fulfilled") this.recommendedModels = rec.value;
  }

  async runDoctor(): Promise<void> {
    if (!this.connection.connected) return;
    try {
      this.doctorResult = await fetchDoctor();
    } catch {
      // Ignore transient errors inside modal diagnostics
    }
  }

  async refreshGitBranch(path: string): Promise<void> {
    this.gitBranch = await getWorkspaceGitBranch(path).catch(() => null);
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
      void this.refreshGitBranch(this.activeWorkspace);
    }

    if (this.activeSessionId && !list.some((s) => s.id === this.activeSessionId)) {
      this.activeSessionId = null;
    }

    if (!this.activeSessionId) {
      const match = this.workspaceSessions[0] ?? list[0] ?? null;
      if (match) {
        this.activeSessionId = match.id;
        this.draftMode = match.mode === "plan" ? "plan" : "direct";
      }
    }
  }

  private addWorkspace(path: string): void {
    const trimmed = path.trim();
    if (!trimmed) return;
    const norm = normalizePath(trimmed);
    if (!this.workspaces.some((w) => normalizePath(w) === norm)) {
      this.workspaces = [trimmed, ...this.workspaces];
    }
  }

  setActiveWorkspace(path: string): void {
    this.addWorkspace(path);
    this.activeWorkspace = path;
    void this.refreshGitBranch(path);
    const first = this.workspaceSessions[0] ?? null;
    this.activeSessionId = first ? first.id : null;
    if (first) {
      this.draftMode = first.mode === "plan" ? "plan" : "direct";
    }
  }

  async browseWorkspace(): Promise<void> {
    const picked = await pickWorkspaceDir(this.activeWorkspace || undefined);
    if (picked) {
      this.setActiveWorkspace(picked);
    }
  }

  async attachFile(): Promise<void> {
    const picked = await pickFileRef(this.activeWorkspace || undefined);
    if (picked && !this.attachedFiles.includes(picked)) {
      this.attachedFiles = [...this.attachedFiles, picked];
    }
  }

  removeAttachedFile(path: string): void {
    this.attachedFiles = this.attachedFiles.filter((f) => f !== path);
  }

  selectSession(sessionId: string): void {
    this.activeSessionId = sessionId;
    this.activeView = "session";
    const found = this.sessions.find((s) => s.id === sessionId);
    if (found) {
      this.activeWorkspace = found.workspace_root;
      void this.refreshGitBranch(found.workspace_root);
      this.draftMode = found.mode === "plan" ? "plan" : "direct";
    }
  }

  async createNewSession(mode?: SessionMode, title?: string): Promise<SessionSummary | null> {
    if (!this.connection.connected) return null;
    const ws = this.activeWorkspace || (await getDefaultWorkspaceDir());
    this.addWorkspace(ws);
    this.activeWorkspace = ws;
    void this.refreshGitBranch(ws);

    const chosenMode = mode ?? this.draftMode;
    const created = await createSession({
      workspace: ws,
      mode: chosenMode,
      title,
    });
    this.sessions = [created, ...this.sessions];
    this.activeSessionId = created.id;
    this.activeView = "session";
    this.draftMode = created.mode === "plan" ? "plan" : "direct";
    if (!this.timelines[created.id]) {
      this.timelines = { ...this.timelines, [created.id]: [] };
    }
    return created;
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

    if (this.activeSessionId === sessionId) {
      const fallback = this.workspaceSessions[0] ?? this.sessions[0] ?? null;
      this.activeSessionId = fallback ? fallback.id : null;
      if (fallback) {
        this.draftMode = fallback.mode === "plan" ? "plan" : "direct";
      }
    }
  }

  async setMode(mode: "plan" | "direct"): Promise<void> {
    this.draftMode = mode;
    const current = this.activeSession;
    if (!current || current.mode === mode) return;

    const items = this.timelines[current.id] ?? [];
    if (items.length === 0) {
      await deleteSession(current.id).catch(() => false);
      this.sessions = this.sessions.filter((s) => s.id !== current.id);
      await this.createNewSession(mode);
    } else {
      await this.createNewSession(mode);
    }
  }

  async sendMessage(rawText: string): Promise<void> {
    const text = rawText.trim();
    const files = [...this.attachedFiles];
    if (!text && files.length === 0) return;
    if (!this.connection.connected) {
      this.globalError = "Not connected to axveld daemon.";
      return;
    }

    this.globalError = null;
    this.activeView = "session";
    let session = this.activeSession;
    if (!session) {
      session = await this.createNewSession(this.draftMode);
    }
    if (!session) return;

    const sessionId = session.id;
    this.attachedFiles = [];
    this.appendTimelineItem(sessionId, {
      kind: "user",
      id: uid("usr"),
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

    try {
      const res = await submitTurn(sessionId, parts);
      this.activeTurns = { ...this.activeTurns, [sessionId]: res.turn_id };
    } catch (err) {
      this.appendTimelineItem(sessionId, {
        kind: "notice",
        id: uid("err"),
        level: "error",
        message: formatErr(err),
        ts: new Date().toISOString(),
      });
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

    if (ev.topic === "runtime.state") {
      const data = ev.data as RuntimeStateData;
      this.runtimeStatus = {
        state: data.state,
        detail: data.detail ?? null,
        base_url:
          data.state === "ready" ? (data.detail ?? this.runtimeStatus?.base_url ?? null) : null,
        port: this.runtimeStatus?.port ?? null,
        effective_kv_profile: this.runtimeStatus?.effective_kv_profile ?? null,
      };
      void this.refreshTelemetry();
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
                }
              : prev,
          );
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
        this.finishStreamingAssistant(sessionId);
        this.activeTurns = { ...this.activeTurns, [sessionId]: null };
        break;
      }
      case "turn.failed": {
        const data = ev.data as TurnFailedData;
        this.finishStreamingAssistant(sessionId);
        this.activeTurns = { ...this.activeTurns, [sessionId]: null };
        this.appendTimelineItem(sessionId, {
          kind: "notice",
          id: uid("fail"),
          level: data.cancelled ? "info" : "error",
          message: data.cancelled ? "Turn cancelled." : data.error,
          ts: ev.ts,
        });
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

function normalizePath(p: string): string {
  return p.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
}

function formatErr(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (typeof err === "string") return err;
  return JSON.stringify(err);
}

export const store = new AxvelStore();
