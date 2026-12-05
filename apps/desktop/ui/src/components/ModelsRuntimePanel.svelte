<script lang="ts">
  import { store } from "../lib/store.svelte";

  let selectedRuntimeId = $state("llama-server");
  let selectedModelPath = $state("");
  let binaryPathOverride = $state("");
  let modelAlias = $state("");
  let ctxSize = $state(8192);
  let kvProfile = $state("f16");
  let runtimeBusy = $state(false);
  let runtimeError = $state<string | null>(null);
  let showLogs = $state(true);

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

  $effect(() => {
    if (!selectedModelPath && store.installedModels.length > 0) {
      selectedModelPath = store.installedModels[0].path;
      modelAlias = store.installedModels[0].id;
    }
  });

  function formatGiB(bytes: number): string {
    return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  }

  function formatRate(bytesPerSec: number): string {
    if (!Number.isFinite(bytesPerSec) || bytesPerSec <= 0) return "—";
    if (bytesPerSec >= 1024 ** 2) return `${(bytesPerSec / 1024 ** 2).toFixed(1)} MB/s`;
    return `${(bytesPerSec / 1024).toFixed(0)} KB/s`;
  }

  function fitBadge(verdict: string, utilization: number): { label: string; tone: "ok" | "warn" | "err" } {
    if (verdict === "too_large") {
      return { label: "Too Large", tone: "err" };
    }
    if (verdict === "fits_offload" || utilization >= 0.85) {
      return { label: "Tight", tone: "warn" };
    }
    return { label: "Fit", tone: "ok" };
  }

  function downloadFor(repo: string, file: string) {
    return store.downloadList.find((d) => d.repo === repo && d.file === file);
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

  async function handleStartRuntime(): Promise<void> {
    if (!selectedModelPath.trim() || runtimeBusy) return;
    runtimeBusy = true;
    runtimeError = null;
    try {
      await store.startLocalRuntime({
        id: selectedRuntimeId,
        modelPath: selectedModelPath.trim(),
        binaryPath: binaryPathOverride.trim() || undefined,
        modelId: modelAlias.trim() || undefined,
        ctxSize: Number(ctxSize) || 8192,
        profile: kvProfile,
      });
    } catch (err) {
      runtimeError = err instanceof Error ? err.message : String(err);
    } finally {
      runtimeBusy = false;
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

  async function handleDownload(repo: string, file: string, id?: string, quant?: string): Promise<void> {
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
</script>

<div class="mr-panel">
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
        <div class="setting-desc">Use Role Map to assign separate Planner and Executor models for Orchestrator mode.</div>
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
        <select class="select-ctrl mono" bind:value={plannerTarget}>
          <option value="">Default healthy endpoint</option>
          {#each store.modelOptions as opt (opt.spec)}
            <option value={opt.spec}>{opt.label} ({opt.providerId})</option>
          {/each}
        </select>
      </div>

      <div class="setting-row">
        <div class="setting-info">
          <div class="setting-name">Executor Model</div>
          <div class="setting-desc">Used for code edits, tool calls, and execution steps.</div>
        </div>
        <select class="select-ctrl mono" bind:value={executorTarget}>
          <option value="">Default healthy endpoint</option>
          {#each store.modelOptions as opt (opt.spec)}
            <option value={opt.spec}>{opt.label} ({opt.providerId})</option>
          {/each}
        </select>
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

  <div class="group">
    <div class="group-head">
      <div class="group-title">Supervised Local Runtime</div>
      <div class="rt-head-right">
        <span
          class="status-tag mono"
          class:ok={store.runtimeStatus?.state === "ready"}
          class:err={store.runtimeStatus?.state === "failed"}
        >
          {(store.runtimeStatus?.state ?? "stopped").toUpperCase()}
        </span>
      </div>
    </div>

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

      <label class="field wide">
        <span>Model Path (GGUF / OpenVINO IR)</span>
        <input
          type="text"
          class="input-ctrl mono"
          bind:value={selectedModelPath}
          placeholder="C:\Users\...\.axvel\models\...\model.gguf"
        />
      </label>

      <label class="field">
        <span>Model Alias (optional)</span>
        <input
          type="text"
          class="input-ctrl mono"
          bind:value={modelAlias}
          placeholder="local-coder"
        />
      </label>

      <label class="field">
        <span>Context Length</span>
        <input type="number" class="input-ctrl mono" bind:value={ctxSize} min={512} step={512} />
      </label>

      <label class="field wide">
        <span>Binary Path Override (optional)</span>
        <input
          type="text"
          class="input-ctrl mono"
          bind:value={binaryPathOverride}
          placeholder="Leave empty to resolve llama-server / ovms from PATH"
        />
      </label>
    </div>

    {#if runtimeError || store.runtimeStatus?.detail}
      <div class="inline-note mono" class:err={Boolean(runtimeError)}>
        {runtimeError ?? store.runtimeStatus?.detail}
      </div>
    {/if}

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
          class="cta-btn"
          disabled={!store.connection.connected || runtimeBusy || !selectedModelPath.trim()}
          onclick={() => handleStartRuntime()}
        >
          Start
        </button>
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
  </div>

  <div class="group">
    <div class="group-title">Installed Local Models ({store.installedModels.length})</div>
    {#if store.installedModels.length === 0}
      <div class="placeholder-row">No downloaded models registered yet. Download a model below.</div>
    {:else}
      {#each store.installedModels as m (m.id)}
        <div class="setting-row">
          <div class="setting-info">
            <div class="setting-name mono">{m.file}</div>
            <div class="setting-desc mono">{m.repo} · {formatGiB(m.bytes)} · {m.quant ?? m.format}</div>
          </div>
          <button
            type="button"
            class="action-btn"
            onclick={() => {
              selectedModelPath = m.path;
              modelAlias = m.id;
            }}
          >
            Select for Runtime
          </button>
        </div>
      {/each}
    {/if}
  </div>

  <div class="group">
    <div class="group-head">
      <div class="group-title">Hardware-Ranked GGUF Catalog</div>
      {#if store.hwSnapshot}
        <span class="badge mono">
          {store.hwSnapshot.recommended_backend.toUpperCase()} · {formatGiB(store.hwSnapshot.memory.available_bytes)} RAM free
        </span>
      {/if}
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
        <div class="catalog-row">
          <div class="catalog-main">
            <div class="setting-info">
              <div class="setting-name mono">{rec.id}</div>
              <div class="setting-desc mono">
                {rec.role} · {rec.quant} · need {formatGiB(rec.total_required_bytes)} / {formatGiB(rec.budget_bytes)}
              </div>
            </div>

            <div class="btn-row">
              <span class="fit-tag mono {fit.tone}">{fit.label}</span>
              {#if dl && dl.status === "downloading"}
                <button
                  type="button"
                  class="action-btn"
                  onclick={() => store.cancelDownload(dl.download_id)}
                >
                  Cancel
                </button>
              {:else if dl && dl.status === "completed"}
                <span class="badge mono">Downloaded</span>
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
  </div>
</div>

<style>
  .mr-panel {
    display: flex;
    flex-direction: column;
    gap: 18px;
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
    padding-right: 12px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .group-head .group-title {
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

  .setting-row:last-child,
  .catalog-row:last-child {
    border-bottom: none;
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
  }

  .setting-desc {
    font-size: 11px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .form-grid {
    padding: 12px 14px;
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 10px;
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

  .action-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .action-btn:disabled,
  .cta-btn:disabled {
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
    font-weight: 500;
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

  .badge,
  .fit-tag,
  .status-tag {
    font-size: 10.5px;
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

  .fit-tag.warn {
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
