<script lang="ts">
  import { onMount } from "svelte";
  import { store } from "../lib/store.svelte";
  import type { DiscoveredLocalServerDto, ProviderEndpointDto } from "../lib/types";

  interface CloudPreset {
    id: string;
    name: string;
    subtitle: string;
    kind: "open_ai_compat" | "anthropic" | "gemini";
    baseUrl: string;
    placeholder: string;
  }

  const CLOUD_PRESETS: CloudPreset[] = [
    {
      id: "openai",
      name: "OpenAI",
      subtitle: "GPT-4o, o3, o4-mini",
      kind: "open_ai_compat",
      baseUrl: "https://api.openai.com/v1",
      placeholder: "sk-...",
    },
    {
      id: "anthropic",
      name: "Anthropic",
      subtitle: "Claude Sonnet, Opus, Haiku",
      kind: "anthropic",
      baseUrl: "https://api.anthropic.com",
      placeholder: "sk-ant-...",
    },
    {
      id: "gemini",
      name: "Google Gemini",
      subtitle: "Gemini 2.5 Pro & Flash",
      kind: "gemini",
      baseUrl: "https://generativelanguage.googleapis.com",
      placeholder: "AIza...",
    },
    {
      id: "openrouter",
      name: "OpenRouter",
      subtitle: "Multi-provider gateway",
      kind: "open_ai_compat",
      baseUrl: "https://openrouter.ai/api/v1",
      placeholder: "sk-or-...",
    },
  ];

  let presetKeys = $state<Record<string, string>>({});
  let presetBusy = $state<Record<string, boolean>>({});
  let presetErrors = $state<Record<string, string | null>>({});
  let editingKeyFor = $state<Record<string, boolean>>({});
  let expandedModels = $state<Record<string, boolean>>({});
  let modelFilters = $state<Record<string, string>>({});
  let localBusy = $state<Record<string, boolean>>({});
  let localScanMsg = $state<string | null>(null);

  let advancedOpen = $state(false);
  let formId = $state("");
  let formKind = $state<"open_ai_compat" | "anthropic" | "gemini">("open_ai_compat");
  let formBaseUrl = $state("https://api.openai.com/v1");
  let formDefaultModel = $state("");
  let formModels = $state("");
  let formApiKey = $state("");
  let formIsLocal = $state(false);
  let saving = $state(false);
  let feedback = $state<string | null>(null);

  let routingPolicy = $state<"prefer_local" | "lowest_latency">("prefer_local");

  $effect(() => {
    if (store.routingPolicy === "lowest_latency") {
      routingPolicy = "lowest_latency";
    } else if (store.routingPolicy === "prefer_local") {
      routingPolicy = "prefer_local";
    }
  });

  onMount(() => {
    if (store.connection.connected) {
      void handleScanLocal();
    }
  });

  const presetIds = new Set(CLOUD_PRESETS.map((p) => p.id));

  let customEndpoints = $derived.by(() => {
    const localIds = new Set(store.discoveredLocalServers.map((s) => s.id));
    return store.providers.filter((p) => !presetIds.has(p.id) && !localIds.has(p.id));
  });

  function endpointForPreset(id: string): ProviderEndpointDto | undefined {
    return store.providers.find((p) => p.id === id);
  }

  function endpointForLocal(srv: DiscoveredLocalServerDto): ProviderEndpointDto | undefined {
    const norm = srv.base_url.replace(/\/+$/, "");
    return store.providers.find(
      (p) => p.id === srv.id || (p.base_url?.replace(/\/+$/, "") ?? "") === norm,
    );
  }

  function filteredModels(models: string[], filterKey: string): string[] {
    const q = (modelFilters[filterKey] ?? "").trim().toLowerCase();
    if (!q) return models;
    return models.filter((m) => m.toLowerCase().includes(q));
  }

  function toggleModelList(id: string): void {
    expandedModels = { ...expandedModels, [id]: !expandedModels[id] };
  }

  async function handlePresetConnect(preset: CloudPreset): Promise<void> {
    const rawKey = (presetKeys[preset.id] ?? "").trim();
    const existing = endpointForPreset(preset.id);
    if (!rawKey && !existing?.has_api_key) return;
    if (presetBusy[preset.id]) return;

    presetBusy = { ...presetBusy, [preset.id]: true };
    presetErrors = { ...presetErrors, [preset.id]: null };
    try {
      const ep = await store.saveProvider({
        id: preset.id,
        kind: preset.kind,
        baseUrl: preset.baseUrl,
        apiKey: rawKey || undefined,
        isLocal: false,
        defaultModel: existing?.default_model ?? undefined,
        models: [],
        autoSync: true,
      });
      presetKeys = { ...presetKeys, [preset.id]: "" };
      editingKeyFor = { ...editingKeyFor, [preset.id]: false };
      if (!ep.healthy && ep.last_error) {
        presetErrors = { ...presetErrors, [preset.id]: ep.last_error };
      }
    } catch (err) {
      presetErrors = {
        ...presetErrors,
        [preset.id]: err instanceof Error ? err.message : String(err),
      };
    } finally {
      presetBusy = { ...presetBusy, [preset.id]: false };
    }
  }

  async function handleRefreshEndpoint(id: string): Promise<void> {
    if (presetBusy[id]) return;
    presetBusy = { ...presetBusy, [id]: true };
    presetErrors = { ...presetErrors, [id]: null };
    try {
      await store.syncProvider(id);
    } catch (err) {
      presetErrors = {
        ...presetErrors,
        [id]: err instanceof Error ? err.message : String(err),
      };
    } finally {
      presetBusy = { ...presetBusy, [id]: false };
    }
  }

  async function handleSetDefaultModel(ep: ProviderEndpointDto, model: string): Promise<void> {
    await store.saveProvider({
      id: ep.id,
      kind: ep.kind,
      baseUrl: ep.base_url ?? undefined,
      isLocal: ep.is_local,
      defaultModel: model,
      models: ep.models,
      autoSync: false,
    });
  }

  async function handleRemoveEndpoint(id: string): Promise<void> {
    presetErrors = { ...presetErrors, [id]: null };
    await store.deleteProvider(id);
    if (store.discoveredLocalServers.length > 0) {
      await store.discoverLocalServers().catch(() => []);
    }
  }

  async function handleScanLocal(): Promise<void> {
    localScanMsg = null;
    try {
      const found = await store.discoverLocalServers();
      if (found.length === 0) {
        localScanMsg = "No running Ollama, LM Studio, or llama-server detected on localhost.";
      }
    } catch (err) {
      localScanMsg = err instanceof Error ? err.message : String(err);
    }
  }

  async function handleAttachLocal(srv: DiscoveredLocalServerDto): Promise<void> {
    if (localBusy[srv.id]) return;
    localBusy = { ...localBusy, [srv.id]: true };
    try {
      await store.saveProvider({
        id: srv.id,
        kind: srv.kind,
        baseUrl: srv.base_url,
        isLocal: true,
        defaultModel: srv.models[0] ?? undefined,
        models: srv.models,
        autoSync: true,
      });
      await store.discoverLocalServers();
    } catch (err) {
      localScanMsg = err instanceof Error ? err.message : String(err);
    } finally {
      localBusy = { ...localBusy, [srv.id]: false };
    }
  }

  function applyKindDefaults(kind: "open_ai_compat" | "anthropic" | "gemini"): void {
    formKind = kind;
    if (kind === "anthropic") {
      formBaseUrl = "https://api.anthropic.com";
    } else if (kind === "gemini") {
      formBaseUrl = "https://generativelanguage.googleapis.com";
    } else {
      formBaseUrl = "https://api.openai.com/v1";
    }
  }

  function editProviderInAdvanced(prov: ProviderEndpointDto): void {
    advancedOpen = true;
    formId = prov.id;
    formKind =
      prov.kind === "anthropic" || prov.kind === "gemini" ? prov.kind : "open_ai_compat";
    formBaseUrl = prov.base_url ?? "";
    formDefaultModel = prov.default_model ?? "";
    formModels = prov.models.join(", ");
    formIsLocal = prov.is_local;
    formApiKey = "";
    feedback = `Editing '${prov.id}'. Leave API key blank to keep existing OS keyring secret.`;
  }

  function resetForm(): void {
    formId = "";
    formKind = "open_ai_compat";
    formBaseUrl = "https://api.openai.com/v1";
    formDefaultModel = "";
    formModels = "";
    formApiKey = "";
    formIsLocal = false;
  }

  async function handleSaveCustom(): Promise<void> {
    if (!formId.trim() || saving) return;
    saving = true;
    feedback = null;
    try {
      const models = formModels
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
      const ep = await store.saveProvider({
        id: formId.trim(),
        kind: formKind,
        baseUrl: formBaseUrl.trim() || undefined,
        apiKey: formApiKey.trim() || undefined,
        isLocal: formIsLocal,
        defaultModel: formDefaultModel.trim() || undefined,
        models,
        autoSync: models.length === 0,
      });
      formApiKey = "";
      if (!ep.healthy && ep.last_error) {
        feedback = `Saved '${ep.id}', sync warning: ${ep.last_error}`;
      } else {
        feedback = `Connected '${ep.id}' (${ep.models.length} models).`;
        resetForm();
      }
    } catch (err) {
      feedback = err instanceof Error ? err.message : String(err);
    } finally {
      saving = false;
    }
  }
