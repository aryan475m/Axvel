<script lang="ts">
  import {
    deriveSkillDescription,
    parseMcpServersJson,
    parseSkillMarkdown,
    slugifySkillName,
    toMcpKeyValueInputs,
    type ParsedMcpServerEntry,
  } from "../lib/mcpJson";
  import { store } from "../lib/store.svelte";
  import type {
    ConfigScope,
    McpKeyValueInput,
    McpServerDto,
    McpTransportKind,
    SkillDto,
  } from "../lib/types";

  type SubTab = "mcp" | "skills";

  interface KvRow {
    key: string;
    value: string;
    is_secret: boolean;
    has_secret: boolean;
  }

  interface McpPreset {
    id: string;
    label: string;
    desc: string;
    name: string;
    transport: McpTransportKind;
    command: string;
    args: string[];
    env: KvRow[];
    url: string;
    headers: KvRow[];
  }

  const MCP_PRESETS: McpPreset[] = [
    {
      id: "filesystem",
      label: "Filesystem",
      desc: "Read/write local workspace files via stdio",
      name: "filesystem",
      transport: "stdio",
      command: "npx",
      args: ["-y", "@modelcontextprotocol/server-filesystem", "."],
      env: [],
      url: "",
      headers: [],
    },
    {
      id: "github",
      label: "GitHub",
      desc: "Issues, PRs, and repo search (keyring token)",
      name: "github",
      transport: "stdio",
      command: "npx",
      args: ["-y", "@modelcontextprotocol/server-github"],
      env: [
        {
          key: "GITHUB_PERSONAL_ACCESS_TOKEN",
          value: "",
          is_secret: true,
          has_secret: false,
        },
      ],
      url: "",
      headers: [],
    },
    {
      id: "fetch",
      label: "Fetch",
      desc: "Web & HTTP content retrieval",
      name: "fetch",
      transport: "stdio",
      command: "uvx",
      args: ["mcp-server-fetch"],
      env: [],
      url: "",
      headers: [],
    },
  ];

  let activeTab = $state<SubTab>("mcp");
  let query = $state("");

  /* MCP form & action state */
  let mcpFormOpen = $state(false);
  let mcpAddMode = $state<"json" | "manual">("json");
  let mcpJsonText = $state("");
  let mcpJsonScope = $state<ConfigScope>("global");
  let mcpJsonSaving = $state(false);
  let mcpJsonError = $state<string | null>(null);
  let mcpJsonBanner = $state<{ ok: boolean; msg: string } | null>(null);

  /* Compact 1-field GitHub preset prompt state */
  let githubPromptOpen = $state(false);
  let githubToken = $state("");
  let githubScope = $state<ConfigScope>("global");
  let githubSaving = $state(false);
  let githubError = $state<string | null>(null);
  let presetBusy = $state<Record<string, boolean>>({});

  let editingMcpName = $state<string | null>(null);
  let mcpName = $state("");
  let mcpScope = $state<ConfigScope>("global");
  let mcpTransport = $state<McpTransportKind>("stdio");
  let mcpCommand = $state("");
  let mcpArgsText = $state("");
  let mcpUrl = $state("");
  let mcpEnabled = $state(true);
  let mcpEnvRows = $state<KvRow[]>([]);
  let mcpHeaderRows = $state<KvRow[]>([]);
  let mcpSaving = $state(false);
  let mcpFormError = $state<string | null>(null);

  let mcpBusy = $state<Record<string, boolean>>({});
  let mcpFeedback = $state<Record<string, { ok: boolean; msg: string }>>({});
  let expandedTools = $state<Record<string, boolean>>({});
  let reloadingAllMcp = $state(false);

  /* Skills modal & action state */
  let skillModalOpen = $state(false);
  let editingSkill = $state<SkillDto | null>(null);
  let skillId = $state("");
  let skillName = $state("");
  let skillDescription = $state("");
  let skillScope = $state<ConfigScope>("workspace");
  let skillTriggersText = $state("");
  let skillBody = $state("");
  let skillEnabled = $state(true);
  let skillAdvancedOpen = $state(false);
  let skillPasteImportOpen = $state(false);
  let skillPasteRaw = $state("");
  let skillFileInputEl: HTMLInputElement | undefined = $state();
  let skillSaving = $state(false);
  let skillModalError = $state<string | null>(null);

  let skillBusy = $state<Record<string, boolean>>({});
  let skillFeedback = $state<string | null>(null);
  let reloadingSkills = $state(false);

  let hasWorkspace = $derived(store.activeWorkspace.trim().length > 0);

  let parsedJsonPreview = $derived.by((): { servers: ParsedMcpServerEntry[]; error: string | null } => {
    const raw = mcpJsonText.trim();
    if (!raw) return { servers: [], error: null };
    try {
      return { servers: parseMcpServersJson(raw), error: null };
    } catch (err) {
      return {
        servers: [],
        error: err instanceof Error ? err.message : String(err),
      };
    }
  });

  let autoSkillSlug = $derived(
    skillId.trim() || (skillName.trim() ? slugifySkillName(skillName) : "auto-generated"),
  );

  let filteredMcp = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) return store.mcpServers;
    return store.mcpServers.filter(
      (m) =>
        m.name.toLowerCase().includes(q) ||
        m.transport_kind.toLowerCase().includes(q) ||
        (m.command ?? "").toLowerCase().includes(q) ||
        (m.url ?? "").toLowerCase().includes(q),
    );
  });

  let filteredSkills = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) return store.skills;
    return store.skills.filter(
      (s) =>
        s.name.toLowerCase().includes(q) ||
        s.id.toLowerCase().includes(q) ||
        s.description.toLowerCase().includes(q) ||
        s.triggers.some((t) => t.toLowerCase().includes(q)),
    );
  });

  function parseArgsText(raw: string): string[] {
    const out: string[] = [];
    let current = "";
    let quote: '"' | "'" | null = null;
    for (let i = 0; i < raw.length; i += 1) {
      const ch = raw[i];
      if (quote) {
        if (ch === quote) {
          quote = null;
        } else {
          current += ch;
        }
      } else if (ch === '"' || ch === "'") {
        quote = ch;
      } else if (/\s/.test(ch)) {
        if (current.length > 0) {
          out.push(current);
          current = "";
        }
      } else {
        current += ch;
      }
    }
    if (current.length > 0) {
      out.push(current);
    }
    return out;
  }

  function formatArgsText(args: string[]): string {
    return args
      .map((a) => (/\s/.test(a) ? `"${a}"` : a))
      .join(" ");
  }

  function openNewMcpForm(): void {
    editingMcpName = null;
    mcpAddMode = "json";
    mcpJsonText = "";
    mcpJsonScope = hasWorkspace ? "workspace" : "global";
    mcpJsonError = null;
    mcpJsonBanner = null;
    githubPromptOpen = false;
    mcpName = "";
    mcpScope = hasWorkspace ? "workspace" : "global";
    mcpTransport = "stdio";
    mcpCommand = "";
    mcpArgsText = "";
    mcpUrl = "";
    mcpEnabled = true;
    mcpEnvRows = [];
    mcpHeaderRows = [];
    mcpFormError = null;
    mcpFormOpen = true;
  }

  async function runOneClickPreset(preset: McpPreset): Promise<void> {
    if (preset.id === "github") {
      mcpFormOpen = false;
      githubToken = "";
      githubScope = hasWorkspace ? "workspace" : "global";
      githubError = null;
      githubPromptOpen = true;
      return;
    }

    if (presetBusy[preset.id] || !store.connection.connected) return;
    presetBusy = { ...presetBusy, [preset.id]: true };
    mcpJsonBanner = null;
    const scope: ConfigScope = hasWorkspace ? "workspace" : "global";
    const args =
      preset.id === "filesystem" && hasWorkspace
        ? ["-y", "@modelcontextprotocol/server-filesystem", store.activeWorkspace]
        : [...preset.args];

    try {
      await store.saveMcpServer({
        name: preset.name,
        scope,
        transport: preset.transport,
        command: preset.command,
        args,
        env: [],
        headers: [],
        enabled: true,
      });
      const res = await store.testMcp(preset.name);
      if (res.ok) {
        mcpFeedback = {
          ...mcpFeedback,
          [preset.name]: {
            ok: true,
            msg: `Connected · ${res.server.tool_count} tool${res.server.tool_count === 1 ? "" : "s"} (${res.latency_ms}ms)`,
          },
        };
        if (res.server.tools.length > 0) {
          expandedTools = { ...expandedTools, [preset.name]: true };
        }
      } else {
        mcpFeedback = {
          ...mcpFeedback,
          [preset.name]: {
            ok: false,
            msg: res.error ?? "Saved, but connection test failed.",
          },
        };
      }
    } catch (err) {
      mcpJsonBanner = {
        ok: false,
        msg: err instanceof Error ? err.message : String(err),
      };
    } finally {
      presetBusy = { ...presetBusy, [preset.id]: false };
    }
  }

  async function handleSaveGithubPreset(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (githubSaving) return;
    const token = githubToken.trim();
    if (!token) {
      githubError = "GITHUB_PERSONAL_ACCESS_TOKEN is required.";
      return;
    }
    if (githubScope === "workspace" && !hasWorkspace) {
      githubError = "Select an active workspace for workspace-scoped servers.";
      return;
    }
    githubSaving = true;
    githubError = null;
    try {
      await store.saveMcpServer({
        name: "github",
        scope: githubScope,
        transport: "stdio",
        command: "npx",
        args: ["-y", "@modelcontextprotocol/server-github"],
        env: [
          {
            key: "GITHUB_PERSONAL_ACCESS_TOKEN",
            value: token,
            is_secret: true,
          },
        ],
        headers: [],
        enabled: true,
      });
      githubPromptOpen = false;
      githubToken = "";
      const res = await store.testMcp("github");
      mcpFeedback = {
        ...mcpFeedback,
        github: res.ok
          ? {
              ok: true,
              msg: `Connected · ${res.server.tool_count} tool${res.server.tool_count === 1 ? "" : "s"} (${res.latency_ms}ms)`,
            }
          : {
              ok: false,
              msg: res.error ?? "Saved token to keyring, but connection test failed.",
            },
      };
    } catch (err) {
      githubError = err instanceof Error ? err.message : String(err);
    } finally {
      githubSaving = false;
    }
  }

  async function handleQuickPasteImport(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (mcpJsonSaving) return;
    if (mcpJsonScope === "workspace" && !hasWorkspace) {
      mcpJsonError = "Select an active workspace before adding workspace-scoped servers.";
      return;
    }
    const { servers, error } = parsedJsonPreview;
    if (error) {
      mcpJsonError = error;
      return;
    }
    if (servers.length === 0) {
      mcpJsonError = "Paste an MCP JSON configuration block first.";
      return;
    }

    mcpJsonSaving = true;
    mcpJsonError = null;
    try {
      for (const srv of servers) {
        await store.saveMcpServer({
          name: srv.name,
          scope: mcpJsonScope,
          transport: srv.transport,
          command: srv.transport === "stdio" ? srv.command : undefined,
          args: srv.transport === "stdio" ? srv.args : [],
          env: srv.transport === "stdio" ? toMcpKeyValueInputs(srv.env) : [],
          url: srv.transport !== "stdio" ? srv.url : undefined,
          headers: srv.transport !== "stdio" ? toMcpKeyValueInputs(srv.headers) : [],
          enabled: srv.enabled,
        });
      }
      mcpFormOpen = false;
      mcpJsonText = "";
      if (servers.length === 1 && servers[0].enabled) {
        const single = servers[0];
        const res = await store.testMcp(single.name);
        mcpFeedback = {
          ...mcpFeedback,
          [single.name]: res.ok
            ? {
                ok: true,
                msg: `Imported & connected · ${res.server.tool_count} tool${res.server.tool_count === 1 ? "" : "s"} (${res.latency_ms}ms)`,
              }
            : {
                ok: false,
                msg: res.error ?? "Imported configuration, but connection test failed.",
              },
        };
      } else {
        mcpJsonBanner = {
          ok: true,
          msg: `Imported ${servers.length} MCP server${servers.length === 1 ? "" : "s"}: ${servers.map((s) => s.name).join(", ")}`,
        };
      }
    } catch (err) {
      mcpJsonError = err instanceof Error ? err.message : String(err);
    } finally {
      mcpJsonSaving = false;
    }
  }

  function openEditMcpForm(srv: McpServerDto): void {
    editingMcpName = srv.name;
    mcpAddMode = "manual";
    githubPromptOpen = false;
    mcpName = srv.name;
    mcpScope = srv.scope;
    mcpTransport = srv.transport;
    mcpCommand = srv.command ?? "";
    mcpArgsText = formatArgsText(srv.args);
    mcpUrl = srv.url ?? "";
    mcpEnabled = srv.enabled;
    mcpEnvRows = srv.env.map((e) => ({
      key: e.key,
      value: e.is_secret ? "" : (e.value ?? ""),
      is_secret: e.is_secret,
      has_secret: e.has_secret,
    }));
    mcpHeaderRows = srv.headers.map((h) => ({
      key: h.key,
      value: h.is_secret ? "" : (h.value ?? ""),
      is_secret: h.is_secret,
      has_secret: h.has_secret,
    }));
    mcpFormError = null;
    mcpFormOpen = true;
  }

  function addEnvRow(): void {
    mcpEnvRows = [...mcpEnvRows, { key: "", value: "", is_secret: false, has_secret: false }];
  }

  function removeEnvRow(idx: number): void {
    mcpEnvRows = mcpEnvRows.filter((_, i) => i !== idx);
  }

  function addHeaderRow(): void {
    mcpHeaderRows = [
      ...mcpHeaderRows,
      { key: "", value: "", is_secret: false, has_secret: false },
    ];
  }

  function removeHeaderRow(idx: number): void {
    mcpHeaderRows = mcpHeaderRows.filter((_, i) => i !== idx);
  }

  function toKvInputs(rows: KvRow[]): McpKeyValueInput[] {
    return rows
      .filter((r) => r.key.trim().length > 0)
      .map((r) => ({
        key: r.key.trim(),
        value: r.is_secret ? (r.value.trim() ? r.value.trim() : null) : r.value,
        is_secret: r.is_secret,
      }));
  }

  async function handleSaveMcp(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (mcpSaving) return;
    const name = mcpName.trim();
    if (!name) {
      mcpFormError = "Server name is required.";
      return;
    }
    if (mcpScope === "workspace" && !hasWorkspace) {
      mcpFormError = "Select an active workspace before adding a workspace-scoped server.";
      return;
    }
    if (mcpTransport === "stdio" && !mcpCommand.trim()) {
      mcpFormError = "Command is required for stdio MCP servers.";
      return;
    }
    if (mcpTransport !== "stdio" && !mcpUrl.trim()) {
      mcpFormError = "Endpoint URL is required for HTTP/SSE MCP servers.";
      return;
    }

    mcpSaving = true;
    mcpFormError = null;
    try {
      await store.saveMcpServer({
        name,
        scope: mcpScope,
        transport: mcpTransport,
        command: mcpTransport === "stdio" ? mcpCommand.trim() : undefined,
        args: mcpTransport === "stdio" ? parseArgsText(mcpArgsText) : [],
        env: mcpTransport === "stdio" ? toKvInputs(mcpEnvRows) : [],
        url: mcpTransport !== "stdio" ? mcpUrl.trim() : undefined,
        headers: mcpTransport !== "stdio" ? toKvInputs(mcpHeaderRows) : [],
        enabled: mcpEnabled,
      });
      mcpFormOpen = false;
      mcpFeedback = {
        ...mcpFeedback,
        [name]: { ok: true, msg: "Saved configuration." },
      };
    } catch (err) {
      mcpFormError = err instanceof Error ? err.message : String(err);
    } finally {
      mcpSaving = false;
    }
  }

  async function handleToggleMcp(srv: McpServerDto): Promise<void> {
    if (mcpBusy[srv.name]) return;
    mcpBusy = { ...mcpBusy, [srv.name]: true };
    try {
      await store.toggleMcp(srv.name, !srv.enabled, srv.scope);
    } catch (err) {
      mcpFeedback = {
        ...mcpFeedback,
        [srv.name]: { ok: false, msg: err instanceof Error ? err.message : String(err) },
      };
    } finally {
      mcpBusy = { ...mcpBusy, [srv.name]: false };
    }
  }

  async function handleTestMcp(srv: McpServerDto): Promise<void> {
    if (mcpBusy[srv.name]) return;
    mcpBusy = { ...mcpBusy, [srv.name]: true };
    try {
      const res = await store.testMcp(srv.name);
      if (res.ok) {
        mcpFeedback = {
          ...mcpFeedback,
          [srv.name]: {
            ok: true,
            msg: `Connected · ${res.server.tool_count} tool${res.server.tool_count === 1 ? "" : "s"} (${res.latency_ms}ms)`,
          },
        };
        if (res.server.tools.length > 0) {
          expandedTools = { ...expandedTools, [srv.name]: true };
        }
      } else {
        mcpFeedback = {
          ...mcpFeedback,
          [srv.name]: {
            ok: false,
            msg: res.error ?? "Connection test failed.",
          },
        };
      }
    } catch (err) {
      mcpFeedback = {
        ...mcpFeedback,
        [srv.name]: { ok: false, msg: err instanceof Error ? err.message : String(err) },
      };
    } finally {
      mcpBusy = { ...mcpBusy, [srv.name]: false };
    }
  }

  async function handleDeleteMcp(srv: McpServerDto): Promise<void> {
    if (mcpBusy[srv.name]) return;
    mcpBusy = { ...mcpBusy, [srv.name]: true };
    try {
      await store.deleteMcpServer(srv.name, srv.scope);
      if (editingMcpName === srv.name) {
        mcpFormOpen = false;
      }
    } finally {
      mcpBusy = { ...mcpBusy, [srv.name]: false };
    }
  }

  async function handleReloadAllMcp(): Promise<void> {
    if (reloadingAllMcp || !store.connection.connected) return;
    reloadingAllMcp = true;
    try {
      await store.reloadMcp();
    } finally {
      reloadingAllMcp = false;
    }
  }

  function toggleToolsDrawer(name: string): void {
    expandedTools = { ...expandedTools, [name]: !expandedTools[name] };
  }

  function openNewSkillModal(): void {
    editingSkill = null;
    skillId = "";
    skillName = "";
    skillDescription = "";
    skillScope = hasWorkspace ? "workspace" : "global";
    skillTriggersText = "";
    skillBody = "";
    skillEnabled = true;
    skillAdvancedOpen = false;
    skillPasteImportOpen = false;
    skillPasteRaw = "";
    skillModalError = null;
    skillModalOpen = true;
  }

  function openEditSkillModal(sk: SkillDto): void {
    editingSkill = sk;
    skillId = sk.id;
    skillName = sk.name;
    skillDescription = sk.description;
    skillScope = sk.scope;
    skillTriggersText = sk.triggers.join(", ");
    skillBody = sk.body;
    skillEnabled = sk.enabled;
    skillAdvancedOpen = false;
    skillPasteImportOpen = false;
    skillPasteRaw = "";
    skillModalError = null;
    skillModalOpen = true;
  }

  function applyImportedSkillMarkdown(raw: string, filename?: string): void {
    try {
      const parsed = parseSkillMarkdown(raw, filename);
      skillName = parsed.name;
      if (!editingSkill && parsed.id) {
        skillId = parsed.id;
      }
      skillDescription = parsed.description;
      skillTriggersText = parsed.triggers.join(", ");
      skillBody = parsed.body;
      skillEnabled = parsed.enabled;
      skillPasteImportOpen = false;
      skillPasteRaw = "";
      skillModalError = null;
    } catch (err) {
      skillModalError = err instanceof Error ? err.message : String(err);
    }
  }

  async function handleSkillFilePicked(e: Event): Promise<void> {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    try {
      const raw = await file.text();
      applyImportedSkillMarkdown(raw, file.name);
    } finally {
      input.value = "";
    }
  }

  async function handleSaveSkill(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (skillSaving) return;
    const name = skillName.trim();
    if (!name) {
      skillModalError = "Skill name is required.";
      return;
    }
    if (skillScope === "workspace" && !hasWorkspace) {
      skillModalError = "Select an active workspace to save a workspace-scoped skill.";
      return;
    }

    skillSaving = true;
    skillModalError = null;
    const triggers = skillTriggersText
      .split(",")
      .map((s) => s.trim())
      .filter((s) => s.length > 0);
    const description =
      skillDescription.trim() || deriveSkillDescription(name, skillBody);

    try {
      await store.saveSkill({
        id: editingSkill ? editingSkill.id : skillId.trim() || undefined,
        name,
        description,
        scope: skillScope,
        triggers,
        body: skillBody,
        enabled: skillEnabled,
      });
      skillModalOpen = false;
      skillFeedback = `Saved skill "${name}".`;
    } catch (err) {
      skillModalError = err instanceof Error ? err.message : String(err);
    } finally {
      skillSaving = false;
    }
  }

  async function handleToggleSkill(sk: SkillDto): Promise<void> {
    const key = `${sk.scope}:${sk.id}`;
    if (skillBusy[key]) return;
    skillBusy = { ...skillBusy, [key]: true };
    skillFeedback = null;
    try {
      await store.toggleSkillEnabled(sk.id, !sk.enabled, sk.scope);
    } catch (err) {
      skillFeedback = err instanceof Error ? err.message : String(err);
    } finally {
      skillBusy = { ...skillBusy, [key]: false };
    }
  }

  async function handleDeleteSkill(sk: SkillDto): Promise<void> {
    const key = `${sk.scope}:${sk.id}`;
    if (skillBusy[key]) return;
    skillBusy = { ...skillBusy, [key]: true };
    skillFeedback = null;
    try {
      await store.deleteSkill(sk.id, sk.scope);
    } catch (err) {
      skillFeedback = err instanceof Error ? err.message : String(err);
    } finally {
      skillBusy = { ...skillBusy, [key]: false };
    }
  }

  async function handleReloadSkills(): Promise<void> {
    if (reloadingSkills || !store.connection.connected) return;
    reloadingSkills = true;
    skillFeedback = null;
    try {
      await store.reloadSkillsList();
      skillFeedback = `Reloaded ${store.skills.length} skill${store.skills.length === 1 ? "" : "s"}.`;
    } catch (err) {
      skillFeedback = err instanceof Error ? err.message : String(err);
    } finally {
      reloadingSkills = false;
    }
  }
