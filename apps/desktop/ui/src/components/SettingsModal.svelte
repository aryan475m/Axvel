<script lang="ts">
  import { store } from "../lib/store.svelte";
  import type { SettingsTab } from "../lib/types";

  const tabs: { id: SettingsTab; label: string }[] = [
    { id: "general", label: "General" },
    { id: "models", label: "Models & Runtime" },
    { id: "providers", label: "Providers & Keys" },
    { id: "permissions", label: "Permissions" },
    { id: "appearance", label: "Appearance" },
    { id: "shortcuts", label: "Shortcuts" },
  ];

  let approvalPolicy = $state<"strict" | "ci" | "auto">("strict");
  let routingPolicy = $state<"prefer_local" | "lowest_latency">("prefer_local");

  function formatGiB(bytes: number): string {
    return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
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
          onclick={() => (store.settingsTab = tab.id)}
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
        {#if store.settingsTab === "general"}
          <div class="group">
            <div class="group-title">Workspace &amp; Daemon</div>
            <div class="setting-row">
              <div class="setting-info">
                <div class="setting-name">Default Execution Mode</div>
                <div class="setting-desc">Mode used when starting a new agent session.</div>
              </div>
              <div class="segmented">
                <button
                  type="button"
                  class:active={store.draftMode === "direct"}
                  onclick={() => store.setMode("direct")}
                >
                  Direct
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
        {:else if store.settingsTab === "models"}
          <div class="group">
            <div class="group-head">
              <div class="group-title">Supervised Local Runtime</div>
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
                <div class="setting-name">Sidecar Status</div>
                <div class="setting-desc mono">
                  {store.runtimeStatus?.state ?? "stopped"}
                  {#if store.runtimeStatus?.base_url}
                    · {store.runtimeStatus.base_url}
                  {/if}
                </div>
              </div>
              <span class="badge mono">
                {store.runtimeStatus?.effective_kv_profile ?? "f16"}
              </span>
            </div>

            {#each store.runtimes as rt (rt.id)}
              <div class="setting-row">
                <div class="setting-info">
                  <div class="setting-name mono">{rt.id}</div>
                  <div class="setting-desc">{rt.description}</div>
                </div>
                <span class="badge mono">{rt.supported_backends.join(" · ")}</span>
              </div>
            {/each}
          </div>

          <div class="group">
            <div class="group-title">Installed Models ({store.installedModels.length})</div>
            {#if store.installedModels.length === 0}
              <div class="placeholder-row">
                No local GGUF/OpenVINO models recorded yet. Model Hub downloads land in Batch B.
              </div>
            {:else}
              {#each store.installedModels as m (m.id)}
                <div class="setting-row">
                  <div class="setting-info">
                    <div class="setting-name mono">{m.file}</div>
                    <div class="setting-desc mono">{m.repo} · {formatGiB(m.bytes)}</div>
                  </div>
                  <span class="badge mono">{m.quant ?? m.format}</span>
                </div>
              {/each}
            {/if}
          </div>

          {#if store.recommendedModels.length > 0}
            <div class="group">
              <div class="group-title">Hardware-Ranked Catalog</div>
              {#each store.recommendedModels.slice(0, 4) as rec (rec.id)}
                <div class="setting-row">
                  <div class="setting-info">
                    <div class="setting-name mono">{rec.id}</div>
                    <div class="setting-desc mono">
                      {rec.role} · {rec.quant} · {formatGiB(rec.total_required_bytes)}
                    </div>
                  </div>
                  <span class="badge mono">{rec.verdict}</span>
                </div>
              {/each}
            </div>
          {/if}
        {:else if store.settingsTab === "providers"}
          <div class="group">
            <div class="group-title">Routing Policy</div>
            <div class="setting-row">
              <div class="setting-info">
                <div class="setting-name">Endpoint Selection</div>
                <div class="setting-desc">Controls preference between local runtimes and remote endpoints.</div>
              </div>
              <select class="select-ctrl" bind:value={routingPolicy}>
                <option value="prefer_local">Prefer Local</option>
                <option value="lowest_latency">Lowest Latency</option>
              </select>
            </div>
          </div>

          <div class="group">
            <div class="group-title">Registered Endpoints ({store.providers.length})</div>
            {#if store.providers.length === 0}
              <div class="placeholder-row">
                No endpoints registered. Set AXVEL_OPENAI_BASE_URL or start a local runtime.
              </div>
            {:else}
              {#each store.providers as prov (prov.id)}
                <div class="setting-row">
                  <div class="setting-info">
                    <div class="setting-name mono">{prov.id}</div>
                    <div class="setting-desc mono">
                      {prov.kind} · {prov.base_url ?? "in-process"}
                    </div>
                  </div>
                  <span class="status-tag mono" class:ok={prov.healthy} class:err={!prov.healthy}>
                    {prov.healthy ? "READY" : "UNHEALTHY"}
                  </span>
                </div>
              {/each}
            {/if}
          </div>
        {:else if store.settingsTab === "permissions"}
          <div class="group">
            <div class="group-title">Policy &amp; Tool Approvals</div>
            <div class="setting-row">
              <div class="setting-info">
                <div class="setting-name">Default Approval Policy</div>
                <div class="setting-desc">Controls when workspace edits or shell commands prompt inline.</div>
              </div>
              <div class="segmented">
                <button
                  type="button"
                  class:active={approvalPolicy === "strict"}
                  onclick={() => (approvalPolicy = "strict")}
                >
                  Strict
                </button>
                <button
                  type="button"
                  class:active={approvalPolicy === "ci"}
                  onclick={() => (approvalPolicy = "ci")}
                >
                  CI
                </button>
                <button
                  type="button"
                  class:active={approvalPolicy === "auto"}
                  onclick={() => (approvalPolicy = "auto")}
                >
                  Auto
                </button>
              </div>
            </div>
            <div class="placeholder-row">
              TOML rule editor and sandbox isolation controls (Job Objects / AppContainer / WSL2) arrive in Batch B.
            </div>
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
              <div class="setting-info"><div class="setting-name">Toggle Inspector Drawer</div></div>
              <kbd class="kbd mono">Ctrl + I</kbd>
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
    max-width: 820px;
    height: min(600px, 84vh);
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

  .action-btn:hover {
    background: var(--bg-hover);
    border-color: var(--border-strong);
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

  .select-ctrl {
    height: 28px;
    padding: 0 9px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 12px;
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
</style>
