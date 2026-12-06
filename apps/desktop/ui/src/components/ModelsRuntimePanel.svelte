<script lang="ts">
  import { onMount } from "svelte";
  import { store } from "../lib/store.svelte";
  import type { InstalledModelDto } from "../lib/types";
  import ModelSearchSelect from "./ModelSearchSelect.svelte";

  let selectedRuntimeId = $state("llama-server");
  let binaryPathOverride = $state("");
  let modelAlias = $state("");
  let ctxSize = $state(8192);
  let kvProfile = $state("f16");
  let runtimeBusy = $state(false);
  let launchingModelId = $state<string | null>(null);
  let runtimeError = $state<string | null>(null);

  let addMenuOpen = $state(false);
  let runtimeDrawerOpen = $state(false);
  let showLogs = $state(false);
  let scanNotice = $state<string | null>(null);

  let customOpen = $state(false);
  let customRepo = $state("");
  let customFile = $state("");
  let downloadError = $state<string | null>(null);

  let routingMode = $state<"prefer_local" | "lowest_latency" | "role_map">("prefer_local");
  let plannerTarget = $state("");
  let executorTarget = $state("");
  let roleSavedMsg = $state<string | null>(null);

  $effect(() => {
    const p = store.routingPolicy;
    if (p === "lowest_latency") {
      routingMode = "lowest_latency";
    } else if (typeof p === "object" && "role_map" in p) {
      routingMode = "role_map";
      plannerTarget = p.role_map.planner ?? "";
      executorTarget = p.role_map.executor ?? p.role_map.coder ?? "";
    } else {
      routingMode = "prefer_local";
    }
  });

  onMount(() => {
    if (store.connection.connected) {
      void store.scanLocalModels([], true);
    }
  });

  function normPath(p?: string | null): string {
    return (p ?? "").replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
  }

  function isModelRunning(m: InstalledModelDto): boolean {
    const state = store.runtimeStatus?.state;
    if (state !== "ready" && state !== "starting") return false;
    const active = normPath(store.runtimeStatus?.active_model_path);
    return Boolean(active) && active === normPath(m.path);
  }

  function formatGiB(bytes: number): string {
    return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  }

  function formatCtx(ctx?: number | null): string {
    if (!ctx) return "";
    if (ctx >= 1024) return `${Math.round(ctx / 1024)}k ctx`;
    return `${ctx} ctx`;
  }

  function formatRate(bytesPerSec: number): string {
    if (!Number.isFinite(bytesPerSec) || bytesPerSec <= 0) return "—";
    if (bytesPerSec >= 1024 ** 2) return `${(bytesPerSec / 1024 ** 2).toFixed(1)} MB/s`;
    return `${(bytesPerSec / 1024).toFixed(0)} KB/s`;
  }

  function fitBadge(
    verdict?: string | null,
    utilization?: number | null,
  ): { label: string; tone: "ok" | "warn" | "err" } | null {
    if (!verdict) return null;
    if (verdict === "too_large") {
      return { label: "Too Large", tone: "err" };
    }
    if (verdict === "fits_offload" || (utilization ?? 0) >= 0.85) {
      return { label: "Tight", tone: "warn" };
    }
    if (verdict === "fits_gpu") {
      return { label: "GPU Fit", tone: "ok" };
    }
    return { label: "Fit", tone: "ok" };
  }

  function downloadFor(repo: string, file: string) {
    return store.downloadList.find((d) => d.repo === repo && d.file === file);
  }

  function isCatalogInstalled(repo: string, file: string): boolean {
    return store.installedModels.some(
      (m) => m.file === file && (m.repo === repo || m.repo === "local"),
    );
  }

  async function handleStartModel(m: InstalledModelDto): Promise<void> {
    if (runtimeBusy) return;
    runtimeBusy = true;
    launchingModelId = m.id;
    runtimeError = null;
    try {
      await store.startLocalRuntime({
        id: selectedRuntimeId,
        modelPath: m.path,
        binaryPath: binaryPathOverride.trim() || undefined,
        modelId: modelAlias.trim() || m.name || m.file.replace(/\.gguf$/i, ""),
        ctxSize: Number(ctxSize) || 8192,
        profile: kvProfile,
      });
    } catch (err) {
      runtimeError = err instanceof Error ? err.message : String(err);
    } finally {
      runtimeBusy = false;
      launchingModelId = null;
    }
  }

  async function handleStopRuntime(): Promise<void> {
    if (runtimeBusy) return;
    runtimeBusy = true;
    runtimeError = null;
    try {
      await store.stopLocalRuntime();
    } catch (err) {
      runtimeError = err instanceof Error ? err.message : String(err);
    } finally {
      runtimeBusy = false;
    }
  }

  async function handleRestartRuntime(): Promise<void> {
    if (runtimeBusy) return;
    runtimeBusy = true;
    runtimeError = null;
    try {
      await store.restartLocalRuntime();
    } catch (err) {
      runtimeError = err instanceof Error ? err.message : String(err);
    } finally {
      runtimeBusy = false;
    }
  }

  async function handlePickFolder(): Promise<void> {
    addMenuOpen = false;
    scanNotice = null;
    try {
      const res = await store.addLocalModelFolder();
      if (res) {
        scanNotice = `Found ${res.scanned.length} GGUF model(s).`;
      }
    } catch (err) {
      scanNotice = err instanceof Error ? err.message : String(err);
    }
  }

  async function handlePickFiles(): Promise<void> {
    addMenuOpen = false;
    scanNotice = null;
    try {
      const res = await store.addLocalGgufFiles();
      if (res) {
        scanNotice = `Registered ${res.scanned.length} GGUF file(s).`;
      }
    } catch (err) {
      scanNotice = err instanceof Error ? err.message : String(err);
    }
  }

  async function handleRescanDefault(): Promise<void> {
    addMenuOpen = false;
    scanNotice = null;
    try {
      const res = await store.scanLocalModels([], true);
      if (res) {
        scanNotice = `Scanned ${res.scanned.length} local GGUF model(s).`;
      }
    } catch (err) {
      scanNotice = err instanceof Error ? err.message : String(err);
    }
  }

  async function handleBrowseBinary(): Promise<void> {
    const picked = await store.pickBinaryOverride(binaryPathOverride);
    if (picked) {
      binaryPathOverride = picked;
    }
  }

  async function handleDownload(
    repo: string,
    file: string,
    id?: string,
    quant?: string,
  ): Promise<void> {
    downloadError = null;
    try {
      await store.startDownload({ repo, file, id, quant });
    } catch (err) {
      downloadError = err instanceof Error ? err.message : String(err);
    }
  }

  async function handleCustomDownload(): Promise<void> {
    if (!customRepo.trim() || !customFile.trim()) return;
    await handleDownload(customRepo.trim(), customFile.trim());
    customRepo = "";
    customFile = "";
  }

  async function handleSaveRoles(): Promise<void> {
    roleSavedMsg = null;
    try {
      if (routingMode === "role_map") {
        await store.saveRoleMapping(plannerTarget, executorTarget);
      } else {
        await store.updateRoutingPolicy(routingMode);
      }
      roleSavedMsg = "Routing saved.";
    } catch (err) {
      roleSavedMsg = err instanceof Error ? err.message : String(err);
    }
  }
