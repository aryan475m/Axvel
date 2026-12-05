<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import CommandPalette from "./components/CommandPalette.svelte";
  import Composer from "./components/Composer.svelte";
  import InspectorDrawer from "./components/InspectorDrawer.svelte";
  import ModelsRuntimeView from "./components/ModelsRuntimeView.svelte";
  import SettingsModal from "./components/SettingsModal.svelte";
  import Sidebar from "./components/Sidebar.svelte";
  import SkillsMcpView from "./components/SkillsMcpView.svelte";
  import Timeline from "./components/Timeline.svelte";
  import Titlebar from "./components/Titlebar.svelte";
  import { store } from "./lib/store.svelte";

  function handleGlobalKeydown(e: KeyboardEvent): void {
    const mod = e.ctrlKey || e.metaKey;
    if (mod && e.key.toLowerCase() === "k") {
      e.preventDefault();
      store.commandPaletteOpen = !store.commandPaletteOpen;
    } else if (mod && e.key.toLowerCase() === "b") {
      e.preventDefault();
      store.toggleSidebar();
    } else if (mod && e.key.toLowerCase() === "i") {
      e.preventDefault();
      store.toggleInspector();
    } else if (mod && e.key === ",") {
      e.preventDefault();
      if (store.settingsOpen) {
        store.closeSettings();
      } else {
        store.openSettings("general");
      }
    } else if (mod && e.key.toLowerCase() === "n") {
      e.preventDefault();
      void store.createNewSession();
    } else if (e.key === "Escape") {
      if (store.commandPaletteOpen) {
        store.commandPaletteOpen = false;
      } else if (store.settingsOpen) {
        store.closeSettings();
      } else if (store.inspectorExpanded) {
        store.inspectorExpanded = false;
      }
    }
  }

  onMount(() => {
    void store.init();
  });

  onDestroy(() => {
    store.destroy();
  });
</script>

<svelte:window onkeydown={handleGlobalKeydown} />

<div class="workstation">
  <Titlebar />

  <div class="shell-body">
    {#if store.sidebarOpen}
      <Sidebar />
    {/if}

    {#if !(store.inspectorOpen && store.inspectorExpanded)}
      <main
        class="main-canvas"
        class:sidebar-closed={!store.sidebarOpen}
        class:inspector-open={store.inspectorOpen}
      >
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

    {#if store.inspectorOpen}
      <InspectorDrawer />
    {/if}
  </div>

  {#if store.settingsOpen}
    <SettingsModal />
  {/if}

  {#if store.commandPaletteOpen}
    <CommandPalette />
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

  .shell-body {
    flex: 1;
    min-height: 0;
    display: flex;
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

  .main-canvas.inspector-open {
    margin-right: 4px;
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
</style>
