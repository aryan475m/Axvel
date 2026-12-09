<script lang="ts">
  import { onMount } from "svelte";
  import {
    windowClose,
    windowIsMaximized,
    windowMinimize,
    windowToggleMaximize,
  } from "../lib/ipc";
  import { store } from "../lib/store.svelte";

  let maximized = $state(false);

  onMount(() => {
    void windowIsMaximized().then((m) => {
      maximized = m;
    });
  });

  function shortWorkspaceName(path: string): string {
    const clean = path.replace(/\\/g, "/").replace(/\/+$/, "");
    const parts = clean.split("/");
    return parts[parts.length - 1] || "Workspace";
  }

  function formatGiB(bytes: number): string {
    return (bytes / 1024 ** 3).toFixed(0);
  }

  let breadcrumbWorkspace = $derived(
    store.activeWorkspace ? shortWorkspaceName(store.activeWorkspace) : "Axvel",
  );

  let breadcrumbPage = $derived.by(() => {
    if (store.activeView === "skills_mcp") return "Skills & MCP";
    if (store.activeView === "models_runtime") return "Models & Runtime";
    const active = store.activeSession;
    if (!active) return "New Session";
    const title = active.title.trim();
    if (
      !title ||
      (store.isSessionEmpty(active.id) &&
        title.toLowerCase() === breadcrumbWorkspace.toLowerCase())
    ) {
      return "New Session";
    }
    return title;
  });

  let compactTelemetryLabel = $derived.by(() => {
    const snap = store.hwSnapshot;
    const rt = store.runtimeStatus;
    if (!snap) return "Probing…";
    const backend = snap.recommended_backend.toUpperCase();
    const ram = store.hwTelemetry
      ? `${formatGiB(store.hwTelemetry.ram_used_bytes)}/${formatGiB(store.hwTelemetry.ram_total_bytes)}G`
      : `${formatGiB(snap.memory.total_bytes)}G`;
    const rtPart = rt && rt.state !== "stopped" ? ` · ${rt.state}` : "";
    return `${backend} · ${snap.cpu.logical_cores}C · ${ram}${rtPart}`;
  });

  let extensionsLabel = $derived(
    `${store.activeMcpCount}/${store.enabledMcpCount} MCP · ${store.activeSkillsCount} Skills`,
  );

  async function handleMaximize(): Promise<void> {
    maximized = await windowToggleMaximize();
  }
</script>

