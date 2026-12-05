<script lang="ts">
  import { store } from "../lib/store.svelte";

  let query = $state("");
  let reloading = $state(false);
  let restartingServer = $state<string | null>(null);

  let filteredSkills = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) return store.skills;
    return store.skills.filter(
      (s) =>
        s.name.toLowerCase().includes(q) ||
        s.trigger.toLowerCase().includes(q) ||
        s.source_path.toLowerCase().includes(q),
    );
  });

  let filteredMcp = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) return store.mcpServers;
    return store.mcpServers.filter(
      (m) =>
        m.name.toLowerCase().includes(q) ||
        m.transport_kind.toLowerCase().includes(q),
    );
  });

  async function handleReloadSkills(): Promise<void> {
    reloading = true;
    try {
      await store.reloadSkillsList();
    } finally {
      reloading = false;
    }
  }

  async function handleRestartMcp(name: string): Promise<void> {
    restartingServer = name;
    try {
      await store.restartMcp(name);
    } finally {
      restartingServer = null;
    }
  }
</script>

<div class="skills-view">
  <div class="view-inner">
    <div class="view-header">
      <div class="header-left">
        <button type="button" class="back-btn" onclick={() => store.backToSession()}>
          ← Back to session
        </button>
        <div>
          <h1>Skills &amp; MCP</h1>
          <p>Progressive workspace skills and supervised MCP tool servers.</p>
        </div>
      </div>

      <div class="header-actions">
        <input
          type="text"
          class="search-input"
          bind:value={query}
          placeholder="Search skills or servers…"
        />
        <button
          type="button"
          class="reload-btn"
          disabled={reloading || !store.connection.connected}
          onclick={() => handleReloadSkills()}
        >
          {reloading ? "Reloading…" : "Reload Skills"}
        </button>
      </div>
    </div>

    <section class="catalog-section">
      <div class="catalog-head">
        <h2>Skills</h2>
        <span class="count-pill mono">{filteredSkills.length}</span>
      </div>

      {#if filteredSkills.length === 0}
        <div class="empty-box">
          No skills discovered in <span class="mono">~/.axvel/skills</span> or workspace
          <span class="mono">.axvel/skills</span>.
        </div>
      {:else}
        <div class="card-grid">
          {#each filteredSkills as skill (skill.name)}
            <div class="card">
              <div class="card-top">
                <span class="card-title mono">{skill.name}</span>
              </div>
              <p class="card-desc">{skill.trigger}</p>
              <div class="card-path mono" title={skill.source_path}>{skill.source_path}</div>
            </div>
          {/each}
        </div>
      {/if}
    </section>

    <section class="catalog-section">
      <div class="catalog-head">
        <h2>MCP Servers</h2>
        <span class="count-pill mono">{filteredMcp.length}</span>
      </div>

      {#if filteredMcp.length === 0}
        <div class="empty-box">No MCP servers configured.</div>
      {:else}
        <div class="card-grid">
          {#each filteredMcp as srv (srv.name)}
            <div class="card">
              <div class="card-top">
                <div class="srv-title">
                  <span
                    class="srv-dot"
                    class:ok={srv.connected}
                    class:err={!srv.connected}
                  ></span>
                  <span class="card-title mono">{srv.name}</span>
                </div>
                <span class="badge mono">{srv.transport_kind}</span>
              </div>
              <div class="srv-meta mono">
                {srv.tool_count} tool{srv.tool_count === 1 ? "" : "s"} · schema v{srv.schema_version}
              </div>
              {#if srv.last_error}
                <div class="srv-err mono">{srv.last_error}</div>
              {/if}
              <div class="card-footer">
                <button
                  type="button"
                  class="restart-btn"
                  disabled={restartingServer === srv.name}
                  onclick={() => handleRestartMcp(srv.name)}
                >
                  {restartingServer === srv.name ? "Restarting…" : "Restart"}
                </button>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </section>
  </div>
</div>

<style>
  .skills-view {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 28px 28px 36px;
  }

  .view-inner {
    max-width: 900px;
    margin: 0 auto;
    display: flex;
    flex-direction: column;
    gap: 28px;
  }

  .view-header {
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    gap: 16px;
    flex-wrap: wrap;
    padding-bottom: 18px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .header-left {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .back-btn {
    align-self: flex-start;
    height: 26px;
    padding: 0 9px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 12px;
  }

  .back-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
    border-color: var(--border-strong);
  }

  h1 {
    margin: 0;
    font-size: 18px;
    font-weight: 600;
    letter-spacing: -0.015em;
  }

  .header-left p {
    margin: 4px 0 0;
    font-size: 12.5px;
    color: var(--text-secondary);
  }

  .header-actions {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .search-input {
    width: 220px;
    height: 32px;
    padding: 0 10px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 12.5px;
  }

  .search-input::placeholder {
    color: var(--text-muted);
  }

  .reload-btn {
    height: 32px;
    padding: 0 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--cta-bg);
    background: var(--cta-bg);
    color: var(--cta-text);
    font-size: 12px;
    font-weight: 500;
  }

  .reload-btn:hover:not(:disabled) {
    background: var(--cta-hover);
  }

  .reload-btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .catalog-section {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .catalog-head {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .catalog-head h2 {
    margin: 0;
    font-size: 13.5px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .count-pill {
    font-size: 11px;
    padding: 1px 7px;
    border-radius: 999px;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .empty-box {
    padding: 20px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    font-size: 12.5px;
    color: var(--text-muted);
  }

  .card-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
    gap: 10px;
  }

  .card {
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .card-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .srv-title {
    display: flex;
    align-items: center;
    gap: 7px;
  }

  .srv-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
  }

  .srv-dot.ok {
    background: var(--status-ok);
  }

  .srv-dot.err {
    background: var(--status-err);
  }

  .card-title {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .badge {
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 4px;
    background: var(--bg-elevated);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .card-desc {
    margin: 0;
    font-size: 12px;
    color: var(--text-secondary);
    line-height: 1.45;
  }

  .card-path {
    margin-top: auto;
    font-size: 10.5px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .srv-meta {
    font-size: 11.5px;
    color: var(--text-secondary);
  }

  .srv-err {
    font-size: 11px;
    color: var(--status-err);
  }

  .card-footer {
    margin-top: auto;
    padding-top: 4px;
  }

  .restart-btn {
    height: 26px;
    padding: 0 10px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-elevated);
    color: var(--text-primary);
    font-size: 11.5px;
  }

  .restart-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }
</style>
