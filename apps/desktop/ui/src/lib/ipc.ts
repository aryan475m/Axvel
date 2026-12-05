import { Channel, invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  ApprovalDecision,
  ApprovalScope,
  ConnectionStatus,
  ContentPart,
  DaemonDoctorResult,
  EventEnvelope,
  HardwareSnapshot,
  InstalledModelDto,
  McpServerDto,
  ModelRecommendationDto,
  ProviderEndpointDto,
  RuntimeDescriptorDto,
  RuntimeStatusResult,
  SessionMode,
  SessionSummary,
  SkillPointerDto,
  SkillsReloadResult,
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

export async function fetchSkillsList(): Promise<SkillPointerDto[]> {
  const res = await rpcCall<{ skills: SkillPointerDto[] }>("skills.list", {});
  return res.skills;
}

export async function reloadSkills(): Promise<SkillsReloadResult> {
  return rpcCall<SkillsReloadResult>("skills.reload", {});
}

export async function fetchMcpList(): Promise<McpServerDto[]> {
  const res = await rpcCall<{ servers: McpServerDto[] }>("mcp.list", {});
  return res.servers;
}

export async function restartMcpServer(server: string): Promise<boolean> {
  const res = await rpcCall<{ ok: boolean }>("mcp.restart", { server });
  return res.ok;
}

export async function fetchDoctor(): Promise<DaemonDoctorResult> {
  return rpcCall<DaemonDoctorResult>("daemon.doctor", {});
}