<header class="titlebar" data-tauri-drag-region>
  <div class="tb-left" data-tauri-drag-region>
    <div class="brand-mark" title="Axvel Workstation" data-tauri-drag-region>
      <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
        <path d="M3 3H13V5.4H5.4V13H3V3Z" fill="currentColor" />
        <path d="M8 8H13V13H8V8Z" fill="currentColor" fill-opacity="0.55" />
      </svg>
    </div>

    <button
      type="button"
      class="icon-btn"
      class:active={store.sidebarOpen}
      title="Toggle sidebar (Ctrl+B)"
      aria-label="Toggle sidebar"
      onclick={() => store.toggleSidebar()}
    >
      <svg width="14" height="14" viewBox="0 0 16 16" fill="none">
        <rect x="2" y="2.5" width="12" height="11" rx="2" stroke="currentColor" stroke-width="1.3" />
        <path d="M6 2.5V13.5" stroke="currentColor" stroke-width="1.3" />
      </svg>
    </button>

    <button
      type="button"
      class="cmd-trigger"
      title="Command Palette (Ctrl+K)"
      onclick={() => (store.commandPaletteOpen = true)}
    >
      <svg width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
        <circle cx="7" cy="7" r="4.5" stroke="currentColor" stroke-width="1.4" />
        <path d="M10.5 10.5L13.5 13.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" />
      </svg>
      <span>Search</span>
      <kbd class="mono">Ctrl+K</kbd>
    </button>
  </div>

  <div class="tb-center" data-tauri-drag-region>
    <button
      type="button"
      class="crumb-ws-btn"
      title={store.activeWorkspace ? `${store.activeWorkspace} — Switch workspace` : "Switch workspace"}
      onclick={() => store.openWorkspaceSwitcher()}
    >
      <span class="crumb-ws">{breadcrumbWorkspace}</span>
    </button>
    <span class="crumb-sep" data-tauri-drag-region>/</span>
    <span class="crumb-session" data-tauri-drag-region>{breadcrumbPage}</span>
  </div>

  <div class="tb-right" data-tauri-drag-region>
    <button
      type="button"
      class="telemetry-pill mono"
      title="Manage MCP Servers & Skills"
      onclick={() => store.openSettings("extensions")}
    >
      <span
        class="dot"
        class:ok={store.connection.connected && store.mcpErrorCount === 0 && store.activeMcpCount > 0}
        class:warn={store.connection.connected && store.mcpErrorCount === 0 && store.activeMcpCount === 0}
        class:err={!store.connection.connected || store.mcpErrorCount > 0}
      ></span>
      <span>{extensionsLabel}</span>
    </button>

    <button
      type="button"
      class="telemetry-pill mono"
      title="Open Hardware & Runtime in Workbench"
      onclick={() => store.openHardwareTab()}
    >
      <span
        class="dot"
        class:ok={store.connection.connected && store.runtimeStatus?.state === "ready"}
        class:warn={store.connection.connected && store.runtimeStatus?.state !== "ready"}
        class:err={!store.connection.connected}
      ></span>
      <span>{compactTelemetryLabel}</span>
    </button>

    <button
      type="button"
      class="icon-btn"
      class:active={store.workbenchOpen}
      title="Toggle Workbench Pane (Ctrl+I)"
      aria-label="Toggle Workbench Pane"
      onclick={() => store.toggleWorkbench()}
    >
      <svg width="14" height="14" viewBox="0 0 16 16" fill="none">
        <rect x="2" y="2.5" width="12" height="11" rx="2" stroke="currentColor" stroke-width="1.3" />
        <path d="M10 2.5V13.5" stroke="currentColor" stroke-width="1.3" />
      </svg>
    </button>

    <div class="win-controls">
      <button
        type="button"
        class="win-btn"
        title="Minimize"
        aria-label="Minimize window"
        onclick={() => windowMinimize()}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" fill="none">
          <path d="M1.5 5H8.5" stroke="currentColor" stroke-width="1.2" />
        </svg>
      </button>
      <button
        type="button"
        class="win-btn"
        title={maximized ? "Restore" : "Maximize"}
        aria-label={maximized ? "Restore window" : "Maximize window"}
        onclick={() => handleMaximize()}
      >
        {#if maximized}
          <svg width="10" height="10" viewBox="0 0 10 10" fill="none">
            <rect x="2.8" y="1.5" width="5.7" height="5.7" stroke="currentColor" stroke-width="1.1" />
            <rect x="1.5" y="2.8" width="5.7" height="5.7" fill="var(--bg-chrome)" stroke="currentColor" stroke-width="1.1" />
          </svg>
        {:else}
          <svg width="10" height="10" viewBox="0 0 10 10" fill="none">
            <rect x="1.75" y="1.75" width="6.5" height="6.5" stroke="currentColor" stroke-width="1.1" />
          </svg>
        {/if}
      </button>
      <button
        type="button"
        class="win-btn close"
        title="Close"
        aria-label="Close window"
        onclick={() => windowClose()}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" fill="none">
          <path d="M2 2L8 8M8 2L2 8" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" />
        </svg>
      </button>
    </div>
  </div>
</header>

<style>
  .titlebar {
    height: 38px;
    flex-shrink: 0;
    background: var(--bg-chrome);
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 6px 0 12px;
    gap: 12px;
  }

  .tb-left,
  .tb-right {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .brand-mark {
    width: 22px;
    height: 22px;
    display: grid;
    place-items: center;
    color: var(--text-primary);
  }

  .icon-btn {
    width: 26px;
    height: 26px;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--text-muted);
    display: grid;
    place-items: center;
    transition: background-color 120ms ease, color 120ms ease;
  }

  .icon-btn:hover,
  .icon-btn.active {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .cmd-trigger {
    height: 24px;
    padding: 0 8px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-muted);
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 11.5px;
    transition: border-color 120ms ease, color 120ms ease;
  }

  .cmd-trigger:hover {
    border-color: var(--border-strong);
    color: var(--text-secondary);
  }

  .cmd-trigger kbd {
    font-size: 10px;
    color: var(--text-muted);
    padding-left: 2px;
  }

  .tb-center {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 6px;
    padding-left: 4px;
    font-size: 12px;
    overflow: hidden;
  }

  .crumb-ws-btn {
    border: none;
    background: transparent;
    padding: 2px 5px;
    border-radius: 5px;
    flex-shrink: 0;
    transition: background-color 120ms ease;
  }

  .crumb-ws-btn:hover {
    background: var(--bg-hover);
  }

  .crumb-ws-btn:hover .crumb-ws {
    color: var(--text-primary);
  }

  .crumb-ws {
    color: var(--text-muted);
    font-weight: 500;
    flex-shrink: 0;
  }

  .crumb-sep {
    color: var(--border-strong);
    flex-shrink: 0;
  }

  .crumb-session {
    color: var(--text-secondary);
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .telemetry-pill {
    height: 24px;
    padding: 0 9px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    transition: border-color 120ms ease, color 120ms ease, background-color 120ms ease;
  }

  .telemetry-pill:hover {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .telemetry-pill .dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    flex-shrink: 0;
  }

  .telemetry-pill .dot.ok {
    background: var(--status-ok);
  }

  .telemetry-pill .dot.warn {
    background: var(--status-warn);
  }

  .telemetry-pill .dot.err {
    background: var(--status-err);
  }

  .win-controls {
    display: flex;
    align-items: center;
    margin-left: 4px;
  }

  .win-btn {
    width: 34px;
    height: 28px;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--text-secondary);
    display: grid;
    place-items: center;
    transition: background-color 110ms ease, color 110ms ease;
  }

  .win-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .win-btn.close:hover {
    background: rgba(248, 113, 113, 0.16);
    color: var(--status-err);
  }
</style>
