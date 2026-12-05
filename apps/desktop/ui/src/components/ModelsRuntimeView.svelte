<script lang="ts">
  import { store } from "../lib/store.svelte";
  import ModelsRuntimePanel from "./ModelsRuntimePanel.svelte";
</script>

<div class="mr-view">
  <header class="view-head">
    <div class="head-left">
      <button type="button" class="back-btn" onclick={() => store.backToSession()}>
        ← Back to Session
      </button>
      <div class="title-block">
        <h1>Models &amp; Runtime</h1>
        <p>Launch local GGUF models in one click, scan local folders, or download hardware-fitted weights.</p>
      </div>
    </div>

    <div class="head-actions">
      <button
        type="button"
        class="action-btn"
        onclick={() => store.openSettings("providers")}
      >
        Providers &amp; Keys
      </button>
    </div>
  </header>

  <div class="mr-scroll">
    <div class="mr-column">
      <ModelsRuntimePanel />
    </div>
  </div>
</div>

<style>
  .mr-view {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }

  .view-head {
    padding: 18px 26px 14px;
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 16px;
  }

  .head-left {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .back-btn {
    align-self: flex-start;
    border: none;
    background: transparent;
    padding: 2px 0;
    color: var(--text-muted);
    font-size: 12px;
  }

  .back-btn:hover {
    color: var(--text-primary);
  }

  .title-block h1 {
    margin: 0;
    font-size: 18px;
    font-weight: 600;
    letter-spacing: -0.02em;
  }

  .title-block p {
    margin: 4px 0 0;
    font-size: 12.5px;
    color: var(--text-secondary);
  }

  .action-btn {
    height: 30px;
    padding: 0 12px;
    border-radius: 7px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 12px;
  }

  .action-btn:hover {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .mr-scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 20px 26px 32px;
  }

  .mr-column {
    max-width: 820px;
    margin: 0 auto;
  }
</style>