</script>

<div class="ext-panel">
  <div class="ext-toolbar">
    <div class="subtabs" role="tablist" aria-label="Extensions sections">
      <button
        type="button"
        role="tab"
        aria-selected={activeTab === "mcp"}
        class="subtab"
        class:active={activeTab === "mcp"}
        onclick={() => (activeTab = "mcp")}
      >
        <span>MCP Servers</span>
        <span class="tab-count mono">{store.activeMcpCount}/{store.mcpServers.length}</span>
      </button>
      <button
        type="button"
        role="tab"
        aria-selected={activeTab === "skills"}
        class="subtab"
        class:active={activeTab === "skills"}
        onclick={() => (activeTab = "skills")}
      >
        <span>Skills</span>
        <span class="tab-count mono">{store.activeSkillsCount}/{store.skills.length}</span>
      </button>
    </div>

    <div class="toolbar-right">
      <input
        type="text"
        class="search-input"
        bind:value={query}
        placeholder={activeTab === "mcp" ? "Filter MCP servers…" : "Filter skills…"}
      />
      {#if activeTab === "mcp"}
        <button
          type="button"
          class="action-btn"
          disabled={reloadingAllMcp || !store.connection.connected}
          onclick={() => void handleReloadAllMcp()}
        >
          {reloadingAllMcp ? "Reloading…" : "Reload All"}
        </button>
        <button
          type="button"
          class="cta-btn"
          disabled={!store.connection.connected}
          onclick={() => openNewMcpForm()}
        >
          + Add Server
        </button>
      {:else}
        <button
          type="button"
          class="action-btn"
          disabled={reloadingSkills || !store.connection.connected}
          onclick={() => void handleReloadSkills()}
        >
          {reloadingSkills ? "Reloading…" : "Reload"}
        </button>
        <button
          type="button"
          class="cta-btn"
          disabled={!store.connection.connected}
          onclick={() => openNewSkillModal()}
        >
          + New Skill
        </button>
      {/if}
    </div>
  </div>

  {#if activeTab === "mcp"}
    <div class="presets-bar">
      <span class="presets-label">Starter presets (1-click)</span>
      <div class="presets-list">
        {#each MCP_PRESETS as preset (preset.id)}
          {@const pBusy = Boolean(presetBusy[preset.id])}
          <button
            type="button"
            class="preset-chip"
            title={preset.desc}
            disabled={pBusy || !store.connection.connected}
            onclick={() => void runOneClickPreset(preset)}
          >
            <span class="mono">{pBusy ? `Adding ${preset.label}…` : `+ ${preset.label}`}</span>
          </button>
        {/each}
      </div>
    </div>

    {#if mcpJsonBanner}
      <div class={mcpJsonBanner.ok ? "ok-box mono" : "err-box mono"}>{mcpJsonBanner.msg}</div>
    {/if}

    {#if githubPromptOpen}
      <form class="editor-card" onsubmit={(e) => void handleSaveGithubPreset(e)}>
        <div class="editor-head">
          <div class="editor-title">Connect GitHub MCP Server</div>
          <button
            type="button"
            class="link-btn"
            onclick={() => (githubPromptOpen = false)}
          >
            Cancel
          </button>
        </div>
        <div class="form-grid">
          <label class="field span-2">
            <span>GITHUB_PERSONAL_ACCESS_TOKEN (stored in OS keyring)</span>
            <input
              type="password"
              class="text-input mono"
              bind:value={githubToken}
              placeholder="ghp_... or github_pat_..."
              required
            />
          </label>
          <label class="field">
            <span>Scope</span>
            <select class="text-input" bind:value={githubScope}>
              <option value="global">Global (~/.axvel/config.toml)</option>
              <option value="workspace" disabled={!hasWorkspace}>
                Workspace ({hasWorkspace ? ".axvel/config.toml" : "no workspace"})
              </option>
            </select>
          </label>
        </div>
        {#if githubError}
          <div class="inline-err mono">{githubError}</div>
        {/if}
        <div class="editor-actions">
          <button type="submit" class="cta-btn" disabled={githubSaving}>
            {githubSaving ? "Saving & Testing…" : "Save to Keyring & Test"}
          </button>
        </div>
      </form>
    {/if}

    {#if mcpFormOpen}
      <div class="editor-card">
        <div class="editor-head">
          <div class="editor-title-group">
            <div class="editor-title">
              {editingMcpName ? `Edit MCP Server · ${editingMcpName}` : "Add MCP Server"}
            </div>
            {#if editingMcpName === null}
              <div class="mode-pills" role="tablist" aria-label="Add MCP mode">
                <button
                  type="button"
                  role="tab"
                  aria-selected={mcpAddMode === "json"}
                  class="mode-pill"
                  class:active={mcpAddMode === "json"}
                  onclick={() => {
                    mcpAddMode = "json";
                    mcpJsonError = null;
                  }}
                >
                  Quick Paste JSON
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={mcpAddMode === "manual"}
                  class="mode-pill"
                  class:active={mcpAddMode === "manual"}
                  onclick={() => {
                    mcpAddMode = "manual";
                    mcpFormError = null;
                  }}
                >
                  Advanced / Manual
                </button>
              </div>
            {/if}
          </div>
          <button
            type="button"
            class="link-btn"
            onclick={() => (mcpFormOpen = false)}
          >
            Cancel
          </button>
        </div>

        {#if editingMcpName === null && mcpAddMode === "json"}
          <form class="json-paste-form" onsubmit={(e) => void handleQuickPasteImport(e)}>
            <div class="json-top-row">
              <span class="json-hint">
                Paste any <code class="mono">{"{\"mcpServers\": {...}}"}</code> (Claude Desktop / Cursor / VS Code) or single-server JSON. Secret keys (<code class="mono">*_TOKEN</code>, <code class="mono">*_KEY</code>, <code class="mono">*_SECRET</code>) are stored in your OS keyring automatically.
              </span>
              <label class="field json-scope">
                <span>Scope</span>
                <select class="text-input" bind:value={mcpJsonScope}>
                  <option value="global">Global</option>
                  <option value="workspace" disabled={!hasWorkspace}>
                    Workspace
                  </option>
                </select>
              </label>
            </div>

            <textarea
              class="md-editor json-editor mono"
              rows={8}
              bind:value={mcpJsonText}
              placeholder={'{\n  "mcpServers": {\n    "filesystem": {\n      "command": "npx",\n      "args": ["-y", "@modelcontextprotocol/server-filesystem", "."]\n    }\n  }\n}'}
            ></textarea>

            {#if parsedJsonPreview.error}
              <div class="inline-err mono">{parsedJsonPreview.error}</div>
            {:else if parsedJsonPreview.servers.length > 0}
              <div class="json-preview">
                <div class="json-preview-head">
                  Detected {parsedJsonPreview.servers.length} server{parsedJsonPreview.servers.length === 1 ? "" : "s"}
                </div>
                {#each parsedJsonPreview.servers as srv (srv.name)}
                  {@const secretKeys = [...srv.env, ...srv.headers].filter((kv) => kv.is_secret).map((kv) => kv.key)}
                  <div class="json-preview-row">
                    <span class="mono preview-name">{srv.name}</span>
                    <span class="badge mono">{srv.transport}</span>
                    <span class="mono preview-cmd">
                      {srv.transport === "stdio"
                        ? `${srv.command ?? ""} ${formatArgsText(srv.args)}`.trim()
                        : srv.url ?? ""}
                    </span>
                    {#if secretKeys.length > 0}
                      <span class="badge keyring-badge mono" title={`Keyring: ${secretKeys.join(", ")}`}>
                        keyring: {secretKeys.length}
                      </span>
                    {/if}
                  </div>
                {/each}
              </div>
            {/if}

            {#if mcpJsonError}
              <div class="inline-err mono">{mcpJsonError}</div>
            {/if}

            <div class="editor-actions">
              <button
                type="submit"
                class="cta-btn"
                disabled={mcpJsonSaving || parsedJsonPreview.servers.length === 0 || Boolean(parsedJsonPreview.error)}
              >
                {mcpJsonSaving
                  ? "Saving…"
                  : parsedJsonPreview.servers.length > 1
                    ? `Import & Save (${parsedJsonPreview.servers.length})`
                    : "Import & Save"}
              </button>
            </div>
          </form>
        {:else}
          <form class="manual-mcp-form" onsubmit={(e) => void handleSaveMcp(e)}>
            <div class="form-grid">
              <label class="field">
                <span>Server Name</span>
                <input
                  type="text"
                  class="text-input mono"
                  bind:value={mcpName}
                  disabled={editingMcpName !== null}
                  placeholder="e.g. filesystem, github"
                  required
                />
              </label>

              <label class="field">
                <span>Scope</span>
                <select
                  class="text-input"
                  bind:value={mcpScope}
                  disabled={editingMcpName !== null}
                >
                  <option value="global">Global (~/.axvel/config.toml)</option>
                  <option value="workspace" disabled={!hasWorkspace}>
                    Workspace ({hasWorkspace ? ".axvel/config.toml" : "no workspace"})
                  </option>
                </select>
              </label>

              <label class="field">
                <span>Transport</span>
                <select class="text-input" bind:value={mcpTransport}>
                  <option value="stdio">stdio (local process)</option>
                  <option value="http">http (Streamable HTTP)</option>
                  <option value="sse">sse (Server-Sent Events)</option>
                </select>
              </label>

              <label class="field toggle-field">
                <span>Enabled</span>
                <input type="checkbox" bind:checked={mcpEnabled} />
              </label>
            </div>

            {#if mcpTransport === "stdio"}
              <div class="form-grid">
                <label class="field">
                  <span>Command</span>
                  <input
                    type="text"
                    class="text-input mono"
                    bind:value={mcpCommand}
                    placeholder="npx / uvx / node / path-to-binary"
                    required
                  />
                </label>

                <label class="field span-2">
                  <span>Arguments (space-separated)</span>
                  <input
                    type="text"
                    class="text-input mono"
                    bind:value={mcpArgsText}
                    placeholder="-y @modelcontextprotocol/server-filesystem ."
                  />
                </label>
              </div>

              <div class="kv-section">
                <div class="kv-head">
                  <span>Environment Variables</span>
                  <button type="button" class="link-btn" onclick={() => addEnvRow()}>
                    + Add env var
                  </button>
                </div>
                {#if mcpEnvRows.length === 0}
                  <div class="kv-empty">No environment variables configured.</div>
                {:else}
                  {#each mcpEnvRows as row, idx (idx)}
                    <div class="kv-row">
                      <input
                        type="text"
                        class="text-input mono kv-key"
                        bind:value={row.key}
                        placeholder="KEY"
                      />
                      <input
                        type={row.is_secret ? "password" : "text"}
                        class="text-input mono kv-val"
                        bind:value={row.value}
                        placeholder={row.is_secret
                          ? row.has_secret
                            ? "Saved in keyring (leave blank to keep)"
                            : "Secret value (stored in OS keyring)"
                          : "Value"}
                      />
                      <label class="secret-toggle" title="Store in OS keyring instead of config.toml">
                        <input type="checkbox" bind:checked={row.is_secret} />
                        <span>Keyring</span>
                      </label>
                      <button
                        type="button"
                        class="icon-del"
                        aria-label="Remove env var"
                        onclick={() => removeEnvRow(idx)}
                      >
                        ×
                      </button>
                    </div>
                  {/each}
                {/if}
              </div>
            {:else}
              <label class="field">
                <span>Endpoint URL</span>
                <input
                  type="url"
                  class="text-input mono"
                  bind:value={mcpUrl}
                  placeholder="https://example.com/mcp"
                  required
                />
              </label>

              <div class="kv-section">
                <div class="kv-head">
                  <span>HTTP Headers</span>
                  <button type="button" class="link-btn" onclick={() => addHeaderRow()}>
                    + Add header
                  </button>
                </div>
                {#if mcpHeaderRows.length === 0}
                  <div class="kv-empty">No custom headers configured.</div>
                {:else}
                  {#each mcpHeaderRows as row, idx (idx)}
                    <div class="kv-row">
                      <input
                        type="text"
                        class="text-input mono kv-key"
                        bind:value={row.key}
                        placeholder="Authorization"
                      />
                      <input
                        type={row.is_secret ? "password" : "text"}
                        class="text-input mono kv-val"
                        bind:value={row.value}
                        placeholder={row.is_secret
                          ? row.has_secret
                            ? "Saved in keyring (leave blank to keep)"
                            : "Secret header value (stored in OS keyring)"
                          : "Header value"}
                      />
                      <label class="secret-toggle" title="Store in OS keyring instead of config.toml">
                        <input type="checkbox" bind:checked={row.is_secret} />
                        <span>Keyring</span>
                      </label>
                      <button
                        type="button"
                        class="icon-del"
                        aria-label="Remove header"
                        onclick={() => removeHeaderRow(idx)}
                      >
                        ×
                      </button>
                    </div>
                  {/each}
                {/if}
              </div>
            {/if}

            {#if mcpFormError}
              <div class="inline-err mono">{mcpFormError}</div>
            {/if}

            <div class="editor-actions">
              <button type="submit" class="cta-btn" disabled={mcpSaving}>
                {mcpSaving ? "Saving…" : editingMcpName ? "Save Changes" : "Add MCP Server"}
              </button>
            </div>
          </form>
        {/if}
      </div>
    {/if}

    {#if filteredMcp.length === 0}
      <div class="empty-box">
        No MCP servers configured. Use a starter preset above or click <strong>+ Add Server</strong>.
      </div>
    {:else}
      <div class="list-stack">
        {#each filteredMcp as srv (srv.name)}
          {@const busy = Boolean(mcpBusy[srv.name])}
          {@const fb = mcpFeedback[srv.name]}
          {@const toolsOpen = Boolean(expandedTools[srv.name])}
          <div class="item-card" class:disabled-card={!srv.enabled}>
            <div class="item-head">
              <div class="item-title-row">
                <span
                  class="status-dot"
                  class:ok={srv.enabled && srv.status === "connected"}
                  class:err={srv.enabled && srv.status === "error"}
                  class:muted={!srv.enabled || srv.status === "disconnected"}
                  title={srv.enabled ? srv.status : "disabled"}
                ></span>
                <span class="item-name mono">{srv.name}</span>
                <span class="badge mono">{srv.transport}</span>
                <span class="badge">{srv.scope === "workspace" ? "Workspace" : "Global"}</span>
                {#if !srv.enabled}
                  <span class="badge muted-badge">Disabled</span>
                {/if}
              </div>

              <div class="item-actions">
                <label class="switch" title={srv.enabled ? "Disable server" : "Enable server"}>
                  <input
                    type="checkbox"
                    checked={srv.enabled}
                    disabled={busy}
                    onchange={() => void handleToggleMcp(srv)}
                  />
                  <span class="switch-track"></span>
                </label>

                <button
                  type="button"
                  class="action-btn"
                  disabled={busy || !srv.enabled}
                  onclick={() => void handleTestMcp(srv)}
                >
                  {busy ? "Testing…" : "Test / Reload"}
                </button>
                <button
                  type="button"
                  class="action-btn"
                  disabled={busy}
                  onclick={() => openEditMcpForm(srv)}
                >
                  Edit
                </button>
                <button
                  type="button"
                  class="action-btn danger"
                  disabled={busy}
                  onclick={() => void handleDeleteMcp(srv)}
                >
                  Delete
                </button>
              </div>
            </div>

            <div class="item-sub mono">
              {#if srv.transport === "stdio"}
                {srv.command ?? ""} {formatArgsText(srv.args)}
              {:else}
                {srv.url ?? ""}
              {/if}
            </div>

            {#if srv.env.length > 0 || srv.headers.length > 0}
              <div class="kv-chips">
                {#each srv.env as ev (ev.key)}
                  <span class="kv-chip mono">
                    {ev.key}={ev.is_secret ? (ev.has_secret ? "keyring:••••" : "keyring:unset") : ev.value}
                  </span>
                {/each}
                {#each srv.headers as hd (hd.key)}
                  <span class="kv-chip mono">
                    {hd.key}: {hd.is_secret ? (hd.has_secret ? "keyring:••••" : "keyring:unset") : hd.value}
                  </span>
                {/each}
              </div>
            {/if}

            {#if srv.last_error}
              <div class="err-box mono">{srv.last_error}</div>
            {:else if fb}
              <div class={fb.ok ? "ok-box mono" : "err-box mono"}>{fb.msg}</div>
            {/if}

            <div class="drawer-bar">
              <button
                type="button"
                class="drawer-toggle"
                onclick={() => toggleToolsDrawer(srv.name)}
              >
                <span>{toolsOpen ? "▾" : "▸"} Discovered Tools</span>
                <span class="tab-count mono">{srv.tool_count}</span>
              </button>
              <span class="schema-ver mono">schema v{srv.schema_version}</span>
            </div>

            {#if toolsOpen}
              <div class="tools-drawer">
                {#if srv.tools.length === 0}
                  <div class="tools-empty">
                    No tools discovered yet. Click <strong>Test / Reload</strong> to query
                    <code class="mono">tools/list</code>.
                  </div>
                {:else}
                  {#each srv.tools as tool (tool.name)}
                    <div class="tool-row">
                      <div class="tool-name mono">{tool.name}</div>
                      {#if tool.description}
                        <div class="tool-desc">{tool.description}</div>
                      {/if}
                      {#if tool.schema_summary}
                        <div class="tool-schema mono">{tool.schema_summary}</div>
                      {/if}
                    </div>
                  {/each}
                {/if}
              </div>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  {:else}
    {#if skillFeedback}
      <div class="ok-box mono">{skillFeedback}</div>
    {/if}

    {#if filteredSkills.length === 0}
      <div class="empty-box">
        No skills discovered in <code class="mono">~/.axvel/skills</code> or
        <code class="mono">.axvel/skills</code>. Click <strong>+ New Skill</strong> to create one.
      </div>
    {:else}
      <div class="list-stack">
        {#each filteredSkills as sk (`${sk.scope}:${sk.id}`)}
          {@const key = `${sk.scope}:${sk.id}`}
          {@const busy = Boolean(skillBusy[key])}
          <div class="item-card" class:disabled-card={!sk.enabled}>
            <div class="item-head">
              <div class="item-title-row">
                <span
                  class="status-dot"
                  class:ok={sk.enabled}
                  class:muted={!sk.enabled}
                ></span>
                <span class="item-name mono">{sk.name}</span>
                <span class="badge">{sk.scope === "workspace" ? "Workspace" : "Global"}</span>
                {#if !sk.enabled}
                  <span class="badge muted-badge">Disabled</span>
                {/if}
              </div>

              <div class="item-actions">
                <label class="switch" title={sk.enabled ? "Disable skill" : "Enable skill"}>
                  <input
                    type="checkbox"
                    checked={sk.enabled}
                    disabled={busy}
                    onchange={() => void handleToggleSkill(sk)}
                  />
                  <span class="switch-track"></span>
                </label>

                <button
                  type="button"
                  class="action-btn"
                  disabled={busy}
                  onclick={() => openEditSkillModal(sk)}
                >
                  Edit
                </button>
                <button
                  type="button"
                  class="action-btn danger"
                  disabled={busy}
                  onclick={() => void handleDeleteSkill(sk)}
                >
                  Delete
                </button>
              </div>
            </div>

            <div class="skill-desc">{sk.description}</div>

            {#if sk.triggers.length > 0}
              <div class="kv-chips">
                {#each sk.triggers as tag (tag)}
                  <span class="kv-chip mono">#{tag}</span>
                {/each}
              </div>
            {/if}

            <div class="item-sub mono" title={sk.path}>{sk.path}</div>
          </div>
        {/each}
      </div>
    {/if}
  {/if}
</div>

{#if skillModalOpen}
  <!-- svelte-ignore a11y_click_events_have_key_events -->
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="skill-modal-backdrop"
    onclick={(e) => {
      if (e.target === e.currentTarget) skillModalOpen = false;
    }}
  >
    <form class="skill-modal" onsubmit={(e) => void handleSaveSkill(e)}>
      <div class="skill-modal-head">
        <h3>{editingSkill ? `Edit Skill · ${editingSkill.id}` : "New Skill"}</h3>
        <div class="skill-head-actions">
          <input
            bind:this={skillFileInputEl}
            type="file"
            accept=".md,.markdown,text/markdown,text/plain"
            class="hidden-file-input"
            onchange={(e) => void handleSkillFilePicked(e)}
          />
          <button
            type="button"
            class="action-btn"
            onclick={() => skillFileInputEl?.click()}
          >
            Import SKILL.md
          </button>
          <button
            type="button"
            class="link-btn"
            onclick={() => (skillPasteImportOpen = !skillPasteImportOpen)}
          >
            {skillPasteImportOpen ? "Hide Paste" : "Paste Raw"}
          </button>
          <button
            type="button"
            class="close-btn"
            aria-label="Close skill modal"
            onclick={() => (skillModalOpen = false)}
          >
            ×
          </button>
        </div>
      </div>

      <div class="skill-modal-body">
        {#if skillPasteImportOpen}
          <div class="paste-skill-box">
            <textarea
              class="md-editor paste-skill-area mono"
              rows={6}
              bind:value={skillPasteRaw}
              placeholder={'---\nname: "Rust Lint"\ndescription: "Run clippy checks"\ntags: ["rust", "lint"]\n---\n\n# Instructions\n...'}
            ></textarea>
            <div class="paste-skill-actions">
              <button
                type="button"
                class="action-btn"
                disabled={!skillPasteRaw.trim()}
                onclick={() => applyImportedSkillMarkdown(skillPasteRaw)}
              >
                Parse &amp; Fill
              </button>
            </div>
          </div>
        {/if}

        <label class="field">
          <span>Name</span>
          <input
            type="text"
            class="text-input"
            bind:value={skillName}
            placeholder="e.g. Building Data Apps"
            required
          />
        </label>

        <label class="field">
          <span>Instructions (<code class="mono">SKILL.md</code>)</span>
          <textarea
            class="md-editor mono"
            rows={10}
            bind:value={skillBody}
            placeholder="# Instructions&#10;&#10;Describe when and how the agent should apply this skill..."
          ></textarea>
        </label>

        <div class="advanced-disclosure">
          <button
            type="button"
            class="disclosure-toggle"
            aria-expanded={skillAdvancedOpen}
            onclick={() => (skillAdvancedOpen = !skillAdvancedOpen)}
          >
            <span>{skillAdvancedOpen ? "▾" : "▸"} Advanced options</span>
            <span class="disclosure-meta mono">
              /{autoSkillSlug} · {skillScope}
            </span>
          </button>

          {#if skillAdvancedOpen}
            <div class="advanced-body">
              <div class="form-grid">
                <label class="field">
                  <span>Slug ID (optional)</span>
                  <input
                    type="text"
                    class="text-input mono"
                    bind:value={skillId}
                    disabled={editingSkill !== null}
                    placeholder="auto-generated from name"
                  />
                </label>

                <label class="field">
                  <span>Scope</span>
                  <select
                    class="text-input"
                    bind:value={skillScope}
                    disabled={editingSkill !== null}
                  >
                    <option value="workspace" disabled={!hasWorkspace}>
                      Workspace ({hasWorkspace ? ".axvel/skills" : "no workspace"})
                    </option>
                    <option value="global">Global (~/.axvel/skills)</option>
                  </select>
                </label>

                <label class="field toggle-field">
                  <span>Enabled</span>
                  <input type="checkbox" bind:checked={skillEnabled} />
                </label>
              </div>

              <div class="form-grid two-col">
                <label class="field">
                  <span>Description (auto-derived if blank)</span>
                  <input
                    type="text"
                    class="text-input"
                    bind:value={skillDescription}
                    placeholder="1-line summary for Tier-1 discovery"
                  />
                </label>

                <label class="field">
                  <span>Tags (comma-separated)</span>
                  <input
                    type="text"
                    class="text-input mono"
                    bind:value={skillTriggersText}
                    placeholder="rust, clippy, lint"
                  />
                </label>
              </div>
            </div>
          {/if}
        </div>

        {#if skillModalError}
          <div class="inline-err mono">{skillModalError}</div>
        {/if}
      </div>

      <div class="skill-modal-foot">
        <button type="button" class="action-btn" onclick={() => (skillModalOpen = false)}>
          Cancel
        </button>
        <button type="submit" class="cta-btn" disabled={skillSaving}>
          {skillSaving ? "Saving…" : editingSkill ? "Save Skill" : "Create Skill"}
        </button>
      </div>
    </form>
  </div>
{/if}

<style>
  .ext-panel {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .ext-toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }

  .subtabs {
    display: inline-flex;
    padding: 2px;
    border-radius: 7px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    gap: 2px;
  }

  .subtab {
    height: 26px;
    padding: 0 10px;
    border: none;
    border-radius: 5px;
    background: transparent;
    color: var(--text-secondary);
    font-size: 12px;
    font-weight: 500;
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .subtab.active {
    background: var(--bg-elevated);
    color: var(--text-primary);
  }

  .tab-count {
    font-size: 10.5px;
    padding: 0 5px;
    border-radius: 999px;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .toolbar-right {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .search-input {
    width: 185px;
    height: 28px;
    padding: 0 9px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    color: var(--text-primary);
    font-size: 12px;
  }

  .search-input::placeholder {
    color: var(--text-muted);
  }

  .presets-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    flex-wrap: wrap;
  }

  .presets-label {
    font-size: 11px;
    font-weight: 600;
    color: var(--text-muted);
    letter-spacing: 0.03em;
  }

  .presets-list {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .preset-chip {
    height: 24px;
    padding: 0 9px;
    border-radius: 5px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11px;
  }

  .preset-chip:hover {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .editor-card {
    padding: 14px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-strong);
    background: var(--bg-context-bar);
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .editor-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .editor-title {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .form-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(160px, 1fr));
    gap: 10px;
  }

  .form-grid.two-col {
    grid-template-columns: 1fr 1fr;
  }

  .span-2 {
    grid-column: span 2;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 11px;
    color: var(--text-secondary);
  }

  .toggle-field {
    justify-content: flex-end;
    align-items: flex-start;
  }

  .text-input {
    height: 30px;
    padding: 0 9px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    color: var(--text-primary);
    font-size: 12px;
  }

  .text-input:focus,
  .md-editor:focus {
    outline: none;
    border-color: var(--border-focus);
  }

  .kv-section {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding-top: 4px;
  }

  .kv-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 11px;
    font-weight: 600;
    color: var(--text-muted);
  }

  .kv-empty {
    font-size: 11.5px;
    color: var(--text-muted);
  }

  .kv-row {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .kv-key {
    width: 170px;
    flex-shrink: 0;
  }

  .kv-val {
    flex: 1;
    min-width: 0;
  }

  .secret-toggle {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 11px;
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .icon-del {
    width: 26px;
    height: 26px;
    border-radius: 5px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-muted);
    font-size: 14px;
    flex-shrink: 0;
  }

  .icon-del:hover {
    color: var(--status-err);
    border-color: rgba(248, 113, 113, 0.35);
  }

  .editor-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }

  .empty-box {
    padding: 18px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    font-size: 12px;
    color: var(--text-muted);
  }

  .list-stack {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .item-card {
    padding: 12px 14px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .item-card.disabled-card {
    opacity: 0.72;
  }

  .item-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }

  .item-title-row {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
    flex-wrap: wrap;
  }

  .status-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    flex-shrink: 0;
  }

  .status-dot.ok {
    background: var(--status-ok);
  }

  .status-dot.err {
    background: var(--status-err);
  }

  .status-dot.muted {
    background: var(--text-muted);
  }

  .item-name {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .badge {
    font-size: 10.5px;
    padding: 1px 7px;
    border-radius: 4px;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .muted-badge {
    color: var(--text-muted);
  }

  .item-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .switch {
    position: relative;
    display: inline-flex;
    align-items: center;
    cursor: pointer;
  }

  .switch input {
    position: absolute;
    opacity: 0;
    width: 0;
    height: 0;
  }

  .switch-track {
    width: 30px;
    height: 16px;
    border-radius: 999px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-strong);
    position: relative;
    transition: background-color 120ms ease, border-color 120ms ease;
  }

  .switch-track::after {
    content: "";
    position: absolute;
    top: 2px;
    left: 2px;
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--text-muted);
    transition: transform 120ms ease, background-color 120ms ease;
  }

  .switch input:checked + .switch-track {
    background: var(--status-ok-bg);
    border-color: rgba(74, 222, 128, 0.45);
  }

  .switch input:checked + .switch-track::after {
    transform: translateX(14px);
    background: var(--status-ok);
  }

  .item-sub {
    font-size: 11px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .skill-desc {
    font-size: 12px;
    color: var(--text-secondary);
    line-height: 1.45;
  }

  .kv-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
  }

  .kv-chip {
    font-size: 10.5px;
    padding: 1px 6px;
    border-radius: 4px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .err-box,
  .inline-err {
    padding: 7px 10px;
    border-radius: 6px;
    border: 1px solid rgba(248, 113, 113, 0.35);
    background: var(--status-err-bg);
    color: var(--status-err);
    font-size: 11px;
    line-height: 1.4;
    white-space: pre-wrap;
    word-break: break-word;
  }

  .ok-box {
    padding: 6px 10px;
    border-radius: 6px;
    border: 1px solid rgba(74, 222, 128, 0.3);
    background: var(--status-ok-bg);
    color: var(--status-ok);
    font-size: 11px;
  }

  .drawer-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding-top: 4px;
    border-top: 1px solid var(--border-subtle);
  }

  .drawer-toggle {
    border: none;
    background: transparent;
    color: var(--text-secondary);
    font-size: 11.5px;
    padding: 2px 4px;
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .drawer-toggle:hover {
    color: var(--text-primary);
  }

  .schema-ver {
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .tools-drawer {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px 10px;
    border-radius: 6px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
  }

  .tools-empty {
    font-size: 11.5px;
    color: var(--text-muted);
  }

  .tool-row {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding-bottom: 6px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .tool-row:last-child {
    padding-bottom: 0;
    border-bottom: none;
  }

  .tool-name {
    font-size: 11.5px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .tool-desc {
    font-size: 11px;
    color: var(--text-secondary);
  }

  .tool-schema {
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .action-btn {
    height: 26px;
    padding: 0 10px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 11.5px;
    flex-shrink: 0;
  }

  .action-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .action-btn.danger:hover:not(:disabled) {
    color: var(--status-err);
    border-color: rgba(248, 113, 113, 0.35);
  }

  .action-btn:disabled,
  .cta-btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .cta-btn {
    height: 26px;
    padding: 0 11px;
    border-radius: 6px;
    border: 1px solid var(--cta-bg);
    background: var(--cta-bg);
    color: var(--cta-text);
    font-size: 11.5px;
    font-weight: 500;
    flex-shrink: 0;
  }

  .cta-btn:hover:not(:disabled) {
    background: var(--cta-hover);
    border-color: var(--cta-hover);
  }

  .link-btn {
    border: none;
    background: transparent;
    color: var(--text-secondary);
    font-size: 11.5px;
    padding: 2px 6px;
    border-radius: 4px;
  }

  .link-btn:hover {
    color: var(--text-primary);
    background: var(--bg-hover);
  }

  .skill-modal-backdrop {
    position: fixed;
    inset: 0;
    z-index: 80;
    background: rgba(0, 0, 0, 0.72);
    backdrop-filter: blur(6px);
    display: grid;
    place-items: center;
    padding: 24px;
  }

  .skill-modal {
    width: 100%;
    max-width: 680px;
    max-height: 84vh;
    background: var(--bg-surface);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    display: flex;
    flex-direction: column;
    overflow: hidden;
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.65);
  }

  .skill-modal-head {
    height: 46px;
    padding: 0 16px;
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .skill-modal-head h3 {
    margin: 0;
    font-size: 13.5px;
    font-weight: 600;
  }

  .close-btn {
    width: 26px;
    height: 26px;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--text-muted);
    font-size: 18px;
  }

  .close-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .skill-modal-body {
    padding: 14px 16px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .md-editor {
    width: 100%;
    min-height: 210px;
    padding: 10px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    color: var(--text-primary);
    font-size: 12px;
    line-height: 1.5;
    resize: vertical;
  }

  .skill-modal-foot {
    padding: 10px 16px;
    border-top: 1px solid var(--border-subtle);
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }

  .editor-title-group {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }

  .mode-pills {
    display: inline-flex;
    padding: 2px;
    border-radius: 6px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    gap: 2px;
  }

  .mode-pill {
    height: 22px;
    padding: 0 9px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-secondary);
    font-size: 11px;
    font-weight: 500;
  }

  .mode-pill.active {
    background: var(--bg-elevated);
    color: var(--text-primary);
  }

  .json-paste-form,
  .manual-mcp-form {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .json-top-row {
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
  }

  .json-hint {
    flex: 1;
    min-width: 220px;
    font-size: 11.5px;
    color: var(--text-secondary);
    line-height: 1.4;
  }

  .json-scope {
    width: 140px;
  }

  .json-editor {
    min-height: 150px;
  }

  .json-preview {
    padding: 8px 10px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .json-preview-head {
    font-size: 10.5px;
    font-weight: 600;
    color: var(--text-muted);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }

  .json-preview-row {
    display: flex;
    align-items: center;
    gap: 7px;
    flex-wrap: wrap;
    font-size: 11.5px;
  }

  .preview-name {
    font-weight: 600;
    color: var(--text-primary);
  }

  .preview-cmd {
    flex: 1;
    min-width: 0;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .keyring-badge {
    color: var(--status-ok);
    border-color: rgba(74, 222, 128, 0.35);
  }

  .skill-head-actions {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .hidden-file-input {
    display: none;
  }

  .paste-skill-box {
    padding: 10px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .paste-skill-area {
    min-height: 110px;
  }

  .paste-skill-actions {
    display: flex;
    justify-content: flex-end;
  }

  .advanced-disclosure {
    border: 1px solid var(--border-subtle);
    border-radius: 6px;
    background: var(--bg-chrome);
    overflow: hidden;
  }

  .disclosure-toggle {
    width: 100%;
    padding: 8px 10px;
    border: none;
    background: transparent;
    color: var(--text-secondary);
    font-size: 11.5px;
    font-weight: 500;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .disclosure-toggle:hover {
    color: var(--text-primary);
    background: var(--bg-hover);
  }

  .disclosure-meta {
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .advanced-body {
    padding: 10px;
    border-top: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
</style>
