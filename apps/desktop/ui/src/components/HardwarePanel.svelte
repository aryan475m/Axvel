<script lang="ts">
  import { store } from "../lib/store.svelte";
  import type { IsolationLevel } from "../lib/types";
  import ProblemsList from "./ProblemsList.svelte";

  function formatIsolation(level: IsolationLevel | null): string {
    switch (level) {
      case "job_object":
        return "Job Object (kill-on-close)";
      case "process_group":
        return "Process Group";
      case "sandboxed":
        return "Sandboxed";
      case "unsandboxed":
        return "Unsandboxed";
      default:
        return "—";
    }
  }

  function formatGiB(bytes: number): string {
    return (bytes / 1024 ** 3).toFixed(1);
  }

  let primaryGpu = $derived.by(() => {
    const snap = store.hwSnapshot;
    if (!snap || snap.gpus.length === 0) return null;
    return snap.gpus[0];
  });

  let ramText = $derived.by(() => {
    const tel = store.hwTelemetry;
    if (tel && tel.ram_total_bytes > 0) {
      return `${formatGiB(tel.ram_used_bytes)} / ${formatGiB(tel.ram_total_bytes)} GB`;
    }
    const snap = store.hwSnapshot;
    if (!snap) return "—";
    const used = Math.max(0, snap.memory.total_bytes - snap.memory.available_bytes);
    return `${formatGiB(used)} / ${formatGiB(snap.memory.total_bytes)} GB`;
  });
</script>

