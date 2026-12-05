<script lang="ts">
  import { store } from "../lib/store.svelte";

  let draft = $state("");
  let textareaEl: HTMLTextAreaElement | undefined = $state();

  function shortWorkspaceName(path: string): string {
    const clean = path.replace(/\\/g, "/").replace(/\/+$/, "");
    const parts = clean.split("/");
    return parts[parts.length - 1] || path || "Select workspace";
  }

  function basename(path: string): string {
    const clean = path.replace(/\\/g, "/").replace(/\/+$/, "");
    const parts = clean.split("/");
    return parts[parts.length - 1] || path;
  }

  function resizeTextarea(): void {
    if (!textareaEl) return;
    textareaEl.style.height = "auto";
    textareaEl.style.height = `${Math.min(textareaEl.scrollHeight, 180)}px`;
  }

  async function handleSubmit(): Promise<void> {
    if ((!draft.trim() && store.attachedFiles.length === 0) || !store.connection.connected) {
      return;
    }
    const text = draft;
    draft = "";
    if (textareaEl) {
      textareaEl.style.height = "auto";
    }
    await store.sendMessage(text);
  }

  function handleKeydown(e: KeyboardEvent): void {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void handleSubmit();
    }
  }

  let daemonHostLabel = $derived.by(() => {
    if (!store.connection.connected) return "Offline";
    if (store.connection.mode === "embedded") return "Local · embedded";
    return "Local · axveld";
  });

  let contextLabel = $derived.by(() => {
    const u = store.activeContextUsage;
    if (!u) return null;
    const used = u.prefix + u.compaction + u.tail;
    const pct = Math.round(u.cache_hit_ratio * 100);
    return `${used.toLocaleString()} / ${u.limit.toLocaleString()} · ${pct}% KV`;
  });

  let canSend = $derived(
    store.connection.connected && (draft.trim().length > 0 || store.attachedFiles.length > 0),
  );
</script>

