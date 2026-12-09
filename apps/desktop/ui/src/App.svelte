<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import CommandPalette from "./components/CommandPalette.svelte";
  import Composer from "./components/Composer.svelte";
  import DaemonConnectionModal from "./components/DaemonConnectionModal.svelte";
  import ModelsRuntimeView from "./components/ModelsRuntimeView.svelte";
  import QuickOpenModal from "./components/QuickOpenModal.svelte";
  import SettingsModal from "./components/SettingsModal.svelte";
  import Sidebar from "./components/Sidebar.svelte";
  import SkillsMcpView from "./components/SkillsMcpView.svelte";
  import Timeline from "./components/Timeline.svelte";
  import Titlebar from "./components/Titlebar.svelte";
  import WorkbenchPane from "./components/WorkbenchPane.svelte";
  import WorkspaceSwitcherModal from "./components/WorkspaceSwitcherModal.svelte";
  import { embeddedBrowserSetVisible } from "./lib/ipc";
  import { store } from "./lib/store.svelte";

  let splitEl: HTMLDivElement | undefined = $state();
  let draggingSplit = $state(false);

  function handleGlobalKeydown(e: KeyboardEvent): void {
    const mod = e.ctrlKey || e.metaKey;
    const key = e.key.toLowerCase();
    if (mod && key === "k") {
      e.preventDefault();
      if (store.workspaceSwitcherOpen) {
        store.closeWorkspaceSwitcher();
      } else {
        store.commandPaletteOpen = !store.commandPaletteOpen;
      }
    } else if (mod && key === "p") {
      e.preventDefault();
      if (store.quickOpenOpen) {
        store.closeQuickOpen();
      } else {
        store.openQuickOpen();
      }
    } else if (mod && key === "b") {
      e.preventDefault();
      store.toggleSidebar();
    } else if (mod && key === "i") {
      e.preventDefault();
      store.toggleWorkbench();
    } else if (mod && (e.key === "`" || e.code === "Backquote")) {
      e.preventDefault();
      void store.focusOrCreateTerminalTab();
    } else if (mod && e.key === ",") {
      e.preventDefault();
      if (store.settingsOpen) {
        store.closeSettings();
      } else {
        store.openSettings("general");
      }
    } else if (mod && key === "n") {
      e.preventDefault();
      store.startNewSession();
    } else if (e.key === "Escape") {
      if (store.daemonModalOpen) {
        store.closeDaemonModal();
      } else if (store.workspaceSwitcherOpen) {
        store.closeWorkspaceSwitcher();
      } else if (store.quickOpenOpen) {
        store.closeQuickOpen();
      } else if (store.commandPaletteOpen) {
        store.commandPaletteOpen = false;
      } else if (store.settingsOpen) {
        store.closeSettings();
      } else if (store.workbenchExpanded) {
        store.workbenchExpanded = false;
      }
    }
  }

  function startSplitDrag(e: PointerEvent): void {
    if (!splitEl) return;
    e.preventDefault();
    draggingSplit = true;
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);

    const onMove = (ev: PointerEvent) => {
      if (!splitEl) return;
      const rect = splitEl.getBoundingClientRect();
      if (rect.width <= 0) return;
      const minWb = 380;
      const minMain = 320;
      const rawWbPx = rect.right - ev.clientX;
      const maxWb = Math.max(minWb, rect.width - minMain);
      const clampedPx = Math.max(minWb, Math.min(maxWb, rawWbPx));
      store.setWorkbenchWidthPct((clampedPx / rect.width) * 100);
    };

    const onEnd = (ev: PointerEvent) => {
      draggingSplit = false;
      try {
        handle.releasePointerCapture(ev.pointerId);
      } catch {
        // Ignore if already released
      }
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onEnd);
      window.removeEventListener("pointercancel", onEnd);
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onEnd);
    window.addEventListener("pointercancel", onEnd);
  }

  let workbenchWidthStyle = $derived(
    `width: clamp(380px, ${store.workbenchWidthPct}%, calc(100% - 320px));`,
  );

  $effect(() => {
    if (!store.shouldShowEmbeddedBrowser) {
      void embeddedBrowserSetVisible(false);
    }
  });

  onMount(() => {
    void store.init();
  });

  onDestroy(() => {
    store.destroy();
  });
