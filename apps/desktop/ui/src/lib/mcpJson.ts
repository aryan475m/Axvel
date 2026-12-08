import type { McpKeyValueInput, McpTransportKind } from "./types";

export interface ParsedMcpKv {
  key: string;
  value: string;
  is_secret: boolean;
}

export interface ParsedMcpServerEntry {
  name: string;
  transport: McpTransportKind;
  command?: string;
  args: string[];
  env: ParsedMcpKv[];
  url?: string;
  headers: ParsedMcpKv[];
  enabled: boolean;
}

export interface ParsedSkillDocument {
  id?: string;
  name: string;
  description: string;
  triggers: string[];
  body: string;
  enabled: boolean;
}

export function isSecretEnvOrHeaderKey(key: string): boolean {
  const upper = key.trim().toUpperCase();
  if (!upper) return false;
  return (
    upper.endsWith("_TOKEN") ||
    upper.endsWith("_KEY") ||
    upper.endsWith("_SECRET") ||
    upper.endsWith("_PASSWORD") ||
    upper.endsWith("_AUTH") ||
    upper === "TOKEN" ||
    upper === "SECRET" ||
    upper === "PASSWORD" ||
    upper === "AUTHORIZATION" ||
    upper === "X-API-KEY" ||
    upper === "APIKEY"
  );
}

function sanitizeServerSlug(raw: string): string {
  const cleaned = raw
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/^[-.]+|[-.]+$/g, "");
  return (cleaned || "mcp-server").slice(0, 64);
}

function inferServerName(command?: string, url?: string): string {
  if (url) {
    try {
      const parsed = new URL(url);
      if (parsed.hostname) return sanitizeServerSlug(parsed.hostname);
    } catch {
      // fall through
    }
  }
  if (command) {
    const base = command.replace(/\\/g, "/").split("/").pop() ?? command;
    const stem = base.replace(/\.[a-z0-9]+$/i, "");
    return sanitizeServerSlug(stem);
  }
  return "mcp-server";
}

function parseKvObject(raw: unknown): ParsedMcpKv[] {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return [];
  const entries = Object.entries(raw as Record<string, unknown>);
  const out: ParsedMcpKv[] = [];
  for (const [rawKey, rawVal] of entries) {
    const key = rawKey.trim();
    if (!key) continue;
    if (
      typeof rawVal !== "string" &&
      typeof rawVal !== "number" &&
      typeof rawVal !== "boolean"
    ) {
      continue;
    }
    out.push({
      key,
      value: String(rawVal),
      is_secret: isSecretEnvOrHeaderKey(key),
    });
  }
  out.sort((a, b) => a.key.localeCompare(b.key));
  return out;
}

function parseSingleServer(
  explicitName: string | undefined,
  raw: unknown,
): ParsedMcpServerEntry {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new Error("MCP server entry must be a JSON object.");
  }
  const obj = raw as Record<string, unknown>;
  const command =
    typeof obj.command === "string" && obj.command.trim()
      ? obj.command.trim()
      : undefined;
  const rawUrl =
    typeof obj.url === "string"
      ? obj.url
      : typeof obj.serverUrl === "string"
        ? obj.serverUrl
        : undefined;
  const url = rawUrl && rawUrl.trim() ? rawUrl.trim() : undefined;

  const rawType =
    typeof obj.type === "string"
      ? obj.type.trim().toLowerCase()
      : typeof obj.transport === "string"
        ? obj.transport.trim().toLowerCase()
        : "";

  let transport: McpTransportKind = "stdio";
  if (rawType === "sse") {
    transport = "sse";
  } else if (
    rawType === "http" ||
    rawType === "streamable-http" ||
    rawType === "streamable_http"
  ) {
    transport = "http";
  } else if (rawType === "stdio") {
    transport = "stdio";
  } else if (url && !command) {
    transport = "http";
  }

  if (transport === "stdio" && !command) {
    throw new Error(
      `Stdio server "${explicitName ?? "entry"}" is missing "command".`,
    );
  }
  if (transport !== "stdio" && !url) {
    throw new Error(
      `HTTP/SSE server "${explicitName ?? "entry"}" is missing "url".`,
    );
  }

  const candidateName =
    explicitName?.trim() ||
    (typeof obj.name === "string" ? obj.name.trim() : "") ||
    inferServerName(command, url);

  const args: string[] = Array.isArray(obj.args)
    ? obj.args
        .filter(
          (v) =>
            typeof v === "string" ||
            typeof v === "number" ||
            typeof v === "boolean",
        )
        .map((v) => String(v))
    : [];

  const env = parseKvObject(obj.env);
  const headers = parseKvObject(obj.headers);
  const disabled = obj.disabled === true;
  const enabled = !disabled && obj.enabled !== false;

  return {
    name: sanitizeServerSlug(candidateName),
    transport,
    command,
    args,
    env,
    url,
    headers,
    enabled,
  };
}