<div class="composer-dock">
  <div class="composer-wrapper">
    <div class="context-bar">
      <div class="ctx-left">
        <span class="host-pill">
          <span class="host-dot" class:ok={store.connection.connected}></span>
          <span>{daemonHostLabel}</span>
        </span>

        <span class="ctx-sep" aria-hidden="true">·</span>

        <button
          type="button"
          class="ctx-btn"
          title={store.activeWorkspace || "Choose workspace folder"}
          onclick={() => store.browseWorkspace()}
        >
          <svg width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
            <path
              d="M2 4.2C2 3.54 2.54 3 3.2 3H6.4L7.7 4.4H12.8C13.46 4.4 14 4.94 14 5.6V11.8C14 12.46 13.46 13 12.8 13H3.2C2.54 13 2 12.46 2 11.8V4.2Z"
              stroke="currentColor"
              stroke-width="1.25"
            />
          </svg>
          <span class="mono">{shortWorkspaceName(store.activeWorkspace)}</span>
        </button>

        {#if store.gitBranch}
          <span class="ctx-sep" aria-hidden="true">·</span>
          <span class="branch-pill mono" title="Active Git branch">
            <svg width="11" height="11" viewBox="0 0 16 16" fill="none" aria-hidden="true">
              <circle cx="4.5" cy="3.5" r="1.5" stroke="currentColor" stroke-width="1.3" />
              <circle cx="4.5" cy="12.5" r="1.5" stroke="currentColor" stroke-width="1.3" />
              <circle cx="11.5" cy="6" r="1.5" stroke="currentColor" stroke-width="1.3" />
              <path d="M4.5 5V11M4.5 10.5C4.5 8 11.5 9 11.5 7.5" stroke="currentColor" stroke-width="1.3" />
            </svg>
            <span>{store.gitBranch}</span>
          </span>
        {/if}
      </div>

      {#if contextLabel}
        <span class="kv-pill mono">{contextLabel}</span>
      {/if}
    </div>

    <div class="input-card">
      {#if store.attachedFiles.length > 0}
        <div class="attachments-row">
          {#each store.attachedFiles as file}
            <span class="attach-chip mono" title={file}>
              <span>{basename(file)}</span>
              <button
                type="button"
                class="attach-remove"
                aria-label="Remove attachment"
                onclick={() => store.removeAttachedFile(file)}
              >
                ×
              </button>
            </span>
          {/each}
        </div>
      {/if}

      <textarea
        bind:this={textareaEl}
        bind:value={draft}
        rows={1}
        placeholder="Ask anything, @ to mention files, / for commands..."
        disabled={!store.connection.connected}
        oninput={resizeTextarea}
        onkeydown={handleKeydown}
      ></textarea>

      <div class="controls-row">
        <div class="controls-left">
          <button
            type="button"
            class="plus-btn"
            title="Attach workspace file reference"
            aria-label="Attach file"
            disabled={!store.connection.connected}
            onclick={() => store.attachFile()}
          >
            <svg width="14" height="14" viewBox="0 0 16 16" fill="none">
              <path d="M8 3.2V12.8M3.2 8H12.8" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
            </svg>
          </button>

          <button
            type="button"
            class="model-pill"
            title="Configure models & runtime"
            onclick={() => store.openSettings("models")}
          >
            <span class="model-name">{store.activeModelLabel}</span>
            <span class="chevron">▾</span>
          </button>

          <div class="mode-switch" role="group" aria-label="Execution mode">
            <button
              type="button"
              class="mode-opt"
              class:active={store.draftMode === "direct"}
              onclick={() => store.setMode("direct")}
            >
              Direct
            </button>
            <button
              type="button"
              class="mode-opt"
              class:active={store.draftMode === "plan"}
              onclick={() => store.setMode("plan")}
            >
              Plan
            </button>
          </div>
        </div>

        <div class="controls-right">
          {#if store.isTurnRunning}
            <button
              type="button"
              class="circle-cta stop"
              title="Stop generation"
              aria-label="Stop generation"
              onclick={() => store.stopActiveTurn()}
            >
              <span class="stop-sq"></span>
            </button>
          {:else}
            <button
              type="button"
              class="circle-cta"
              title="Send (Enter)"
              aria-label="Send message"
              disabled={!canSend}
              onclick={() => handleSubmit()}
            >
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none">
                <path
                  d="M8 12.5V3.5M8 3.5L4 7.5M8 3.5L12 7.5"
                  stroke="currentColor"
                  stroke-width="1.7"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                />
              </svg>
            </button>
          {/if}
        </div>
      </div>
    </div>
  </div>
</div>

<style>
  .composer-dock {
    flex-shrink: 0;
    padding: 0 24px 18px;
  }

  .composer-wrapper {
    max-width: 780px;
    margin: 0 auto;
    display: flex;
    flex-direction: column;
  }

  .context-bar {
    margin: 0 12px;
    height: 30px;
    padding: 0 12px;
    background: var(--bg-context-bar);
    border: 1px solid var(--border-subtle);
    border-bottom: none;
    border-top-left-radius: 10px;
    border-top-right-radius: 10px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    font-size: 11.5px;
    color: var(--text-muted);
  }

  .ctx-left {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
    overflow: hidden;
  }

  .host-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .host-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--status-err);
  }

  .host-dot.ok {
    background: var(--status-ok);
  }

  .ctx-sep {
    color: var(--border-strong);
  }

  .ctx-btn {
    border: none;
    background: transparent;
    padding: 2px 5px;
    border-radius: 5px;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    color: var(--text-secondary);
    min-width: 0;
    transition: background-color 110ms ease, color 110ms ease;
  }

  .ctx-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .ctx-btn span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .branch-pill {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .kv-pill {
    font-size: 11px;
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .input-card {
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-composer);
    padding: 12px 12px 10px 14px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    transition: border-color 140ms ease;
  }

  .input-card:focus-within {
    border-color: var(--border-strong);
  }

  .attachments-row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .attach-chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 6px;
    background: var(--bg-elevated);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .attach-remove {
    border: none;
    background: transparent;
    padding: 0;
    color: var(--text-muted);
    font-size: 13px;
    line-height: 1;
  }

  .attach-remove:hover {
    color: var(--text-primary);
  }

  textarea {
    width: 100%;
    resize: none;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 13.5px;
    line-height: 1.5;
    max-height: 180px;
    outline: none;
    padding: 0;
  }

  textarea::placeholder {
    color: var(--text-muted);
  }

  textarea:disabled {
    opacity: 0.5;
  }

  .controls-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }

  .controls-left,
  .controls-right {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .plus-btn {
    width: 28px;
    height: 28px;
    border-radius: 50%;
    border: 1px solid var(--border-subtle);
    background: transparent;
    color: var(--text-secondary);
    display: grid;
    place-items: center;
    transition: background-color 110ms ease, color 110ms ease, border-color 110ms ease;
  }

  .plus-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .plus-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .model-pill {
    height: 28px;
    padding: 0 10px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    color: var(--text-secondary);
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    transition: background-color 110ms ease, color 110ms ease, border-color 110ms ease;
  }

  .model-pill:hover {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .model-name {
    max-width: 190px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .chevron {
    font-size: 10px;
    color: var(--text-muted);
  }

  .mode-switch {
    height: 28px;
    padding: 2px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    display: inline-flex;
    align-items: center;
  }

  .mode-opt {
    height: 22px;
    padding: 0 10px;
    border: none;
    border-radius: 999px;
    background: transparent;
    color: var(--text-muted);
    font-size: 11.5px;
    font-weight: 500;
    transition: background-color 110ms ease, color 110ms ease;
  }

  .mode-opt:hover {
    color: var(--text-secondary);
  }

  .mode-opt.active {
    background: var(--bg-elevated);
    color: var(--text-primary);
  }

  .circle-cta {
    width: 30px;
    height: 30px;
    border-radius: 50%;
    border: none;
    background: var(--cta-bg);
    color: var(--cta-text);
    display: grid;
    place-items: center;
    transition: background-color 110ms ease, opacity 110ms ease, transform 110ms ease;
  }

  .circle-cta:hover:not(:disabled) {
    background: var(--cta-hover);
  }

  .circle-cta:disabled {
    opacity: 0.25;
    cursor: not-allowed;
  }

  .circle-cta.stop {
    background: var(--bg-elevated);
    color: var(--text-primary);
    border: 1px solid var(--border-strong);
  }

  .stop-sq {
    width: 9px;
    height: 9px;
    border-radius: 2px;
    background: var(--text-primary);
  }
</style>