</script>

<svelte:window onkeydown={handleGlobalKeydown} />

<div class="workstation" class:dragging-split={draggingSplit}>
  <Titlebar />

  <div class="shell-body">
    {#if store.sidebarOpen}
      <Sidebar />
    {/if}

    <div class="workspace-split" bind:this={splitEl}>
      {#if !(store.workbenchOpen && store.workbenchExpanded)}
        <main
          class="main-canvas"
          class:sidebar-closed={!store.sidebarOpen}
          class:workbench-open={store.workbenchOpen}
        >
          {#if store.updateInfo && !store.updateBannerDismissed && (store.updateStatus === "available" || store.updateStatus === "ready_to_restart")}
            <div class="update-banner" role="status">
              <div class="update-msg">
                <span class="update-dot" class:ready={store.updateStatus === "ready_to_restart"}></span>
                <span>
                  {#if store.updateStatus === "ready_to_restart"}
                    Update <span class="mono">v{store.updateInfo.version}</span> installed — restart Axvel to finish.
                  {:else}
                    Update <span class="mono">v{store.updateInfo.version}</span> is available.
                  {/if}
                </span>
              </div>
              <div class="err-actions">
                {#if store.updateStatus === "ready_to_restart"}
                  <button
                    type="button"
                    class="conn-retry"
                    onclick={() => void store.confirmRestartForUpdate()}
                  >
                    Restart now
                  </button>
                {:else}
                  <button
                    type="button"
                    class="conn-retry"
                    onclick={() => store.openSettings("general")}
                  >
                    View update
                  </button>
                {/if}
                <button
                  type="button"
                  class="update-dismiss"
                  title="Dismiss update notice"
                  aria-label="Dismiss update notice"
                  onclick={() => store.dismissUpdateBanner()}
                >
                  ×
                </button>
              </div>
            </div>
          {/if}

          {#if !store.connection.connected && !store.connecting}
            <div class="conn-banner" role="alert">
              <div class="conn-msg">
                <span class="conn-dot"></span>
                <span>{store.connection.error ?? "Could not reach axveld daemon over IPC."}</span>
              </div>
              <button type="button" class="conn-retry" onclick={() => store.reconnect()}>
                Reconnect
              </button>
            </div>
          {/if}

          {#if store.globalError}
            <div class="err-banner mono" role="alert">
              <span class="err-text">{store.globalError}</span>
              <div class="err-actions">
                {#if store.isConnectionIssue}
                  <button
                    type="button"
                    class="conn-retry"
                    disabled={store.connecting}
                    onclick={() => store.reconnect()}
                  >
                    {store.connecting ? "Reconnecting…" : "Reconnect"}
                  </button>
                {/if}
                <button
                  type="button"
                  class="err-dismiss"
                  title="Dismiss error"
                  aria-label="Dismiss error"
                  onclick={() => store.clearError()}
                >
                  ×
                </button>
              </div>
            </div>
          {/if}

          {#if store.activeView === "skills_mcp"}
            <SkillsMcpView />
          {:else if store.activeView === "models_runtime"}
            <ModelsRuntimeView />
          {:else}
            <Timeline />
            <Composer />
          {/if}
        </main>
      {/if}

      {#if store.workbenchOpen && !store.workbenchExpanded}
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <div
          class="split-handle"
          role="separator"
          aria-orientation="vertical"
          aria-label="Resize Workbench pane"
          title="Drag to resize · Double-click to reset (52%)"
          onpointerdown={startSplitDrag}
          ondblclick={() => store.setWorkbenchWidthPct(52)}
        >
          <span class="split-grip"></span>
        </div>
      {/if}

      {#if store.workbenchOpen}
        <WorkbenchPane widthStyle={workbenchWidthStyle} />
      {/if}
    </div>
  </div>

  {#if store.settingsOpen}
    <SettingsModal />
  {/if}

  {#if store.commandPaletteOpen}
    <CommandPalette />
  {/if}

  {#if store.quickOpenOpen}
    <QuickOpenModal />
  {/if}

  {#if store.workspaceSwitcherOpen}
    <WorkspaceSwitcherModal />
  {/if}

  {#if store.daemonModalOpen}
    <DaemonConnectionModal />
  {/if}
</div>

<style>
  .workstation {
    height: 100vh;
    width: 100vw;
    display: flex;
    flex-direction: column;
    background: var(--bg-chrome);
    color: var(--text-primary);
    overflow: hidden;
  }

  .workstation.dragging-split {
    cursor: col-resize;
  }

  .shell-body {
    flex: 1;
    min-height: 0;
    display: flex;
  }

  .workspace-split {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    align-items: stretch;
  }

  .main-canvas {
    flex: 1;
    min-width: 0;
    min-height: 0;
    background: var(--bg-canvas);
    border: 1px solid var(--border-canvas);
    border-radius: var(--radius-lg);
    margin: 0 8px 8px 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .main-canvas.sidebar-closed {
    margin-left: 8px;
  }

  .main-canvas.workbench-open {
    margin-right: 0;
  }

  .split-handle {
    width: 8px;
    flex-shrink: 0;
    margin-bottom: 8px;
    cursor: col-resize;
    display: grid;
    place-items: center;
    touch-action: none;
  }

  .split-grip {
    width: 2px;
    height: 36px;
    border-radius: 999px;
    background: transparent;
    transition: background-color 120ms ease, height 120ms ease;
  }

  .split-handle:hover .split-grip,
  .workstation.dragging-split .split-grip {
    height: 64px;
    background: var(--border-strong);
  }

  .conn-banner {
    margin: 12px auto 0;
    width: calc(100% - 48px);
    max-width: 780px;
    padding: 9px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-strong);
    background: var(--bg-surface);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    font-size: 12px;
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .conn-msg {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .conn-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--status-err);
    flex-shrink: 0;
  }

  .conn-retry {
    height: 24px;
    padding: 0 10px;
    border-radius: 5px;
    border: 1px solid var(--border-strong);
    background: var(--bg-elevated);
    color: var(--text-primary);
    font-size: 11.5px;
    font-weight: 500;
    flex-shrink: 0;
  }

  .conn-retry:hover:not(:disabled) {
    background: var(--bg-hover);
  }

  .err-banner {
    margin: 10px auto 0;
    width: calc(100% - 48px);
    max-width: 780px;
    padding: 8px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid rgba(248, 113, 113, 0.35);
    background: var(--status-err-bg);
    color: var(--status-err);
    font-size: 12px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-shrink: 0;
  }

  .err-text {
    min-width: 0;
    overflow-wrap: anywhere;
    user-select: text;
  }

  .err-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .err-dismiss {
    width: 22px;
    height: 22px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: inherit;
    font-size: 15px;
    line-height: 1;
    display: grid;
    place-items: center;
  }

  .err-dismiss:hover {
    background: rgba(248, 113, 113, 0.16);
  }

  .update-banner {
    margin: 12px auto 0;
    width: calc(100% - 48px);
    max-width: 780px;
    padding: 8px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-strong);
    background: var(--bg-surface);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    font-size: 12px;
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .update-msg {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .update-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--status-warn);
    flex-shrink: 0;
  }

  .update-dot.ready {
    background: var(--status-ok);
  }

  .update-dismiss {
    width: 22px;
    height: 22px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-muted);
    font-size: 15px;
    line-height: 1;
    display: grid;
    place-items: center;
  }

  .update-dismiss:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }
</style>
