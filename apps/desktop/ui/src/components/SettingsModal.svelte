<script lang="ts">
  import { formatCompactTokens, formatExactTokens } from "../lib/format";
  import { store } from "../lib/store.svelte";
  import type { SettingsTab } from "../lib/types";
  import ExtensionsPanel from "./ExtensionsPanel.svelte";
  import ModelsRuntimePanel from "./ModelsRuntimePanel.svelte";
  import ProvidersPanel from "./ProvidersPanel.svelte";

  const tabs: { id: SettingsTab; label: string }[] = [
    { id: "general", label: "General" },
    { id: "models", label: "Models & Runtime" },
    { id: "providers", label: "Providers & Keys" },
    { id: "extensions", label: "MCP & Skills" },
    { id: "usage", label: "Usage" },
    { id: "permissions", label: "Permissions" },
    { id: "hooks_lsp", label: "Hooks & LSP" },
    { id: "appearance", label: "Appearance" },
    { id: "shortcuts", label: "Shortcuts" },
  ];

  function selectTab(id: SettingsTab): void {
    store.settingsTab = id;
    if (id === "hooks_lsp") {
      void store.refreshLspAndHooks();
    } else if (id === "usage") {
      void store.refreshUsageSummary();
    } else if (id === "extensions") {
      void store.refreshSkillsAndMcp();
    }
  }

  function formatMb(bytes: number): string {
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }

  function handleBackdropClick(e: MouseEvent): void {
    if (e.target === e.currentTarget) {
      store.closeSettings();
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="modal-backdrop" onclick={handleBackdropClick}>
  <div class="modal" role="dialog" aria-modal="true" aria-label="Settings">
    <nav class="modal-nav" aria-label="Settings categories">
      <div class="modal-nav-title">Settings</div>
      {#each tabs as tab (tab.id)}
        <button
          type="button"
          class="nav-item"
          class:active={store.settingsTab === tab.id}
          onclick={() => selectTab(tab.id)}
        >
          {tab.label}
        </button>
      {/each}
    </nav>

    <div class="modal-content">
      <div class="modal-head">
        <h2>{tabs.find((t) => t.id === store.settingsTab)?.label}</h2>
        <button
          type="button"
          class="close-btn"
          aria-label="Close settings"
          onclick={() => store.closeSettings()}
        >
          ×
        </button>
      </div>

      <div class="modal-body">
        {#if !store.connection.connected}
          <div class="modal-conn-banner" role="alert">
            <div class="modal-conn-msg">
              <span class="modal-conn-dot"></span>
              <span>{store.connection.error ?? "Daemon disconnected. Reconnect to refresh providers, models, and diagnostics."}</span>
            </div>
            <button
              type="button"
              class="action-btn"
              disabled={store.connecting}
              onclick={() => store.reconnect()}
            >
              {store.connecting ? "Reconnecting…" : "Reconnect"}
            </button>
          </div>
        {/if}

        {#if store.settingsTab === "general"}
          <div class="group">
            <div class="group-title">Workspace &amp; Daemon</div>
            <div class="setting-row">
              <div class="setting-info">
                <div class="setting-name">Default Execution Mode</div>
                <div class="setting-desc">Auto handles simple edits directly and plans complex multi-file tasks.</div>
              </div>
              <div class="segmented">
                <button
                  type="button"
                  class:active={store.draftMode === "auto"}
                  onclick={() => store.setMode("auto")}
                >
                  Auto
                </button>
                <button
                  type="button"
                  class:active={store.draftMode === "plan"}
                  onclick={() => store.setMode("plan")}
                >
                  Plan
                </button>
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-info">
                <div class="setting-name">Active Workspace</div>
                <div class="setting-desc mono">{store.activeWorkspace || "None selected"}</div>
              </div>
              <button
                type="button"
                class="action-btn"
                onclick={() => store.browseWorkspace()}
              >
                Change…
              </button>
            </div>

            <div class="setting-row">
              <div class="setting-info">
                <div class="setting-name">IPC Transport</div>
                <div class="setting-desc mono">
                  {store.connection.mode} · {store.connection.endpoint ?? "disconnected"}
                </div>
              </div>
              <button
                type="button"
                class="action-btn"
                onclick={() => store.reconnect()}
              >
                Reconnect
              </button>
            </div>
          </div>

          <div class="group">
            <div class="group-head">
              <div class="group-title">Daemon Diagnostics</div>
              <button
                type="button"
                class="link-btn"
                disabled={!store.connection.connected}
                onclick={() => store.runDoctor()}
              >
                Run doctor
              </button>
            </div>
            {#if store.doctorResult}
              {#each store.doctorResult.checks as chk (chk.name)}
                <div class="setting-row">
                  <div class="setting-info">
                    <div class="setting-name mono">{chk.name}</div>
                    <div class="setting-desc">{chk.message}</div>
                  </div>
                  <span class="status-tag mono" class:ok={chk.ok} class:err={!chk.ok}>
                    {chk.ok ? "OK" : "FAIL"}
                  </span>
                </div>
              {/each}
            {:else}
              <div class="placeholder-row">Click Run doctor to inspect SQLite, hardware probe, and providers.</div>
            {/if}
          </div>

          <div class="group">
            <div class="group-head">
              <div class="group-title">Updates</div>
              {#if store.updateStatus === "up_to_date"}
                <span class="status-tag mono ok">UP TO DATE</span>
              {:else if store.updateStatus === "available"}
                <span class="status-tag mono warn">UPDATE AVAILABLE</span>
              {:else if store.updateStatus === "ready_to_restart"}
                <span class="status-tag mono ok">READY TO RESTART</span>
              {:else if store.updateStatus === "error"}
                <span class="status-tag mono err">ERROR</span>
              {/if}
            </div>

            <div class="setting-row">
              <div class="setting-info">
                <div class="setting-name">
                  Axvel Desktop <span class="badge mono" style="margin-left: 6px;">v{store.appVersion}</span>
                </div>
                <div class="setting-desc">
                  {#if store.updateStatus === "checking"}
                    Checking GitHub Releases for updates…
                  {:else if store.updateStatus === "up_to_date"}
                    You are running the latest version of Axvel.
                  {:else if store.updateStatus === "available" && store.updateInfo}
                    Version <span class="mono">v{store.updateInfo.version}</span> is ready to download and install.
                  {:else if store.updateStatus === "downloading"}
                    Downloading update…
                    {#if store.updateProgress}
                      <span class="mono">
                        {#if store.updateProgress.pct !== null}
                          {store.updateProgress.pct}%
                        {/if}
                        {#if store.updateProgress.total}
                          ({formatMb(store.updateProgress.downloaded)} / {formatMb(store.updateProgress.total)})
                        {:else if store.updateProgress.downloaded > 0}
                          ({formatMb(store.updateProgress.downloaded)})
                        {/if}
                      </span>
                    {/if}
                  {:else if store.updateStatus === "ready_to_restart" && store.updateInfo}
                    Update <span class="mono">v{store.updateInfo.version}</span> installed. Restart Axvel to finish applying it.
                  {:else if store.updateStatus === "error"}
                    {store.updateError ?? "Could not check for updates."}
                  {:else}
                    Signed automatic updates via GitHub Releases.
                  {/if}
                </div>
              </div>

              <div class="update-actions">
                {#if store.updateStatus === "ready_to_restart"}
                  <button
                    type="button"
                    class="cta-btn"
                    onclick={() => void store.confirmRestartForUpdate()}
                  >
                    Restart Now
                  </button>
                {:else if store.updateInfo && (store.updateStatus === "available" || store.updateStatus === "error")}
                  <button
                    type="button"
                    class="cta-btn"
                    onclick={() => void store.installAvailableUpdate()}
                  >
                    Install &amp; Restart
                  </button>
                {/if}
                <button
                  type="button"
                  class="action-btn"
                  disabled={store.updateStatus === "checking" || store.updateStatus === "downloading"}
                  onclick={() => void store.checkForUpdates(true)}
                >
                  {store.updateStatus === "checking" ? "Checking…" : "Check for Updates"}
                </button>
              </div>
            </div>

            {#if store.updateStatus === "downloading"}
              <div class="update-progress-wrap" aria-label="Update download progress">
                <div class="update-progress-track">
                  <div
                    class="update-progress-fill"
                    class:indeterminate={store.updateProgress?.pct === null}
                    style={store.updateProgress?.pct !== null
                      ? `width: ${store.updateProgress?.pct ?? 0}%`
                      : undefined}
                  ></div>
                </div>
              </div>
            {/if}

            {#if store.updateInfo?.body}
              <div class="update-notes-wrap">
                <div class="update-notes-head">
                  <span>Release Notes · v{store.updateInfo.version}</span>
                  {#if store.updateInfo.date}
                    <span class="mono">{store.updateInfo.date.slice(0, 10)}</span>
                  {/if}
                </div>
                <pre class="update-notes-body">{store.updateInfo.body}</pre>
              </div>
            {/if}
          </div>
        {:else if store.settingsTab === "models"}
          <ModelsRuntimePanel />
        {:else if store.settingsTab === "providers"}
          <ProvidersPanel />
        {:else if store.settingsTab === "extensions"}
          <ExtensionsPanel />
        {:else if store.settingsTab === "usage"}
          {@const summary = store.usageSummary}
          <div class="usage-cards">
            <div class="usage-card">
              <div class="usage-card-label">Today</div>
              <div
                class="usage-card-val mono"
                title={summary ? `${formatExactTokens(summary.today.total_tokens)} tokens` : "0 tokens"}
              >
                {formatCompactTokens(summary?.today.total_tokens ?? 0)}
              </div>
              <div class="usage-card-sub mono">
                {formatCompactTokens(summary?.today.input_tokens ?? 0)} in · {formatCompactTokens(summary?.today.output_tokens ?? 0)} out
              </div>
              <div class="usage-card-meta mono">
                {summary?.today.turn_count ?? 0} {(summary?.today.turn_count ?? 0) === 1 ? "turn" : "turns"} · {Math.round(summary?.today.cache_hit_pct ?? 0)}% cache
              </div>
            </div>

            <div class="usage-card">
              <div class="usage-card-label">Last {summary?.days ?? 7} Days</div>
              <div
                class="usage-card-val mono"
                title={summary ? `${formatExactTokens(summary.last_7_days.total_tokens)} tokens` : "0 tokens"}
              >
                {formatCompactTokens(summary?.last_7_days.total_tokens ?? 0)}
              </div>
              <div class="usage-card-sub mono">
                {formatCompactTokens(summary?.last_7_days.input_tokens ?? 0)} in · {formatCompactTokens(summary?.last_7_days.output_tokens ?? 0)} out
              </div>
              <div class="usage-card-meta mono">
                {summary?.last_7_days.turn_count ?? 0} {(summary?.last_7_days.turn_count ?? 0) === 1 ? "turn" : "turns"} · {Math.round(summary?.last_7_days.cache_hit_pct ?? 0)}% cache
              </div>
            </div>

            <div class="usage-card">
              <div class="usage-card-label">All Time</div>
              <div
                class="usage-card-val mono"
                title={summary ? `${formatExactTokens(summary.all_time.total_tokens)} tokens` : "0 tokens"}
              >
                {formatCompactTokens(summary?.all_time.total_tokens ?? 0)}
              </div>
              <div class="usage-card-sub mono">
                {formatCompactTokens(summary?.all_time.input_tokens ?? 0)} in · {formatCompactTokens(summary?.all_time.output_tokens ?? 0)} out
              </div>
              <div class="usage-card-meta mono">
                {summary?.all_time.turn_count ?? 0} {(summary?.all_time.turn_count ?? 0) === 1 ? "turn" : "turns"} · {Math.round(summary?.all_time.cache_hit_pct ?? 0)}% cache
              </div>
            </div>
          </div>

          <div class="group">
            <div class="group-head">
              <div class="group-title">Usage by Model / Provider</div>
              <button
                type="button"
                class="link-btn"
                disabled={!store.connection.connected || store.usageLoading}
                onclick={() => void store.refreshUsageSummary()}
              >
                {store.usageLoading ? "Refreshing…" : "Refresh"}
              </button>
            </div>
            {#if !summary || summary.by_model.length === 0}
              <div class="placeholder-row">No completed turns with token usage recorded yet.</div>
            {:else}
              <div class="usage-table-wrap">
                <table class="usage-table">
                  <thead>
                    <tr>
                      <th>Model / Provider</th>
                      <th class="num">Input</th>
                      <th class="num">Output</th>
                      <th class="num">Cached</th>
                      <th class="num">Total</th>
                      <th class="num">Turns</th>
                    </tr>
                  </thead>
                  <tbody>
                    {#each summary.by_model as row (`${row.provider_id}::${row.model}`)}
                      <tr>
                        <td>
                          <div class="usage-model mono">{row.model}</div>
                          <div class="usage-prov mono">{row.provider_id}</div>
                        </td>
                        <td class="num mono" title={formatExactTokens(row.input_tokens)}>
                          {formatCompactTokens(row.input_tokens)}
                        </td>
                        <td class="num mono" title={formatExactTokens(row.output_tokens)}>
                          {formatCompactTokens(row.output_tokens)}
                        </td>
                        <td class="num mono" title={`${formatExactTokens(row.cached_tokens)} cached (${Math.round(row.cache_hit_pct)}%)`}>
                          {formatCompactTokens(row.cached_tokens)}
                        </td>
                        <td class="num mono total-col" title={formatExactTokens(row.total_tokens)}>
                          {formatCompactTokens(row.total_tokens)}
                        </td>
                        <td class="num mono">{row.turns}</td>
                      </tr>
                    {/each}
                  </tbody>
                </table>
              </div>
            {/if}
          </div>
        {:else if store.settingsTab === "permissions"}
          <div class="group">
            <div class="group-title">Autonomy &amp; Tool Approvals</div>
            <div class="setting-row">
              <div class="setting-info">
                <div class="setting-name">Autonomy Mode</div>
                <div class="setting-desc">Mirrors the composer autonomy selector across sessions.</div>
              </div>
              <div class="segmented">
                <button
                  type="button"
                  class:active={store.autonomy === "ask"}
                  onclick={() => void store.setAutonomy("ask")}
                >
                  Ask
                </button>
                <button
                  type="button"
                  class:active={store.autonomy === "auto_edit"}
                  onclick={() => void store.setAutonomy("auto_edit")}
                >
                  Auto-Edit
                </button>
                <button
                  type="button"
                  class:active={store.autonomy === "turbo"}
                  onclick={() => void store.setAutonomy("turbo")}
                >
                  Turbo
                </button>
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-info">
                <div class="setting-name">Active Policy Rules</div>
                <div class="setting-desc">
                  {#if store.autonomy === "ask"}
                    Prompts before workspace edits and shell commands.
                  {:else if store.autonomy === "auto_edit"}
                    Auto-approves workspace file patches; prompts before shell commands.
                  {:else}
                    Auto-approves workspace edits and non-destructive shell commands.
                  {/if}
                </div>
              </div>
              <span class="badge mono">{store.policyRulesCount} rules</span>
            </div>
          </div>

          <div class="group">
            <div class="group-title">Built-in Safety Guards (Always Enforced)</div>
            <div class="setting-row">
              <div class="setting-info">
                <div class="setting-name">Secret &amp; Key Files</div>
                <div class="setting-desc mono">**/.env, **/.env.*, **/.ssh/**, **/*.pem, **/*.key</div>
              </div>
              <span class="status-tag mono err">DENY</span>
            </div>
            <div class="setting-row">
              <div class="setting-info">
                <div class="setting-name">Destructive Shell Commands</div>
                <div class="setting-desc mono">rm -rf /, mkfs, dd if=, git reset --hard, git push --force, …</div>
              </div>
              <span class="status-tag mono err">DENY</span>
            </div>
          </div>
        {:else if store.settingsTab === "hooks_lsp"}
          <div class="group">
            <div class="group-head">
              <div class="group-title">Language Servers (LSP)</div>
              <button
                type="button"
                class="link-btn"
                disabled={!store.connection.connected}
                onclick={() => void store.refreshLspAndHooks()}
              >
                Reload
              </button>
            </div>
            {#if store.lspServers.length === 0}
              <div class="placeholder-row">Connect to daemon to probe installed language servers.</div>
            {:else}
              {#each store.lspServers as srv (`${srv.language_id}:${srv.workspace ?? "global"}`)}
                <div class="setting-row">
                  <div class="setting-info">
                    <div class="setting-name mono">
                      {srv.language_id}
                      {#if srv.error_count > 0 || srv.warning_count > 0}
                        <span class="badge mono" style="margin-left: 6px;">
                          {srv.error_count} err · {srv.warning_count} warn
                        </span>
                      {/if}
                    </div>
                    <div class="setting-desc mono" title={srv.resolved_path ?? srv.command}>
                      {srv.resolved_path ?? srv.command}
                      {#if srv.last_error}
                        · {srv.last_error}
                      {/if}
                    </div>
                  </div>
                  <span
                    class="status-tag mono"
                    class:ok={srv.state === "running" || srv.state === "available"}
                    class:err={srv.state === "error"}
                    class:muted={srv.state === "unavailable" || srv.state === "disabled"}
                  >
                    {srv.state === "running"
                      ? "RUNNING"
                      : srv.state === "available"
                        ? "READY"
                        : srv.state === "unavailable"
                          ? "NOT FOUND"
                          : srv.state.toUpperCase()}
                  </span>
                </div>
              {/each}
            {/if}
          </div>

          <div class="group">
            <div class="group-head">
              <div class="group-title">Lifecycle Hooks</div>
              <span class="badge mono">{store.hooks.length} loaded</span>
            </div>
            {#if store.hooks.length === 0}
              <div class="placeholder-row">
                No lifecycle hooks configured. Define <code class="mono">[[hooks.PreToolUse]]</code> or
                <code class="mono">[[hooks.PostEdit]]</code> in <code class="mono">~/.axvel/config.toml</code> or
                <code class="mono">.axvel/config.toml</code>.
              </div>
            {:else}
              {#each store.hooks as hk (`${hk.event}:${hk.source}:${hk.name}`)}
                <div class="setting-row">
                  <div class="setting-info">
                    <div class="setting-name">
                      <span class="mono">{hk.event}</span> · {hk.name}
                    </div>
                    <div class="setting-desc mono" title={hk.command.join(" ")}>
                      {hk.command.join(" ")}
                      {#if hk.matcher}
                        · matcher={hk.matcher}
                      {/if}
                      · fail={hk.fail_mode} · {hk.source}
                      {#if hk.last_execution}
                        · {hk.last_execution.duration_ms}ms
                        {#if hk.last_execution.reason}
                          ({hk.last_execution.reason})
                        {/if}
                      {/if}
                    </div>
                  </div>
                  {#if hk.last_execution}
                    <span
                      class="status-tag mono"
                      class:ok={hk.last_execution.decision === "allow" ||
                        hk.last_execution.decision === "modify"}
                      class:err={hk.last_execution.decision === "deny" ||
                        hk.last_execution.decision === "error" ||
                        hk.last_execution.decision === "timeout"}
                    >
                      {hk.last_execution.decision.toUpperCase()}
                    </span>
                  {:else}
                    <span class="badge mono">{hk.timeout_ms}ms</span>
                  {/if}
                </div>
              {/each}
            {/if}
          </div>
        {:else if store.settingsTab === "appearance"}
          <div class="group">
            <div class="group-title">Interface</div>
            <div class="setting-row">
              <div class="setting-info">
                <div class="setting-name">Theme</div>
                <div class="setting-desc">Obsidian monochrome workstation palette.</div>
              </div>
              <span class="badge mono">Obsidian</span>
            </div>
            <div class="setting-row">
              <div class="setting-info">
                <div class="setting-name">UI Density</div>
                <div class="setting-desc">Adjust typography and vertical rhythm.</div>
              </div>
              <div class="segmented">
                <button
                  type="button"
                  class:active={store.density === "comfortable"}
                  onclick={() => store.setDensity("comfortable")}
                >
                  Comfortable
                </button>
                <button
                  type="button"
                  class:active={store.density === "compact"}
                  onclick={() => store.setDensity("compact")}
                >
                  Compact
                </button>
              </div>
            </div>
          </div>
        {:else if store.settingsTab === "shortcuts"}
          <div class="group">
            <div class="group-title">Keyboard Shortcuts</div>
            <div class="setting-row">
              <div class="setting-info"><div class="setting-name">Command Palette</div></div>
              <kbd class="kbd mono">Ctrl + K</kbd>
            </div>
            <div class="setting-row">
              <div class="setting-info"><div class="setting-name">New Session</div></div>
              <kbd class="kbd mono">Ctrl + N</kbd>
            </div>
            <div class="setting-row">
              <div class="setting-info"><div class="setting-name">Toggle Sidebar</div></div>
              <kbd class="kbd mono">Ctrl + B</kbd>
            </div>
            <div class="setting-row">
              <div class="setting-info"><div class="setting-name">Quick Open File</div></div>
              <kbd class="kbd mono">Ctrl + P</kbd>
            </div>
            <div class="setting-row">
              <div class="setting-info"><div class="setting-name">Toggle Workbench Pane</div></div>
              <kbd class="kbd mono">Ctrl + I</kbd>
            </div>
            <div class="setting-row">
              <div class="setting-info"><div class="setting-name">Toggle / Focus Terminal</div></div>
              <kbd class="kbd mono">Ctrl + `</kbd>
            </div>
            <div class="setting-row">
              <div class="setting-info"><div class="setting-name">Open Settings</div></div>
              <kbd class="kbd mono">Ctrl + ,</kbd>
            </div>
          </div>
        {/if}
      </div>
    </div>
  </div>
</div>

<style>
  .modal-backdrop {
    position: fixed;
    inset: 0;
    z-index: 60;
    background: rgba(0, 0, 0, 0.72);
    backdrop-filter: blur(8px);
    display: grid;
    place-items: center;
    padding: 24px;
  }

  .modal {
    width: 100%;
    max-width: 860px;
    height: min(640px, 86vh);
    background: var(--bg-surface);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    display: flex;
    overflow: hidden;
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.65);
  }

  .modal-nav {
    width: 210px;
    flex-shrink: 0;
    background: var(--bg-chrome);
    border-right: 1px solid var(--border-subtle);
    padding: 16px 10px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .modal-nav-title {
    padding: 0 10px 10px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.04em;
    color: var(--text-muted);
  }

  .nav-item {
    height: 32px;
    padding: 0 10px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-secondary);
    text-align: left;
    font-size: 12.5px;
    transition: background-color 110ms ease, color 110ms ease;
  }

  .nav-item:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .nav-item.active {
    background: var(--bg-hover);
    color: var(--text-primary);
    font-weight: 500;
  }

  .modal-content {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }

  .modal-head {
    height: 52px;
    flex-shrink: 0;
    padding: 0 20px;
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .modal-head h2 {
    margin: 0;
    font-size: 14.5px;
    font-weight: 600;
  }

  .close-btn {
    width: 28px;
    height: 28px;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--text-muted);
    font-size: 18px;
    display: grid;
    place-items: center;
  }

  .close-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .modal-body {
    flex: 1;
    overflow-y: auto;
    padding: 18px 20px 24px;
    display: flex;
    flex-direction: column;
    gap: 20px;
  }

  .modal-conn-banner {
    padding: 9px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid rgba(248, 113, 113, 0.35);
    background: var(--status-err-bg);
    color: var(--status-err);
    font-size: 12px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }

  .modal-conn-msg {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .modal-conn-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--status-err);
    flex-shrink: 0;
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
    padding-right: 14px;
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

  .setting-row {
    padding: 11px 14px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .setting-row:last-child {
    border-bottom: none;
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
    font-size: 11.5px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .placeholder-row {
    padding: 12px 14px;
    font-size: 12px;
    color: var(--text-muted);
  }

  .segmented {
    display: inline-flex;
    padding: 2px;
    border-radius: 7px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    flex-shrink: 0;
  }

  .segmented button {
    height: 24px;
    padding: 0 10px;
    border: none;
    border-radius: 5px;
    background: transparent;
    color: var(--text-muted);
    font-size: 11.5px;
    font-weight: 500;
  }

  .segmented button.active {
    background: var(--bg-elevated);
    color: var(--text-primary);
  }

  .action-btn {
    height: 28px;
    padding: 0 11px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 12px;
    flex-shrink: 0;
  }

  .action-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .action-btn:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .cta-btn {
    height: 28px;
    padding: 0 12px;
    border-radius: 6px;
    border: 1px solid var(--cta-bg);
    background: var(--cta-bg);
    color: var(--cta-text);
    font-size: 12px;
    font-weight: 500;
    flex-shrink: 0;
  }

  .cta-btn:hover {
    background: var(--cta-hover);
    border-color: var(--cta-hover);
  }

  .update-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .update-progress-wrap {
    padding: 0 14px 12px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .update-progress-wrap:last-child {
    border-bottom: none;
  }

  .update-progress-track {
    height: 4px;
    width: 100%;
    border-radius: 999px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    overflow: hidden;
  }

  .update-progress-fill {
    height: 100%;
    background: var(--cta-bg);
    transition: width 120ms ease;
  }

  .update-progress-fill.indeterminate {
    width: 35%;
    animation: update-indeterminate 1.1s ease-in-out infinite;
  }

  @keyframes update-indeterminate {
    0% {
      transform: translateX(-100%);
    }
    100% {
      transform: translateX(320%);
    }
  }

  .update-notes-wrap {
    padding: 10px 14px 12px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    background: var(--bg-chrome);
  }

  .update-notes-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 11px;
    font-weight: 600;
    color: var(--text-muted);
  }

  .update-notes-body {
    margin: 0;
    max-height: 140px;
    overflow-y: auto;
    font-family: var(--font-sans);
    font-size: 12px;
    line-height: 1.5;
    color: var(--text-secondary);
    white-space: pre-wrap;
    word-break: break-word;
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
  .kbd {
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 5px;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .status-tag {
    font-size: 10.5px;
    padding: 2px 8px;
    border-radius: 5px;
    flex-shrink: 0;
  }

  .status-tag.ok {
    background: var(--status-ok-bg);
    color: var(--status-ok);
  }

  .status-tag.err {
    background: var(--status-err-bg);
    color: var(--status-err);
  }

  .status-tag.warn {
    background: var(--status-warn-bg);
    color: var(--status-warn);
  }

  .status-tag.muted {
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-muted);
  }

  .usage-cards {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 10px;
  }

  .usage-card {
    padding: 12px 14px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    border-radius: var(--radius-md);
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .usage-card-label {
    font-size: 11px;
    font-weight: 600;
    color: var(--text-muted);
    letter-spacing: 0.03em;
  }

  .usage-card-val {
    font-size: 20px;
    font-weight: 600;
    color: var(--text-primary);
    line-height: 1.2;
  }

  .usage-card-sub {
    font-size: 11px;
    color: var(--text-secondary);
  }

  .usage-card-meta {
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .usage-table-wrap {
    overflow-x: auto;
  }

  .usage-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
  }

  .usage-table th {
    padding: 8px 14px;
    text-align: left;
    font-size: 10.5px;
    font-weight: 600;
    color: var(--text-muted);
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
  }

  .usage-table td {
    padding: 9px 14px;
    border-bottom: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    vertical-align: middle;
  }

  .usage-table tbody tr:last-child td {
    border-bottom: none;
  }

  .usage-table th.num,
  .usage-table td.num {
    text-align: right;
    white-space: nowrap;
  }

  .usage-table td.total-col {
    color: var(--text-primary);
    font-weight: 600;
  }

  .usage-model {
    color: var(--text-primary);
    font-size: 12px;
  }

  .usage-prov {
    font-size: 10.5px;
    color: var(--text-muted);
  }
</style>