</script>

<div class="prov-panel">
  <!-- Cloud Provider Preset Cards -->
  <section class="section">
    <div class="section-head">
      <div>
        <div class="section-title">Cloud Providers</div>
        <div class="section-sub">Paste an API key to store it in your OS keyring and auto-discover chat models.</div>
      </div>
    </div>

    <div class="preset-grid">
      {#each CLOUD_PRESETS as preset (preset.id)}
        {@const ep = endpointForPreset(preset.id)}
        {@const busy = Boolean(presetBusy[preset.id])}
        {@const err = presetErrors[preset.id] ?? (ep && !ep.healthy ? ep.last_error : null)}
        {@const isExpanded = Boolean(expandedModels[preset.id])}
        {@const editingKey = Boolean(editingKeyFor[preset.id])}
        <div class="preset-card" class:connected={Boolean(ep)}>
          <div class="card-head">
            <div class="card-ident">
              <span
                class="status-dot"
                class:ok={Boolean(ep && ep.healthy)}
                class:err={Boolean(ep && !ep.healthy)}
              ></span>
              <div class="card-titles">
                <div class="card-name">
                  {preset.name}
                  {#if ep?.has_api_key}
                    <span class="pill mono">keyring</span>
                  {/if}
                </div>
                <div class="card-sub">
                  {#if ep}
                    <span class="mono">
                      {ep.models.length} {ep.models.length === 1 ? "model" : "models"}
                      {#if ep.ewma_latency_ms}
                        · {Math.round(ep.ewma_latency_ms)} ms
                      {/if}
                    </span>
                  {:else}
                    {preset.subtitle}
                  {/if}
                </div>
              </div>
            </div>

            {#if ep}
              <div class="icon-actions">
                <button
                  type="button"
                  class="icon-btn"
                  title="Refresh Models"
                  aria-label={`Refresh ${preset.name} models`}
                  disabled={!store.connection.connected || busy}
                  onclick={() => handleRefreshEndpoint(preset.id)}
                >
                  <svg class:spin={busy} width="13" height="13" viewBox="0 0 16 16" fill="none">
                    <path
                      d="M13.5 8a5.5 5.5 0 1 1-1.35-3.61M13.5 2.5v2.4H11.1"
                      stroke="currentColor"
                      stroke-width="1.4"
                      stroke-linecap="round"
                      stroke-linejoin="round"
                    />
                  </svg>
                </button>
                <button
                  type="button"
                  class="action-btn sm"
                  onclick={() => {
                    editingKeyFor = { ...editingKeyFor, [preset.id]: !editingKey };
                  }}
                >
                  {editingKey ? "Cancel" : "Key"}
                </button>
                <button
                  type="button"
                  class="action-btn sm danger"
                  disabled={!store.connection.connected || busy}
                  onclick={() => handleRemoveEndpoint(preset.id)}
                >
                  Disconnect
                </button>
              </div>
            {/if}
          </div>

          {#if !ep || editingKey}
            <form
              class="key-form"
              onsubmit={(e) => {
                e.preventDefault();
                void handlePresetConnect(preset);
              }}
            >
              <input
                type="password"
                class="input-ctrl mono"
                value={presetKeys[preset.id] ?? ""}
                oninput={(e) => {
                  presetKeys = {
                    ...presetKeys,
                    [preset.id]: (e.currentTarget as HTMLInputElement).value,
                  };
                }}
                autocomplete="off"
                placeholder={ep ? "Enter new API key to replace keyring secret" : preset.placeholder}
              />
              <button
                type="submit"
                class="cta-btn"
                disabled={
                  !store.connection.connected ||
                  busy ||
                  !(presetKeys[preset.id] ?? "").trim()
                }
              >
                {busy ? "Syncing…" : "Connect & Sync Models"}
              </button>
            </form>
          {/if}

          {#if ep}
            <div class="card-meta">
              <div class="default-tag mono" title={ep.default_model ?? "No default selected"}>
                Default: <span>{ep.default_model ?? ep.models[0] ?? "none"}</span>
              </div>
              {#if ep.models.length > 0}
                <button
                  type="button"
                  class="link-btn"
                  onclick={() => toggleModelList(preset.id)}
                >
                  {isExpanded ? "Hide models ▴" : `Browse ${ep.models.length} ▾`}
                </button>
              {/if}
            </div>

            {#if isExpanded && ep.models.length > 0}
              {@const shown = filteredModels(ep.models, preset.id)}
              <div class="models-drawer">
                <input
                  type="text"
                  class="search-ctrl mono"
                  placeholder="Filter discovered models…"
                  value={modelFilters[preset.id] ?? ""}
                  oninput={(e) => {
                    modelFilters = {
                      ...modelFilters,
                      [preset.id]: (e.currentTarget as HTMLInputElement).value,
                    };
                  }}
                />
                <div class="models-scroll">
                  {#if shown.length === 0}
                    <div class="models-empty">No models match filter.</div>
                  {:else}
                    {#each shown as m (m)}
                      <button
                        type="button"
                        class="model-chip-row mono"
                        class:active={ep.default_model === m}
                        onclick={() => handleSetDefaultModel(ep, m)}
                      >
                        <span class="model-id">{m}</span>
                        {#if ep.default_model === m}
                          <span class="default-badge">default</span>
                        {/if}
                      </button>
                    {/each}
                  {/if}
                </div>
              </div>
            {/if}
          {/if}

          {#if err}
            <div class="card-err mono">{err}</div>
          {/if}
        </div>
      {/each}
    </div>
  </section>

  <!-- Detected Local Servers Bar -->
  <div class="group">
    <div class="group-head">
      <div class="group-title">Detected Local Servers</div>
      <button
        type="button"
        class="action-btn sm"
        disabled={!store.connection.connected || store.scanningLocalServers}
        onclick={() => handleScanLocal()}
      >
        {store.scanningLocalServers ? "Scanning…" : "Scan Local"}
      </button>
    </div>

    {#if store.discoveredLocalServers.length === 0}
      <div class="placeholder-row">
        {localScanMsg ?? "Click Scan Local to probe Ollama (:11434), LM Studio (:1234), and llama-server (:8080)."}
      </div>
    {:else}
      {#each store.discoveredLocalServers as srv (srv.id)}
        {@const attachedEp = endpointForLocal(srv)}
        {@const modelsList = attachedEp?.models.length ? attachedEp.models : srv.models}
        {@const isExpanded = Boolean(expandedModels[srv.id])}
        <div class="prov-row">
          <div class="prov-top">
            <div class="setting-info">
              <div class="setting-name">
                <span class="status-dot ok"></span>
                <span>{srv.label}</span>
                <span class="pill mono">{modelsList.length} models</span>
                <span class="pill mono">{Math.round(srv.latency_ms)} ms</span>
              </div>
              <div class="setting-desc mono">{srv.base_url}</div>
            </div>

            <div class="btn-row">
              {#if modelsList.length > 0}
                <button
                  type="button"
                  class="link-btn"
                  onclick={() => toggleModelList(srv.id)}
                >
                  {isExpanded ? "Hide ▴" : "Models ▾"}
                </button>
              {/if}
              {#if attachedEp}
                <button
                  type="button"
                  class="icon-btn"
                  title="Refresh Models"
                  aria-label={`Refresh ${srv.label} models`}
                  disabled={!store.connection.connected || Boolean(presetBusy[attachedEp.id])}
                  onclick={() => handleRefreshEndpoint(attachedEp.id)}
                >
                  <svg
                    class:spin={Boolean(presetBusy[attachedEp.id])}
                    width="13"
                    height="13"
                    viewBox="0 0 16 16"
                    fill="none"
                  >
                    <path
                      d="M13.5 8a5.5 5.5 0 1 1-1.35-3.61M13.5 2.5v2.4H11.1"
                      stroke="currentColor"
                      stroke-width="1.4"
                      stroke-linecap="round"
                      stroke-linejoin="round"
                    />
                  </svg>
                </button>
                <span class="status-tag mono ok">CONNECTED</span>
                <button
                  type="button"
                  class="action-btn sm danger"
                  disabled={!store.connection.connected}
                  onclick={() => handleRemoveEndpoint(attachedEp.id)}
                >
                  Detach
                </button>
              {:else}
                <button
                  type="button"
                  class="cta-btn sm"
                  disabled={!store.connection.connected || Boolean(localBusy[srv.id])}
                  onclick={() => handleAttachLocal(srv)}
                >
                  {localBusy[srv.id] ? "Attaching…" : "Attach"}
                </button>
              {/if}
            </div>
          </div>

          {#if isExpanded && modelsList.length > 0}
            <div class="models-drawer compact">
              <div class="models-scroll">
                {#each modelsList as m (m)}
                  {#if attachedEp}
                    <button
                      type="button"
                      class="model-chip-row mono"
                      class:active={attachedEp.default_model === m}
                      onclick={() => handleSetDefaultModel(attachedEp, m)}
                    >
                      <span class="model-id">{m}</span>
                      {#if attachedEp.default_model === m}
                        <span class="default-badge">default</span>
                      {/if}
                    </button>
                  {:else}
                    <div class="model-chip-row static mono">
                      <span class="model-id">{m}</span>
                    </div>
                  {/if}
                {/each}
              </div>
            </div>
          {/if}
        </div>
      {/each}
    {/if}
  </div>

  <!-- Custom Endpoints (if any non-preset endpoints are configured) -->
  {#if customEndpoints.length > 0}
    <div class="group">
      <div class="group-title">Custom Endpoints ({customEndpoints.length})</div>
      {#each customEndpoints as prov (prov.id)}
        {@const isExpanded = Boolean(expandedModels[prov.id])}
        {@const busy = Boolean(presetBusy[prov.id])}
        <div class="prov-row">
          <div class="prov-top">
            <div class="setting-info">
              <div class="setting-name mono">
                <span class="status-dot" class:ok={prov.healthy} class:err={!prov.healthy}></span>
                {prov.id}
                <span class="pill mono">{prov.models.length} models</span>
                {#if prov.has_api_key}
                  <span class="pill mono">keyring</span>
                {/if}
              </div>
              <div class="setting-desc mono">
                {prov.kind} · {prov.base_url ?? "in-process"}
                {#if prov.ewma_latency_ms}
                  · {Math.round(prov.ewma_latency_ms)} ms
                {/if}
              </div>
            </div>

            <div class="btn-row">
              {#if prov.models.length > 0}
                <button
                  type="button"
                  class="link-btn"
                  onclick={() => toggleModelList(prov.id)}
                >
                  {isExpanded ? "Hide ▴" : "Models ▾"}
                </button>
              {/if}
              <button
                type="button"
                class="icon-btn"
                title="Refresh Models"
                aria-label={`Refresh ${prov.id} models`}
                disabled={!store.connection.connected || busy}
                onclick={() => handleRefreshEndpoint(prov.id)}
              >
                <svg class:spin={busy} width="13" height="13" viewBox="0 0 16 16" fill="none">
                  <path
                    d="M13.5 8a5.5 5.5 0 1 1-1.35-3.61M13.5 2.5v2.4H11.1"
                    stroke="currentColor"
                    stroke-width="1.4"
                    stroke-linecap="round"
                    stroke-linejoin="round"
                  />
                </svg>
              </button>
              <button
                type="button"
                class="action-btn sm"
                onclick={() => editProviderInAdvanced(prov)}
              >
                Edit
              </button>
              <button
                type="button"
                class="action-btn sm danger"
                disabled={!store.connection.connected}
                onclick={() => handleRemoveEndpoint(prov.id)}
              >
                Remove
              </button>
            </div>
          </div>

          {#if presetErrors[prov.id] || (!prov.healthy && prov.last_error)}
            <div class="card-err mono">{presetErrors[prov.id] ?? prov.last_error}</div>
          {/if}

          {#if isExpanded && prov.models.length > 0}
            {@const shown = filteredModels(prov.models, prov.id)}
            <div class="models-drawer compact">
              <input
                type="text"
                class="search-ctrl mono"
                placeholder="Filter models…"
                value={modelFilters[prov.id] ?? ""}
                oninput={(e) => {
                  modelFilters = {
                    ...modelFilters,
                    [prov.id]: (e.currentTarget as HTMLInputElement).value,
                  };
                }}
              />
              <div class="models-scroll">
                {#each shown as m (m)}
                  <button
                    type="button"
                    class="model-chip-row mono"
                    class:active={prov.default_model === m}
                    onclick={() => handleSetDefaultModel(prov, m)}
                  >
                    <span class="model-id">{m}</span>
                    {#if prov.default_model === m}
                      <span class="default-badge">default</span>
                    {/if}
                  </button>
                {/each}
              </div>
            </div>
          {/if}
        </div>
      {/each}
    </div>
  {/if}

  <!-- Default Routing Strategy -->
  <div class="group">
    <div class="setting-row">
      <div class="setting-info">
        <div class="setting-name">Default Routing Strategy</div>
        <div class="setting-desc">Controls preference between local runtimes and cloud endpoints.</div>
      </div>
      <select
        class="select-ctrl"
        value={routingPolicy}
        onchange={(e) => {
          const val = (e.currentTarget as HTMLSelectElement).value as
            | "prefer_local"
            | "lowest_latency";
          routingPolicy = val;
          void store.updateRoutingPolicy(val);
        }}
      >
        <option value="prefer_local">Prefer Local</option>
        <option value="lowest_latency">Lowest Latency</option>
      </select>
    </div>
  </div>

  <!-- Collapsed Advanced / Custom Endpoint Disclosure -->
  <div class="group">
    <button
      type="button"
      class="disclosure-head"
      aria-expanded={advancedOpen}
      onclick={() => (advancedOpen = !advancedOpen)}
    >
      <span class="disclosure-title">
        <span class="chevron">{advancedOpen ? "▾" : "▸"}</span>
        Advanced / Custom Endpoint
      </span>
      <span class="disclosure-hint">Self-hosted OpenAI-compatible, vLLM, or custom base URL</span>
    </button>

    {#if advancedOpen}
      <div class="form-grid">
        <label class="field">
          <span>Endpoint ID</span>
          <input
            type="text"
            class="input-ctrl mono"
            bind:value={formId}
            placeholder="my-vllm or custom-openai"
          />
        </label>

        <label class="field">
          <span>Protocol</span>
          <select
            class="input-ctrl"
            value={formKind}
            onchange={(e) =>
              applyKindDefaults(
                (e.currentTarget as HTMLSelectElement).value as
                  | "open_ai_compat"
                  | "anthropic"
                  | "gemini",
              )}
          >
            <option value="open_ai_compat">OpenAI-compatible</option>
            <option value="anthropic">Anthropic</option>
            <option value="gemini">Gemini</option>
          </select>
        </label>

        <label class="field wide">
          <span>Base URL</span>
          <input
            type="text"
            class="input-ctrl mono"
            bind:value={formBaseUrl}
            placeholder="https://api.openai.com/v1"
          />
        </label>

        <label class="field wide">
          <span>API Key (optional, stored exclusively in OS keyring)</span>
          <input
            type="password"
            class="input-ctrl mono"
            bind:value={formApiKey}
            autocomplete="off"
            placeholder="sk-..."
          />
        </label>

        <label class="field">
          <span>Default Model Override (optional)</span>
          <input
            type="text"
            class="input-ctrl mono"
            bind:value={formDefaultModel}
            placeholder="Auto-picked from sync if blank"
          />
        </label>

        <label class="field">
          <span>Manual Models (optional, comma-separated)</span>
          <input
            type="text"
            class="input-ctrl mono"
            bind:value={formModels}
            placeholder="Leave blank to auto-sync"
          />
        </label>
      </div>

      {#if feedback}
        <div class="inline-note mono">{feedback}</div>
      {/if}

      <div class="setting-row">
        <label class="check-label">
          <input type="checkbox" bind:checked={formIsLocal} />
          <span>Local endpoint (prefer for Prefer Local routing)</span>
        </label>

        <div class="btn-row">
          <button type="button" class="action-btn sm" onclick={() => resetForm()}>Clear</button>
          <button
            type="button"
            class="cta-btn"
            disabled={!store.connection.connected || saving || !formId.trim()}
            onclick={() => handleSaveCustom()}
          >
            {saving ? "Connecting…" : "Connect & Sync"}
          </button>
        </div>
      </div>
    {/if}
  </div>
</div>

<style>
  .prov-panel {
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .section {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .section-head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 12px;
  }

  .section-title {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .section-sub {
    font-size: 11px;
    color: var(--text-muted);
    margin-top: 2px;
  }

  .preset-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px;
  }

  .preset-card {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 12px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    border-radius: var(--radius-md);
    transition: border-color 140ms ease, background-color 140ms ease;
  }

  .preset-card.connected {
    background: var(--bg-surface);
    border-color: var(--border-strong);
  }

  .card-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 8px;
  }

  .card-ident {
    display: flex;
    align-items: center;
    gap: 9px;
    min-width: 0;
  }

  .card-titles {
    min-width: 0;
  }

  .card-name {
    font-size: 13px;
    font-weight: 600;
    color: var(--text-primary);
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .card-sub {
    font-size: 11px;
    color: var(--text-secondary);
    margin-top: 1px;
  }

  .status-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--text-muted);
    flex-shrink: 0;
  }

  .status-dot.ok {
    background: var(--status-ok);
  }

  .status-dot.err {
    background: var(--status-err);
  }

  .icon-actions {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }

  .icon-btn {
    width: 26px;
    height: 26px;
    padding: 0;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    color: var(--text-secondary);
    display: grid;
    place-items: center;
  }

  .icon-btn:hover:not(:disabled) {
    color: var(--text-primary);
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .icon-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .spin {
    animation: spin 0.9s linear infinite;
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }

  .key-form {
    display: flex;
    flex-direction: column;
    gap: 7px;
  }

  .card-meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding-top: 6px;
    border-top: 1px solid var(--border-subtle);
  }

  .default-tag {
    font-size: 11px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .default-tag span {
    color: var(--text-primary);
  }

  .models-drawer {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
  }

  .models-drawer.compact {
    margin-top: 4px;
  }

  .search-ctrl {
    height: 26px;
    padding: 0 8px;
    border-radius: 5px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 11px;
  }

  .models-scroll {
    max-height: 150px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .models-empty {
    padding: 6px;
    font-size: 11px;
    color: var(--text-muted);
  }

  .model-chip-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 4px 7px;
    border: none;
    border-radius: 5px;
    background: transparent;
    color: var(--text-secondary);
    font-size: 11px;
    text-align: left;
  }

  .model-chip-row:not(.static):hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .model-chip-row.active {
    background: var(--bg-elevated);
    color: var(--text-primary);
  }

  .model-id {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .default-badge {
    font-size: 9.5px;
    padding: 1px 5px;
    border-radius: 4px;
    background: var(--bg-surface);
    border: 1px solid var(--border-strong);
    color: var(--text-primary);
    flex-shrink: 0;
  }

  .card-err {
    font-size: 10.5px;
    color: var(--status-err);
    background: var(--status-err-bg);
    padding: 6px 8px;
    border-radius: 5px;
    word-break: break-word;
  }

  .group {
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    border-radius: var(--radius-md);
    overflow: hidden;
  }

  .group-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 12px 8px 14px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .group-head .group-title {
    padding: 0;
    border-bottom: none;
  }

  .group-title {
    padding: 9px 14px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.04em;
    color: var(--text-muted);
    border-bottom: 1px solid var(--border-subtle);
  }

  .setting-row,
  .prov-row {
    padding: 10px 14px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .setting-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
  }

  .prov-row {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .prov-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }

  .setting-row:last-child,
  .prov-row:last-child {
    border-bottom: none;
  }

  .setting-info {
    min-width: 0;
  }

  .setting-name {
    font-size: 12.5px;
    font-weight: 500;
    color: var(--text-primary);
    display: flex;
    align-items: center;
    gap: 7px;
  }

  .pill {
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 4px;
    background: var(--bg-elevated);
    color: var(--text-secondary);
    font-weight: 400;
  }

  .setting-desc {
    font-size: 11px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .disclosure-head {
    width: 100%;
    padding: 10px 14px;
    border: none;
    background: transparent;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    text-align: left;
  }

  .disclosure-head:hover {
    background: var(--bg-hover);
  }

  .disclosure-title {
    font-size: 11.5px;
    font-weight: 600;
    color: var(--text-secondary);
    display: flex;
    align-items: center;
    gap: 7px;
  }

  .chevron {
    color: var(--text-muted);
    font-size: 11px;
  }

  .disclosure-hint {
    font-size: 11px;
    color: var(--text-muted);
  }

  .form-grid {
    padding: 12px 14px;
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 10px;
    border-top: 1px solid var(--border-subtle);
    border-bottom: 1px solid var(--border-subtle);
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 11px;
    color: var(--text-muted);
  }

  .field.wide {
    grid-column: 1 / -1;
  }

  .input-ctrl,
  .select-ctrl {
    height: 30px;
    padding: 0 9px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 12px;
    min-width: 0;
  }

  .btn-row {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .action-btn {
    height: 28px;
    padding: 0 10px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 11.5px;
  }

  .action-btn.sm {
    height: 26px;
    padding: 0 9px;
    font-size: 11px;
  }

  .action-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .action-btn.danger:hover:not(:disabled) {
    color: var(--status-err);
  }

  .cta-btn {
    height: 30px;
    padding: 0 12px;
    border-radius: 6px;
    border: none;
    background: var(--cta-bg);
    color: var(--cta-text);
    font-size: 11.5px;
    font-weight: 600;
  }

  .cta-btn.sm {
    height: 26px;
    padding: 0 10px;
  }

  .cta-btn:hover:not(:disabled) {
    background: var(--cta-hover);
  }

  .cta-btn:disabled,
  .action-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .link-btn {
    border: none;
    background: transparent;
    color: var(--text-secondary);
    font-size: 11px;
    padding: 2px 6px;
    border-radius: 4px;
  }

  .link-btn:hover:not(:disabled) {
    color: var(--text-primary);
    background: var(--bg-hover);
  }

  .status-tag {
    font-size: 10px;
    padding: 2px 7px;
    border-radius: 5px;
  }

  .status-tag.ok {
    background: var(--status-ok-bg);
    color: var(--status-ok);
  }

  .inline-note,
  .placeholder-row {
    padding: 10px 14px;
    font-size: 11.5px;
    color: var(--text-muted);
    border-bottom: 1px solid var(--border-subtle);
  }

  .placeholder-row:last-child {
    border-bottom: none;
  }

  .check-label {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    font-size: 11.5px;
    color: var(--text-secondary);
  }
</style>