export function parseMcpServersJson(raw: string): ParsedMcpServerEntry[] {
  const trimmed = raw.trim();
  if (!trimmed) {
    throw new Error("Paste an MCP JSON configuration block.");
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch (err) {
    throw new Error(
      `Invalid JSON: ${err instanceof Error ? err.message : String(err)}`,
    );
  }

  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("MCP JSON must be a JSON object.");
  }

  const root = parsed as Record<string, unknown>;
  const servers: ParsedMcpServerEntry[] = [];

  if (
    root.mcpServers &&
    typeof root.mcpServers === "object" &&
    !Array.isArray(root.mcpServers)
  ) {
    for (const [name, val] of Object.entries(
      root.mcpServers as Record<string, unknown>,
    )) {
      servers.push(parseSingleServer(name, val));
    }
  } else if (
    root.servers &&
    typeof root.servers === "object" &&
    !Array.isArray(root.servers)
  ) {
    for (const [name, val] of Object.entries(
      root.servers as Record<string, unknown>,
    )) {
      servers.push(parseSingleServer(name, val));
    }
  } else if (
    "command" in root ||
    "url" in root ||
    "serverUrl" in root
  ) {
    servers.push(
      parseSingleServer(
        typeof root.name === "string" ? root.name : undefined,
        root,
      ),
    );
  } else {
    for (const [name, val] of Object.entries(root)) {
      if (val && typeof val === "object" && !Array.isArray(val)) {
        servers.push(parseSingleServer(name, val));
      }
    }
  }

  if (servers.length === 0) {
    throw new Error(
      'No MCP server definitions found. Expected {"mcpServers": {...}} or a server object with "command" / "url".',
    );
  }

  servers.sort((a, b) => a.name.localeCompare(b.name));
  return servers;
}

export function toMcpKeyValueInputs(rows: ParsedMcpKv[]): McpKeyValueInput[] {
  return rows.map((r) => ({
    key: r.key,
    value: r.is_secret ? (r.value.trim() ? r.value.trim() : null) : r.value,
    is_secret: r.is_secret,
  }));
}

export function slugifySkillName(name: string): string {
  const slug = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 64)
    .replace(/-+$/g, "");
  return slug || "custom-skill";
}

export function deriveSkillDescription(name: string, body: string): string {
  for (const line of body.replace(/\r\n/g, "\n").split("\n")) {
    const trimmed = line.trim().replace(/^#+\s*/, "").trim();
    if (trimmed) {
      return trimmed.length > 160 ? `${trimmed.slice(0, 157)}...` : trimmed;
    }
  }
  return name.trim() || "Custom skill";
}

export function parseSkillMarkdown(
  raw: string,
  fallbackFilename?: string,
): ParsedSkillDocument {
  const normalized = raw.replace(/\r\n/g, "\n").trim();
  if (!normalized) {
    throw new Error("SKILL.md content is empty.");
  }

  const fallbackBase = fallbackFilename
    ? fallbackFilename.replace(/\.(md|markdown)$/i, "").trim()
    : "";

  let name = "";
  let description = "";
  let triggers: string[] = [];
  let enabled = true;
  let body = normalized;

  if (normalized.startsWith("---\n")) {
    const rest = normalized.slice(4);
    const endIdx = rest.indexOf("\n---\n");
    const altEndIdx = endIdx >= 0 ? endIdx : rest.indexOf("\n---");
    if (altEndIdx >= 0) {
      const header = rest.slice(0, altEndIdx);
      body = rest.slice(altEndIdx + 4).replace(/^\n+/, "").trim();

      for (const line of header.split("\n")) {
        const colonIdx = line.indexOf(":");
        if (colonIdx <= 0) continue;
        const key = line.slice(0, colonIdx).trim().toLowerCase();
        const rawVal = line.slice(colonIdx + 1).trim();
        const cleanVal = rawVal.replace(/^["']|["']$/g, "").trim();
        if (!cleanVal) continue;

        if (key === "name") {
          name = cleanVal;
        } else if (key === "description" || key === "trigger") {
          description = cleanVal;
        } else if (key === "triggers" || key === "tags") {
          const inner = rawVal.replace(/^\[|\]$/g, "");
          triggers = inner
            .split(",")
            .map((s) => s.trim().replace(/^["']|["']$/g, "").trim())
            .filter((s) => s.length > 0);
        } else if (key === "enabled") {
          if (cleanVal.toLowerCase() === "false") enabled = false;
          if (cleanVal.toLowerCase() === "true") enabled = true;
        }
      }
    }
  }

  if (!name) {
    const firstHeading = body
      .split("\n")
      .map((l) => l.trim())
      .find((l) => l.startsWith("#"));
    if (firstHeading) {
      name = firstHeading.replace(/^#+\s*/, "").trim();
    } else if (fallbackBase && fallbackBase.toLowerCase() !== "skill") {
      name = fallbackBase;
    } else {
      name = "Imported Skill";
    }
  }

  if (!description) {
    description = deriveSkillDescription(name, body);
  }

  return {
    id: slugifySkillName(name),
    name,
    description,
    triggers,
    body,
    enabled,
  };
}