</script>

<div class="mr-panel">
  <!-- 1. Installed Local Models (Primary) -->
  <div class="group">
    <div class="group-head">
      <div class="head-left">
        <div class="group-title">Installed Local Models ({store.installedModels.length})</div>
        {#if store.runtimeStatus?.state === "ready"}
          <span class="status-tag mono ok">
            RUNNING {store.runtimeStatus.port ? `:${store.runtimeStatus.port}` : ""}
          </span>
        {:else if store.runtimeStatus?.state === "starting"}
          <span class="status-tag mono warn">STARTING</span>
        {/if}
      </div>

      <div class="btn-row">
        <button
          type="button"
          class="icon-btn"
          title="Rescan ~/.axvel/models"
          aria-label="Rescan local models"
          disabled={!store.connection.connected || store.scanningLocalModels}
          onclick={() => handleRescanDefault()}
        >
          <svg class:spin={store.scanningLocalModels} width="13" height="13" viewBox="0 0 16 16" fill="none">
            <path
              d="M13.5 8a5.5 5.5 0 1 1-1.35-3.61M13.5 2.5v2.4H11.1"
              stroke="currentColor"
              stroke-width="1.4"
              stroke-linecap="round"
              stroke-linejoin="round"
            />
          </svg>
        </button>

        <div class="menu-wrap">
          <button
            type="button"
            class="cta-btn sm"
            disabled={!store.connection.connected || store.scanningLocalModels}
            onclick={() => (addMenuOpen = !addMenuOpen)}
          >
            + Add Local Folder / GGUF
          </button>

          {#if addMenuOpen}
            <div class="add-menu" role="menu">
              <button type="button" class="menu-item" role="menuitem" onclick={() => handlePickFolder()}>
                Add Local Folder…
              </button>
              <button type="button" class="menu-item" role="menuitem" onclick={() => handlePickFiles()}>
                Add .gguf File(s)…
              </button>
              <button type="button" class="menu-item" role="menuitem" onclick={() => handleRescanDefault()}>
                Rescan ~/.axvel/models
              </button>
            </div>
          {/if}
        </div>
      </div>
    </div>

    {#if scanNotice}
      <div class="inline-note mono">{scanNotice}</div>
    {/if}

    {#if runtimeError || store.runtimeStatus?.detail}
      <div class="inline-note mono err">
        <span>{runtimeError ?? store.runtimeStatus?.detail}</span>
        <button
          type="button"
          class="link-btn"
          onclick={() => {
            runtimeDrawerOpen = true;
            showLogs = true;
            void store.refreshRuntimeLogs();
          }}
        >
          Inspect Runtime Settings →
        </button>
      </div>
    {/if}

    {#if store.installedModels.length === 0}
      <div class="placeholder-row">
        No local GGUF models found yet. Click <strong>+ Add Local Folder / GGUF</strong> or download a model from the catalog below.
      </div>
    {:else}
      {#each store.installedModels as m (m.id)}
        {@const running = isModelRunning(m)}
        {@const starting = runtimeBusy && launchingModelId === m.id}
        {@const fit = fitBadge(m.fit_verdict, m.utilization)}
        <div class="setting-row" class:running-row={running}>
          <div class="model-row-ident">
            <span
              class="status-dot"
              class:ok={running && store.runtimeStatus?.state === "ready"}
              class:warn={starting || (running && store.runtimeStatus?.state === "starting")}
            ></span>
            <div class="setting-info">
              <div class="setting-name">
                <span class="mono">{m.name || m.file}</span>
                {#if m.quant}
                  <span class="pill mono">{m.quant}</span>
                {/if}
                {#if m.architecture}
                  <span class="pill mono">{m.architecture}</span>
                {/if}
              </div>
              <div class="setting-desc mono">
                {m.file} · {formatGiB(m.bytes)}
                {#if m.context_length}
                  · {formatCtx(m.context_length)}
                {/if}
                {#if running && store.runtimeStatus?.base_url}
                  · {store.runtimeStatus.base_url}
                {/if}
              </div>
            </div>
          </div>

          <div class="btn-row">
            {#if fit}
              <span class="fit-tag mono {fit.tone}">{fit.label}</span>
            {/if}
            {#if running}
              <button
                type="button"
                class="action-btn stop-btn"
                disabled={!store.connection.connected || runtimeBusy}
                onclick={() => handleStopRuntime()}
              >
                Stop
              </button>
            {:else}
              <button
                type="button"
                class="cta-btn sm"
                disabled={!store.connection.connected || runtimeBusy}
                onclick={() => handleStartModel(m)}
              >
                {starting ? "Starting…" : "Start"}
              </button>
            {/if}
          </div>
        </div>
      {/each}
    {/if}
  </div>

  <!-- 2. Runtime Settings (Advanced) Collapsed Drawer -->
  <div class="group">
    <button
      type="button"
      class="disclosure-head"
      aria-expanded={runtimeDrawerOpen}
      onclick={() => (runtimeDrawerOpen = !runtimeDrawerOpen)}
    >
      <span class="disclosure-title">
        <span class="chevron">{runtimeDrawerOpen ? "▾" : "▸"}</span>
        Runtime Settings (Advanced)
      </span>
      <div class="btn-row">
        <span class="pill mono">{selectedRuntimeId} · kv={kvProfile} · ctx={ctxSize}</span>
        <span
          class="status-tag mono"
          class:ok={store.runtimeStatus?.state === "ready"}
          class:err={store.runtimeStatus?.state === "failed"}
        >
          {(store.runtimeStatus?.state ?? "stopped").toUpperCase()}
        </span>
      </div>
    </button>

    {#if runtimeDrawerOpen}
      <div class="form-grid">
        <label class="field">
          <span>Runtime</span>
          <select class="input-ctrl mono" bind:value={selectedRuntimeId}>
            {#if store.runtimes.length === 0}
              <option value="llama-server">llama-server</option>
              <option value="ovms">ovms</option>
            {:else}
              {#each store.runtimes as rt (rt.id)}
                <option value={rt.id}>{rt.id}</option>
              {/each}
            {/if}
          </select>
        </label>

        <label class="field">
          <span>KV Profile</span>
          <select class="input-ctrl mono" bind:value={kvProfile}>
            <option value="f16">f16</option>
            <option value="q8_0">q8_0</option>
            <option value="q4_0">q4_0</option>
            <option value="turbo4">turbo4 (experimental)</option>
            <option value="turbo3">turbo3 (experimental)</option>
          </select>
        </label>

        <label class="field">
          <span>Context Length</span>
          <input type="number" class="input-ctrl mono" bind:value={ctxSize} min={512} step={512} />
        </label>

        <label class="field">
          <span>Model Alias (optional)</span>
          <input
            type="text"
            class="input-ctrl mono"
            bind:value={modelAlias}
            placeholder="Auto-derived from GGUF"
          />
        </label>

        <label class="field wide">
          <span>Binary Path Override (optional)</span>
          <div class="input-with-btn">
            <input
              type="text"
              class="input-ctrl mono"
              bind:value={binaryPathOverride}
              placeholder="Leave empty to resolve llama-server / ovms from PATH"
            />
            <button type="button" class="action-btn" onclick={() => handleBrowseBinary()}>
              Browse…
            </button>
          </div>
        </label>
      </div>

      <div class="setting-row">
        <div class="setting-info">
          <div class="setting-desc mono">
            {store.runtimeStatus?.base_url ?? "No sidecar endpoint active"}
            {#if store.runtimeStatus?.effective_kv_profile}
              · kv={store.runtimeStatus.effective_kv_profile}
            {/if}
          </div>
        </div>

        <div class="btn-row">
          <button
            type="button"
            class="action-btn"
            disabled={!store.connection.connected || runtimeBusy || store.runtimeStatus?.state === "stopped"}
            onclick={() => handleStopRuntime()}
          >
            Stop
          </button>
          <button
            type="button"
            class="action-btn"
            disabled={!store.connection.connected || runtimeBusy}
            onclick={() => handleRestartRuntime()}
          >
            Restart
          </button>
          <button
            type="button"
            class="link-btn"
            onclick={() => {
              showLogs = !showLogs;
              if (showLogs) void store.refreshRuntimeLogs();
            }}
          >
            {showLogs ? "Hide Logs" : "Logs"}
          </button>
        </div>
      </div>

      {#if showLogs}
        <div class="logs-box mono">
          <div class="logs-head">
            <span>Runtime Logs ({store.runtimeLogs.length})</span>
            <button type="button" class="link-btn" onclick={() => store.refreshRuntimeLogs()}>
              ↻
            </button>
          </div>
          {#if store.runtimeLogs.length === 0}
            <div class="logs-empty">No stdout/stderr lines captured yet.</div>
          {:else}
            <pre>{store.runtimeLogs.slice(-60).join("\n")}</pre>
          {/if}
        </div>
      {/if}
    {/if}
  </div>

  <!-- 3. Hardware-Ranked GGUF Catalog -->
  <div class="group">
    <div class="group-head">
      <div class="group-title">Hardware-Ranked GGUF Catalog</div>
      <div class="btn-row">
        {#if store.hwSnapshot}
          <span class="pill mono">
            {store.hwSnapshot.recommended_backend.toUpperCase()} · {formatGiB(store.hwSnapshot.memory.available_bytes)} RAM free
          </span>
        {/if}
        <button
          type="button"
          class="link-btn"
          onclick={() => (customOpen = !customOpen)}
        >
          {customOpen ? "Hide Custom HF ▴" : "Custom HF ▾"}
        </button>
      </div>
    </div>

    {#if downloadError}
      <div class="inline-note err mono">{downloadError}</div>
    {/if}

    {#if store.recommendedModels.length === 0}
      <div class="placeholder-row">Connect to daemon to compute hardware fit scores.</div>
    {:else}
      {#each store.recommendedModels as rec (rec.id)}
        {@const fit = fitBadge(rec.verdict, rec.utilization)}
        {@const dl = downloadFor(rec.repo, rec.file)}
        {@const installed = isCatalogInstalled(rec.repo, rec.file)}
        <div class="catalog-row">
          <div class="catalog-main">
            <div class="setting-info">
              <div class="setting-name mono">{rec.id}</div>
              <div class="setting-desc mono">
                {rec.role} · {rec.quant} · need {formatGiB(rec.total_required_bytes)} / {formatGiB(rec.budget_bytes)}
              </div>
            </div>

            <div class="btn-row">
              {#if fit}
                <span class="fit-tag mono {fit.tone}">{fit.label}</span>
              {/if}
              {#if dl && dl.status === "downloading"}
                <button
                  type="button"
                  class="action-btn"
                  onclick={() => store.cancelDownload(dl.download_id)}
                >
                  Cancel
                </button>
              {:else if installed || (dl && dl.status === "completed")}
                <span class="status-tag mono ok">Installed</span>
              {:else}
                <button
                  type="button"
                  class="action-btn"
                  disabled={!store.connection.connected}
                  onclick={() => handleDownload(rec.repo, rec.file, rec.id, rec.quant)}
                >
                  Download
                </button>
              {/if}
            </div>
          </div>

          {#if dl && (dl.status === "downloading" || dl.status === "failed")}
            <div class="dl-progress">
              {#if dl.status === "downloading"}
                {@const pct = dl.total_bytes ? Math.min(100, Math.round((dl.bytes_done / dl.total_bytes) * 100)) : 0}
                <div class="bar-track">
                  <div class="bar-fill" style={`width: ${pct}%`}></div>
                </div>
                <div class="dl-meta mono">
                  <span>{pct}% · {formatGiB(dl.bytes_done)} / {dl.total_bytes ? formatGiB(dl.total_bytes) : "?"}</span>
                  <span>{formatRate(dl.rate)}</span>
                </div>
              {:else if dl.error}
                <div class="dl-err mono">{dl.error}</div>
              {/if}
            </div>
          {/if}
        </div>
      {/each}
    {/if}

    {#if customOpen}
      <div class="custom-dl">
        <input
          type="text"
          class="input-ctrl mono"
          bind:value={customRepo}
          placeholder="HF repo (e.g. Qwen/Qwen2.5-Coder-7B-Instruct-GGUF)"
        />
        <input
          type="text"
          class="input-ctrl mono"
          bind:value={customFile}
          placeholder="file.gguf"
        />
        <button
          type="button"
          class="action-btn"
          disabled={!store.connection.connected || !customRepo.trim() || !customFile.trim()}
          onclick={() => handleCustomDownload()}
        >
          Fetch GGUF
        </button>
      </div>
    {/if}
  </div>

  <!-- 4. Orchestrator Role Mapping -->
  <div class="group">
    <div class="group-head">
      <div class="group-title">Orchestrator · Planner / Executor Role Mapping</div>
      <button
        type="button"
        class="link-btn"
        disabled={!store.connection.connected}
        onclick={() => store.refreshModelsAndRuntime()}
      >
        Refresh
      </button>
    </div>

    <div class="setting-row">
      <div class="setting-info">
        <div class="setting-name">Routing Mode</div>
        <div class="setting-desc">Assign separate Planner and Executor models across cloud or local endpoints.</div>
      </div>
      <select class="select-ctrl" bind:value={routingMode}>
        <option value="prefer_local">Prefer Local</option>
        <option value="lowest_latency">Lowest Latency</option>
        <option value="role_map">Orchestrator (Role Map)</option>
      </select>
    </div>

    {#if routingMode === "role_map"}
      <div class="setting-row">
        <div class="setting-info">
          <div class="setting-name">Planner Model</div>
          <div class="setting-desc">Used during Plan mode and the planning phase of Auto mode.</div>
        </div>
        <ModelSearchSelect
          options={store.modelOptions}
          value={plannerTarget}
          recentSpecs={store.recentModels}
          placement="top"
          align="right"
          variant="field"
          ariaLabel="Planner model"
          title="Select Planner model"
          pinnedOption={{
            value: "",
            label: "Default healthy endpoint",
            searchTerms: "default auto healthy",
          }}
          onSelect={(val) => {
            plannerTarget = val;
            if (val) store.recordRecentModel(val);
          }}
        />
      </div>

      <div class="setting-row">
        <div class="setting-info">
          <div class="setting-name">Executor Model</div>
          <div class="setting-desc">Used for code edits, tool calls, and execution steps.</div>
        </div>
        <ModelSearchSelect
          options={store.modelOptions}
          value={executorTarget}
          recentSpecs={store.recentModels}
          placement="top"
          align="right"
          variant="field"
          ariaLabel="Executor model"
          title="Select Executor model"
          pinnedOption={{
            value: "",
            label: "Default healthy endpoint",
            searchTerms: "default auto healthy",
          }}
          onSelect={(val) => {
            executorTarget = val;
            if (val) store.recordRecentModel(val);
          }}
        />
      </div>
    {/if}

    <div class="setting-row">
      <div class="setting-info">
        <div class="setting-desc mono">{roleSavedMsg ?? "Changes apply immediately to Orchestrator turns."}</div>
      </div>
      <button
        type="button"
        class="cta-btn"
        disabled={!store.connection.connected}
        onclick={() => handleSaveRoles()}
      >
        Save Routing
      </button>
    </div>
  </div>
</div>

<style>
  .mr-panel {
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .group {
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    border-radius: var(--radius-md);
    overflow: visible;
  }

  .group-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 12px 8px 14px;
    border-bottom: 1px solid var(--border-subtle);
    gap: 10px;
  }

  .head-left {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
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
  .catalog-row {
    padding: 10px 14px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .setting-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
  }

  .setting-row.running-row {
    background: var(--bg-surface);
  }

  .setting-row:last-child,
  .catalog-row:last-child {
    border-bottom: none;
  }

  .model-row-ident {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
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

  .status-dot.warn {
    background: var(--status-warn);
  }

  .catalog-row {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .catalog-main {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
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
    gap: 6px;
    flex-wrap: wrap;
  }

  .setting-desc {
    font-size: 11px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .pill {
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 4px;
    background: var(--bg-elevated);
    color: var(--text-secondary);
    font-weight: 400;
  }

  .menu-wrap {
    position: relative;
  }

  .add-menu {
    position: absolute;
    top: calc(100% + 4px);
    right: 0;
    z-index: 30;
    min-width: 210px;
    padding: 4px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-strong);
    background: var(--bg-surface);
    box-shadow: 0 12px 32px rgba(0, 0, 0, 0.55);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .menu-item {
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 12px;
    text-align: left;
    padding: 7px 10px;
    border-radius: 5px;
  }

  .menu-item:hover {
    background: var(--bg-hover);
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

  .input-with-btn {
    display: flex;
    gap: 6px;
  }

  .input-with-btn .input-ctrl {
    flex: 1;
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

  .icon-btn {
    width: 26px;
    height: 26px;
    padding: 0;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    display: grid;
    place-items: center;
  }

  .icon-btn:hover:not(:disabled) {
    color: var(--text-primary);
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .spin {
    animation: spin 0.9s linear infinite;
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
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

  .action-btn.stop-btn:hover:not(:disabled) {
    color: var(--status-err);
  }

  .action-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .action-btn:disabled,
  .cta-btn:disabled,
  .icon-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .cta-btn {
    height: 28px;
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

  .link-btn {
    border: none;
    background: transparent;
    color: var(--text-secondary);
    font-size: 11.5px;
    padding: 2px 6px;
    border-radius: 4px;
  }

  .link-btn:hover:not(:disabled) {
    color: var(--text-primary);
    background: var(--bg-hover);
  }

  .fit-tag,
  .status-tag {
    font-size: 10px;
    padding: 2px 8px;
    border-radius: 5px;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .fit-tag.ok,
  .status-tag.ok {
    background: var(--status-ok-bg);
    border-color: transparent;
    color: var(--status-ok);
  }

  .fit-tag.warn,
  .status-tag.warn {
    background: var(--status-warn-bg);
    border-color: transparent;
    color: var(--status-warn);
  }

  .fit-tag.err,
  .status-tag.err {
    background: var(--status-err-bg);
    border-color: transparent;
    color: var(--status-err);
  }

  .inline-note {
    padding: 8px 14px;
    font-size: 11px;
    color: var(--text-secondary);
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }

  .inline-note.err,
  .dl-err {
    color: var(--status-err);
  }

  .logs-box {
    background: var(--bg-canvas);
    border-top: 1px solid var(--border-subtle);
    padding: 8px 12px;
    font-size: 11px;
  }

  .logs-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    color: var(--text-muted);
    margin-bottom: 6px;
  }

  .logs-box pre {
    margin: 0;
    max-height: 150px;
    overflow-y: auto;
    color: var(--text-secondary);
    white-space: pre-wrap;
    word-break: break-all;
    user-select: text;
  }

  .logs-empty,
  .placeholder-row {
    padding: 12px 14px;
    font-size: 11.5px;
    color: var(--text-muted);
  }

  .dl-progress {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .bar-track {
    height: 4px;
    border-radius: 999px;
    background: var(--bg-surface);
    overflow: hidden;
  }

  .bar-fill {
    height: 100%;
    background: var(--cta-bg);
    transition: width 150ms ease;
  }

  .dl-meta {
    display: flex;
    justify-content: space-between;
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .custom-dl {
    padding: 10px 14px;
    display: grid;
    grid-template-columns: 1.5fr 1fr auto;
    gap: 8px;
    background: var(--bg-chrome);
    border-top: 1px solid var(--border-subtle);
  }
</style>
