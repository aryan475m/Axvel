<script lang="ts">
  import { store } from "../lib/store.svelte";

  function formatRelative(iso: string): string {
    const ms = Date.now() - Date.parse(iso);
    if (!Number.isFinite(ms) || ms < 60_000) return "now";
    const mins = Math.floor(ms / 60_000);
    if (mins < 60) return `${mins}m`;
    const hrs = Math.floor(mins / 60);
    if (hrs < 24) return `${hrs}h`;
    return `${Math.floor(hrs / 24)}d`;
  }

  let healthTone = $derived.by(() => {
    if (!store.connection.connected) {
      return store.connection.connection_state === "reconnecting" ? "warn" : "err";
    }
    if (store.connection.mode === "embedded") return "warn";
    return "ok";
  });

  let healthTooltip = $derived.by(() => {
    const c = store.connection;
    if (!c.connected) {
      return c.error ?? "Daemon disconnected — click to manage connection";
    }
    const ver = c.daemon_version ?? store.appVersion;
    if (c.target_kind === "remote") {
      const rtt = c.latency_ms != null ? ` · ${c.latency_ms}ms` : "";
      return `Remote ${c.profile_name ?? "daemon"} v${ver}${rtt} · seq ${store.lastSeq}`;
    }
    return `axveld v${ver} (${c.mode}) · seq ${store.lastSeq}`;
  });
</script>

