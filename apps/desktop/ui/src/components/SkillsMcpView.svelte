<script lang="ts">
  import { store } from "../lib/store.svelte";
  import ExtensionsPanel from "./ExtensionsPanel.svelte";
</script>

<div class="skills-view">
  <div class="view-inner">
    <div class="view-header">
      <div class="header-left">
        <button type="button" class="back-btn" onclick={() => store.backToSession()}>
          ← Back to session
        </button>
        <div>
          <h1>MCP &amp; Skills</h1>
          <p>Manage supervised MCP tool servers and progressive workspace/global skills.</p>
        </div>
      </div>
    </div>

    <ExtensionsPanel />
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
    max-width: 920px;
    margin: 0 auto;
    display: flex;
    flex-direction: column;
    gap: 20px;
  }

  .view-header {
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    gap: 16px;
    flex-wrap: wrap;
    padding-bottom: 16px;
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
</style>
