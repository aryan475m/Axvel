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
      if (store.connection.connected) {
        void store.createNewSession();
      }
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
</style>