<aside class="sidebar">
  <div class="top-actions">
    <button
      type="button"
      class="new-session-btn"
      onclick={() => store.startNewSession()}
    >
      <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
        <path d="M8 3V13M3 8H13" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
      </svg>
      <span>New Session</span>
    </button>

    <nav class="nav-links" aria-label="Workstation views">
      <button
        type="button"
        class="nav-row"
        class:active={store.activeView === "skills_mcp"}
        onclick={() => store.openSkillsMcp()}
      >
        <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <path
            d="M6.2 2.5L2.5 6.2L6.2 9.9M9.8 6.1L13.5 9.8L9.8 13.5"
            stroke="currentColor"
            stroke-width="1.35"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </svg>
        <span>Skills &amp; MCP</span>
        {#if store.activeSkillsCount + store.enabledMcpCount > 0}
          <span class="nav-count mono">{store.activeSkillsCount + store.enabledMcpCount}</span>
        {/if}
      </button>

      <button
        type="button"
        class="nav-row"
        class:active={store.activeView === "models_runtime"}
        onclick={() => store.openModelsRuntime()}
      >
        <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <rect x="2.5" y="2.5" width="4.5" height="4.5" rx="1" stroke="currentColor" stroke-width="1.3" />
          <rect x="9" y="2.5" width="4.5" height="4.5" rx="1" stroke="currentColor" stroke-width="1.3" />
          <rect x="2.5" y="9" width="4.5" height="4.5" rx="1" stroke="currentColor" stroke-width="1.3" />
          <rect x="9" y="9" width="4.5" height="4.5" rx="1" stroke="currentColor" stroke-width="1.3" />
        </svg>
        <span>Models &amp; Runtime</span>
        {#if store.installedModels.length > 0}
          <span class="nav-count mono">{store.installedModels.length}</span>
        {/if}
      </button>
    </nav>
  </div>

  <div class="sessions-scroll">
    {#if store.workspaceSessions.length === 0}
      <div class="empty-sessions">No sessions yet</div>
    {:else}
      {#if store.activeSessions.length > 0}
        <div class="group-label">Active</div>
        <div class="session-group">
          {#each store.activeSessions as session (session.id)}
            {@const isActive =
              store.activeView === "session" && session.id === store.activeSessionId}
            {@const isPinned = store.isSessionPinned(session.id)}
            {@const liveState = store.sessionStatus(session.id)}
            {@const isWorktree =
              store.gitStatus?.repo_root &&
              session.workspace_root.replace(/\\/g, "/").toLowerCase() !==
                store.gitStatus.repo_root.replace(/\\/g, "/").toLowerCase()}
            <div class="session-row" class:active={isActive}>
              <button
                type="button"
                class="session-btn"
                onclick={() => store.selectSession(session.id)}
                title={`${session.title} · ${liveState}`}
              >
                <span
                  class="state-dot"
                  class:running={liveState === "running"}
                  class:approval={liveState === "approval"}
                  aria-hidden="true"
                ></span>
                <span class="session-title">{session.title}</span>
                {#if liveState === "approval"}
                  <span class="state-badge approval mono">Approve</span>
                {:else if liveState === "running"}
                  <span class="state-badge running mono">Run</span>
                {:else if isWorktree}
                  <span class="state-badge wt mono">WT</span>
                {/if}
              </button>
              <div class="row-right">
                <span class="session-age mono">{formatRelative(session.updated_at)}</span>
                <div class="row-actions">
                  <button
                    type="button"
                    class="row-icon"
                    class:pinned={isPinned}
                    title={isPinned ? "Unpin" : "Pin session"}
                    aria-label={isPinned ? "Unpin session" : "Pin session"}
                    onclick={() => store.togglePinSession(session.id)}
                  >
                    •
                  </button>
                  <button
                    type="button"
                    class="row-icon delete"
                    title="Delete session"
                    aria-label="Delete session"
                    onclick={() => store.removeSession(session.id)}
                  >
                    ×
                  </button>
                </div>
              </div>
            </div>
          {/each}
        </div>
      {/if}

      {#if store.recentSessions.length > 0}
        <div class="group-label">Recent</div>
        <div class="session-group">
          {#each store.recentSessions as session (session.id)}
            {@const isPinned = store.isSessionPinned(session.id)}
            {@const liveState = store.sessionStatus(session.id)}
            {@const isWorktree =
              store.gitStatus?.repo_root &&
              session.workspace_root.replace(/\\/g, "/").toLowerCase() !==
                store.gitStatus.repo_root.replace(/\\/g, "/").toLowerCase()}
            <div class="session-row">
              <button
                type="button"
                class="session-btn"
                onclick={() => store.selectSession(session.id)}
                title={`${session.title} · ${liveState}`}
              >
                <span
                  class="state-dot"
                  class:running={liveState === "running"}
                  class:approval={liveState === "approval"}
                  aria-hidden="true"
                ></span>
                <span class="session-title">{session.title}</span>
                {#if isWorktree}
                  <span class="state-badge wt mono">WT</span>
                {/if}
              </button>
              <div class="row-right">
                <span class="session-age mono">{formatRelative(session.updated_at)}</span>
                <div class="row-actions">
                  <button
                    type="button"
                    class="row-icon"
                    class:pinned={isPinned}
                    title="Pin session"
                    aria-label="Pin session"
                    onclick={() => store.togglePinSession(session.id)}
                  >
                    •
                  </button>
                  <button
                    type="button"
                    class="row-icon delete"
                    title="Delete session"
                    aria-label="Delete session"
                    onclick={() => store.removeSession(session.id)}
                  >
                    ×
                  </button>
                </div>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    {/if}
  </div>

  <div class="sidebar-footer">
    <button
      type="button"
      class="settings-btn"
      onclick={() => store.openSettings("general")}
    >
      <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
        <circle cx="8" cy="8" r="2.2" stroke="currentColor" stroke-width="1.3" />
        <path
          d="M8 1.8V3.2M8 12.8V14.2M1.8 8H3.2M12.8 8H14.2M3.6 3.6L4.6 4.6M11.4 11.4L12.4 12.4M12.4 3.6L11.4 4.6M4.6 11.4L3.6 12.4"
          stroke="currentColor"
          stroke-width="1.3"
          stroke-linecap="round"
        />
      </svg>
      <span>Settings</span>
    </button>

    <button
      type="button"
      class="health-btn"
      title={healthTooltip}
      aria-label={healthTooltip}
      onclick={() => {
        if (!store.connection.connected) {
          void store.reconnect();
        } else {
          store.openHardwareTab();
        }
      }}
    >
      <span class="health-dot {healthTone}"></span>
    </button>
  </div>
</aside>

<style>
  .sidebar {
    width: 250px;
    flex-shrink: 0;
    background: var(--bg-chrome);
    display: flex;
    flex-direction: column;
    min-height: 0;
    padding: 6px 10px 10px;
    gap: 10px;
  }

  .top-actions {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .new-session-btn {
    width: 100%;
    height: 34px;
    padding: 0 12px;
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-primary);
    font-size: 12.5px;
    font-weight: 500;
    display: flex;
    align-items: center;
    gap: 8px;
    transition: background-color 120ms ease, border-color 120ms ease;
  }

  .new-session-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .new-session-btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .nav-links {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .nav-row {
    width: 100%;
    height: 30px;
    padding: 0 10px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-secondary);
    display: flex;
    align-items: center;
    gap: 9px;
    font-size: 12.5px;
    text-align: left;
    transition: background-color 110ms ease, color 110ms ease;
  }

  .nav-row:hover,
  .nav-row.active {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .nav-count {
    margin-left: auto;
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .sessions-scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding-right: 2px;
  }

  .empty-sessions {
    padding: 18px 10px;
    font-size: 12px;
    color: var(--text-muted);
  }

  .group-label {
    padding: 10px 10px 4px;
    font-size: 10.5px;
    font-weight: 500;
    letter-spacing: 0.04em;
    color: var(--text-muted);
  }

  .session-group {
    display: flex;
    flex-direction: column;
    gap: 1px;
  }

  .session-row {
    height: 30px;
    border-radius: var(--radius-sm);
    display: flex;
    align-items: center;
    padding: 0 6px 0 10px;
    gap: 6px;
    transition: background-color 110ms ease;
  }

  .session-row:hover {
    background: var(--bg-hover);
  }

  .session-row.active {
    background: var(--bg-hover);
  }

  .session-btn {
    flex: 1;
    min-width: 0;
    height: 100%;
    border: none;
    background: transparent;
    padding: 0;
    text-align: left;
    display: flex;
    align-items: center;
    gap: 7px;
  }

  .state-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--border-strong);
    flex-shrink: 0;
  }

  .state-dot.running {
    background: var(--status-ok);
  }

  .state-dot.approval {
    background: var(--status-warn);
  }

  .state-badge {
    font-size: 9.5px;
    padding: 0 5px;
    border-radius: 4px;
    flex-shrink: 0;
  }

  .state-badge.approval {
    background: var(--status-warn-bg);
    color: var(--status-warn);
  }

  .state-badge.running {
    background: var(--status-ok-bg);
    color: var(--status-ok);
  }

  .state-badge.wt {
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-muted);
  }

  .session-title {
    font-size: 12.5px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .session-row.active .session-title,
  .session-row:hover .session-title {
    color: var(--text-primary);
  }

  .row-right {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: flex-end;
    flex-shrink: 0;
    min-width: 30px;
  }

  .session-age {
    font-size: 11px;
    color: var(--text-muted);
  }

  .row-actions {
    display: none;
    align-items: center;
    gap: 2px;
  }

  .session-row:hover .session-age {
    display: none;
  }

  .session-row:hover .row-actions {
    display: flex;
  }

  .row-icon {
    width: 18px;
    height: 18px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-muted);
    font-size: 13px;
    line-height: 1;
    display: grid;
    place-items: center;
  }

  .row-icon:hover {
    color: var(--text-primary);
    background: var(--bg-elevated);
  }

  .row-icon.pinned {
    color: var(--text-primary);
  }

  .row-icon.delete:hover {
    color: var(--status-err);
  }

  .sidebar-footer {
    padding-top: 6px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .settings-btn {
    flex: 1;
    height: 32px;
    padding: 0 10px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-secondary);
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 12.5px;
    text-align: left;
    transition: background-color 110ms ease, color 110ms ease;
  }

  .settings-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .health-btn {
    width: 28px;
    height: 28px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    display: grid;
    place-items: center;
  }

  .health-btn:hover {
    background: var(--bg-hover);
  }

  .health-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
  }

  .health-dot.ok {
    background: var(--status-ok);
  }

  .health-dot.warn {
    background: var(--status-warn);
  }

  .health-dot.err {
    background: var(--status-err);
  }
</style>
