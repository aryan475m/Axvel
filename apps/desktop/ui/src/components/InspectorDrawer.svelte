<script lang="ts">
  import { store } from "../lib/store.svelte";

  let filterText = $state("");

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

  let filteredToolRuns = $derived.by(() => {
    const q = filterText.trim().toLowerCase();
    if (!q) return store.toolRuns;
    return store.toolRuns.filter(
      (r) =>
        r.name.toLowerCase().includes(q) ||
        (r.summary && r.summary.toLowerCase().includes(q)),
    );
  });

  const actions = [
    {
      id: "diff",
      label: "Diff Review",
      hint: "Batch B",
      run: () => store.openSettings("general"),
    },
    {
      id: "files",
      label: "Workspace Files",
      hint: "Browse",
      run: () => void store.browseWorkspace(),
    },
    {
      id: "telemetry",
      label: "Hardware & Telemetry",
      hint: "Refresh",
      run: () => void store.refreshTelemetry(),
    },
    {
      id: "skills",
      label: "Skills & MCP",
      hint: "Open",
      run: () => store.openSkillsMcp(),
    },
  ];

  let visibleActions = $derived.by(() => {
    const q = filterText.trim().toLowerCase();
    if (!q) return actions;
    return actions.filter((a) => a.label.toLowerCase().includes(q));
  });
</script>

<aside class="inspector">
  <div class="search-wrap">
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <circle cx="7" cy="7" r="4.5" stroke="currentColor" stroke-width="1.3" />
      <path d="M10.5 10.5L13.5 13.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" />
    </svg>
    <input
      type="text"
      bind:value={filterText}
      placeholder="Filter actions or tool runs…"
      aria-label="Filter inspector"
    />
  </div>

  <section class="panel-section">
    <div class="section-head">
      <span>Quick Actions</span>
    </div>
    <div class="action-list">
      {#each visibleActions as act (act.id)}
        <button type="button" class="action-row" onclick={act.run}>
          <span>{act.label}</span>
          <span class="action-hint mono">{act.hint}</span>
        </button>
      {/each}
    </div>
  </section>

  <section class="panel-section">
    <div class="section-head">
      <span>Hardware &amp; Runtime</span>
      <button
        type="button"
        class="mini-btn"
        title="Refresh hardware snapshot"
        disabled={!store.connection.connected}
        onclick={() => store.refreshTelemetry()}
      >
        ↻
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
            {store.hwSnapshot.cpu.logical_cores} threads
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
                ({formatGiB(primaryGpu.vram_total_bytes)}G)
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
            {#if store.runtimeStatus?.effective_kv_profile}
              · {store.runtimeStatus.effective_kv_profile}
            {/if}
          </span>
        </div>
        <div class="hw-row">
          <span class="hw-k">Daemon</span>
          <span class="hw-v mono">
            {store.connection.connected
              ? `v${store.connection.daemon_version ?? "0.1.0"} · seq ${store.lastSeq}`
              : "disconnected"}
          </span>
        </div>
      {:else}
        <div class="hw-empty">Waiting for hardware probe…</div>
      {/if}
    </div>
  </section>

  <section class="panel-section activity-section">
    <div class="section-head">
      <span>Background Activity</span>
      <span class="count mono">{filteredToolRuns.length}</span>
    </div>

    <div class="activity-list">
      {#if filteredToolRuns.length === 0}
        <div class="empty-activity">No tool runs recorded yet.</div>
      {:else}
        {#each filteredToolRuns as run (run.callId)}
          <div class="run-row">
            <span
              class="run-dot"
              class:running={run.status === "running"}
              class:ok={run.status === "ok"}
              class:err={run.status === "error"}
            ></span>
            <div class="run-body">
              <div class="run-top">
                <span class="run-name mono">{run.name}</span>
                <span class="run-status mono">{run.status}</span>
              </div>
              {#if run.summary}
                <div class="run-summary">{run.summary}</div>
              {/if}
            </div>
          </div>
        {/each}
      {/if}
    </div>
  </section>
</aside>

<style>
  .inspector {
    width: 300px;
    flex-shrink: 0;
    background: var(--bg-chrome);
    padding: 6px 10px 10px 4px;
    display: flex;
    flex-direction: column;
    gap: 14px;
    min-height: 0;
    overflow-y: auto;
  }

  .search-wrap {
    height: 32px;
    padding: 0 10px;
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    gap: 7px;
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .search-wrap input {
    flex: 1;
    min-width: 0;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 12px;
    outline: none;
  }

  .search-wrap input::placeholder {
    color: var(--text-muted);
  }

  .panel-section {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .section-head {
    padding: 0 4px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 11px;
    font-weight: 500;
    color: var(--text-muted);
  }

  .mini-btn {
    border: none;
    background: transparent;
    color: var(--text-muted);
    padding: 0 4px;
    border-radius: 4px;
    font-size: 12px;
  }

  .mini-btn:hover:not(:disabled) {
    color: var(--text-primary);
    background: var(--bg-hover);
  }

  .action-list {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .action-row {
    height: 30px;
    padding: 0 9px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-secondary);
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 12.5px;
    transition: background-color 110ms ease, color 110ms ease;
  }

  .action-row:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .action-hint {
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .hw-card {
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 7px;
  }

  .hw-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    font-size: 11.5px;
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

  .activity-section {
    flex: 1;
    min-height: 0;
  }

  .count {
    font-size: 10.5px;
  }

  .activity-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
    overflow-y: auto;
  }

  .empty-activity {
    padding: 10px 4px;
    font-size: 12px;
    color: var(--text-muted);
  }

  .run-row {
    padding: 7px 9px;
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    display: flex;
    align-items: flex-start;
    gap: 8px;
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
    gap: 2px;
  }

  .run-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
  }

  .run-name {
    font-size: 11.5px;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .run-status {
    font-size: 10px;
    color: var(--text-muted);
  }

  .run-summary {
    font-size: 11px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