<div class="hw-panel">
  <section class="panel-section">
    <div class="section-head">
      <span>Hardware &amp; Runtime</span>
      <button
        type="button"
        class="mini-btn"
        title="Refresh hardware snapshot"
        disabled={!store.connection.connected}
        onclick={() => void store.refreshTelemetry()}
      >
        ↻ Refresh
      </button>
    </div>

    <div class="hw-card">
      {#if store.hwSnapshot}
        <div class="hw-row">
          <span class="hw-k">Backend</span>
          <span class="hw-v mono">{store.hwSnapshot.recommended_backend.toUpperCase()}</span>
        </div>
        <div class="hw-row">
          <span class="hw-k">CPU</span>
          <span class="hw-v mono" title={store.hwSnapshot.cpu.brand}>
            {store.hwSnapshot.cpu.brand} · {store.hwSnapshot.cpu.logical_cores} threads
            {#if store.hwTelemetry}
              · {Math.round(store.hwTelemetry.cpu_utilization_pct)}%
            {/if}
          </span>
        </div>
        <div class="hw-row">
          <span class="hw-k">RAM</span>
          <span class="hw-v mono">{ramText}</span>
        </div>
        <div class="hw-row">
          <span class="hw-k">GPU</span>
          <span class="hw-v mono" title={primaryGpu?.name ?? "None"}>
            {#if primaryGpu}
              {primaryGpu.name}
              {#if primaryGpu.vram_total_bytes > 0}
                ({formatGiB(primaryGpu.vram_total_bytes)} GB)
              {/if}
            {:else}
              CPU fallback
            {/if}
          </span>
        </div>
        <div class="hw-row">
          <span class="hw-k">Runtime</span>
          <span class="hw-v mono">
            {store.runtimeStatus?.state ?? "stopped"}
            {#if store.runtimeStatus?.active_model_id}
              · {store.runtimeStatus.active_model_id}
            {/if}
            {#if store.runtimeStatus?.effective_kv_profile}
              · {store.runtimeStatus.effective_kv_profile}
            {/if}
          </span>
        </div>
        <div class="hw-row">
          <span class="hw-k">Active Model</span>
          <span class="hw-v mono">{store.activeModelLabel}</span>
        </div>
        <div class="hw-row">
          <span class="hw-k">Inference Slots</span>
          <span class="hw-v mono">
            {store.slotUtilization.local_in_use}/{store.slotUtilization.local_max} local ·
            {store.slotUtilization.cloud_in_use}/{store.slotUtilization.cloud_max} cloud
          </span>
        </div>
        <div class="hw-row">
          <span class="hw-k">Process Isolation</span>
          <span class="hw-v mono">{formatIsolation(store.defaultIsolation)}</span>
        </div>
        <div class="hw-row">
          <span class="hw-k">Daemon</span>
          <span class="hw-v mono">
            {store.connection.connected
              ? `v${store.connection.daemon_version ?? store.appVersion} (${store.connection.mode}) · seq ${store.lastSeq}`
              : "disconnected"}
          </span>
        </div>
        <div class="hw-row">
          <span class="hw-k">LSP Diagnostics</span>
          <span class="hw-v mono">
            {#if store.diagnosticsErrors > 0 || store.diagnosticsWarnings > 0}
              <span class="diag-inline">
                <span
                  class="diag-dot-inline"
                  class:err={store.diagnosticsErrors > 0}
                  class:warn={store.diagnosticsErrors === 0 && store.diagnosticsWarnings > 0}
                ></span>
                {store.diagnosticsErrors} errors · {store.diagnosticsWarnings} warn
              </span>
            {:else}
              Clean ({store.lspServers.filter((s) => s.state === "running").length} active)
            {/if}
          </span>
        </div>
      {:else}
        <div class="hw-empty">Waiting for hardware probe…</div>
      {/if}
    </div>

    <div class="quick-links">
      <button type="button" class="link-btn" onclick={() => store.openModelsRuntime()}>
        Open Models &amp; Runtime
      </button>
      <button type="button" class="link-btn" onclick={() => store.openSkillsMcp()}>
        Open Skills &amp; MCP
      </button>
    </div>
  </section>

  {#if store.diagnostics.length > 0}
    <section class="panel-section">
      <ProblemsList title="Problems" defaultExpanded={false} compact={true} />
    </section>
  {/if}

  <section class="panel-section tasks-section">
    <div class="section-head">
      <span>Background Tasks</span>
      <span class="count mono">{store.backgroundTasks.length}</span>
    </div>

    <div class="activity-list">
      {#if store.backgroundTasks.length === 0}
        <div class="empty-activity">No active or recent background tasks.</div>
      {:else}
        {#each store.backgroundTasks as task (task.id)}
          <div class="run-row">
            <span
              class="run-dot"
              class:running={task.status === "running"}
              class:ok={task.status === "ok"}
              class:err={task.status === "error"}
            ></span>
            <div class="run-body">
              <div class="run-top">
                <span class="run-name mono">{task.title}</span>
                {#if task.cancellableId}
                  <button
                    type="button"
                    class="mini-cancel mono"
                    onclick={() => void store.cancelDownload(task.cancellableId ?? "")}
                  >
                    Cancel
                  </button>
                {:else}
                  <span class="run-status mono">{task.kind}</span>
                {/if}
              </div>
              {#if task.detail}
                <div class="run-summary">{task.detail}</div>
              {/if}
              {#if task.progressPct !== null && task.progressPct !== undefined}
                <div class="task-bar">
                  <div class="task-fill" style={`width: ${task.progressPct}%`}></div>
                </div>
              {/if}
            </div>
          </div>
        {/each}
      {/if}
    </div>
  </section>
</div>

<style>
  .hw-panel {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 18px;
  }

  .panel-section {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .section-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 11.5px;
    font-weight: 500;
    color: var(--text-muted);
  }

  .mini-btn {
    height: 24px;
    padding: 0 8px;
    border: 1px solid var(--border-subtle);
    border-radius: 5px;
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11px;
  }

  .mini-btn:hover:not(:disabled) {
    color: var(--text-primary);
    border-color: var(--border-strong);
    background: var(--bg-hover);
  }

  .hw-card {
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .hw-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
    font-size: 12px;
  }

  .hw-k {
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .hw-v {
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    text-align: right;
  }

  .hw-empty {
    font-size: 12px;
    color: var(--text-muted);
  }

  .diag-inline {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .diag-dot-inline {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--text-muted);
  }

  .diag-dot-inline.err {
    background: var(--status-err);
  }

  .diag-dot-inline.warn {
    background: var(--status-warn);
  }

  .quick-links {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }

  .link-btn {
    height: 28px;
    padding: 0 11px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11.5px;
  }

  .link-btn:hover {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .tasks-section {
    flex: 1;
    min-height: 0;
  }

  .count {
    font-size: 11px;
  }

  .activity-list {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .empty-activity {
    padding: 14px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    font-size: 12px;
    color: var(--text-muted);
  }

  .run-row {
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    display: flex;
    align-items: flex-start;
    gap: 9px;
  }

  .run-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    margin-top: 5px;
    flex-shrink: 0;
  }

  .run-dot.running {
    background: var(--text-primary);
  }

  .run-dot.ok {
    background: var(--status-ok);
  }

  .run-dot.err {
    background: var(--status-err);
  }

  .run-body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .run-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .run-name {
    font-size: 12px;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .run-status {
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .mini-cancel {
    border: 1px solid var(--border-subtle);
    border-radius: 4px;
    background: var(--bg-chrome);
    color: var(--text-secondary);
    font-size: 10.5px;
    padding: 1px 6px;
  }

  .mini-cancel:hover {
    color: var(--text-primary);
    border-color: var(--border-strong);
  }

  .run-summary {
    font-size: 11.5px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .task-bar {
    height: 3px;
    border-radius: 999px;
    background: var(--bg-chrome);
    overflow: hidden;
  }

  .task-fill {
    height: 100%;
    background: var(--cta-bg);
  }
</style>
