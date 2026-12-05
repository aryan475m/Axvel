<script lang="ts">
  import { store } from "../lib/store.svelte";
  import type { RewindScope } from "../lib/types";

  let scope = $state<RewindScope>("both");
  let confirmingId = $state<string | null>(null);
  let busy = $state(false);
  let statusMessage = $state<string | null>(null);

  let checkpoints = $derived([...store.activeCheckpoints].reverse());

  function formatTime(iso: string): string {
    const dt = new Date(iso);
    if (Number.isNaN(dt.getTime())) return iso;
    return dt.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
  }

  async function handleSaveSnapshot(): Promise<void> {
    if (!store.activeSessionId || busy) return;
    busy = true;
    statusMessage = null;
    try {
      await store.createManualCheckpoint();
      statusMessage = "Snapshot saved.";
    } catch (err) {
      statusMessage = err instanceof Error ? err.message : String(err);
    } finally {
      busy = false;
    }
  }

  async function handleConfirmRestore(checkpointId: string): Promise<void> {
    if (busy) return;
    busy = true;
    statusMessage = null;
    try {
      await store.rewindSession(checkpointId, scope);
      confirmingId = null;
      statusMessage = `Restored (${scope}). A pre-rewind safety checkpoint was created.`;
    } catch (err) {
      statusMessage = err instanceof Error ? err.message : String(err);
    } finally {
      busy = false;
    }
  }
</script>

<div class="checkpoints-panel">
  <div class="cp-toolbar">
    <div class="segmented" role="group" aria-label="Restore scope">
      <button type="button" class:active={scope === "both"} onclick={() => (scope = "both")}>
        Both
      </button>
      <button type="button" class:active={scope === "code"} onclick={() => (scope = "code")}>
        Code
      </button>
      <button type="button" class:active={scope === "chat"} onclick={() => (scope = "chat")}>
        Chat
      </button>
    </div>

    <button
      type="button"
      class="save-btn"
      disabled={!store.activeSessionId || busy}
      onclick={() => handleSaveSnapshot()}
    >
      + Snapshot
    </button>
  </div>

  {#if statusMessage}
    <div class="cp-status mono">{statusMessage}</div>
  {/if}

  <div class="cp-list">
    {#if checkpoints.length === 0}
      <div class="empty-cp">
        No checkpoints recorded for this session yet. Automatic snapshots are captured before each turn.
      </div>
    {:else}
      {#each checkpoints as cp (cp.id)}
        <div class="cp-card">
          <div class="cp-top">
            <span class="cp-kind mono" class:safety={cp.kind === "pre_rewind"}>
              {cp.kind}
            </span>
            <span class="cp-time mono">{formatTime(cp.created_at)}</span>
          </div>

          <div class="cp-meta mono">
            <span>seq {cp.msg_seq}</span>
            <span>·</span>
            <span>{cp.git_oid ? cp.git_oid.slice(0, 14) : "chat only"}</span>
          </div>

          {#if confirmingId === cp.id}
            <div class="confirm-box">
              <div class="confirm-text">
                Restore <strong>{scope}</strong> to this checkpoint? A pre-rewind checkpoint will be taken first.
              </div>
              <div class="confirm-actions">
                <button
                  type="button"
                  class="cta-btn"
                  disabled={busy}
                  onclick={() => handleConfirmRestore(cp.id)}
                >
                  {busy ? "Restoring…" : "Confirm"}
                </button>
                <button
                  type="button"
                  class="ghost-btn"
                  disabled={busy}
                  onclick={() => (confirmingId = null)}
                >
                  Cancel
                </button>
              </div>
            </div>
          {:else}
            <div class="cp-actions">
              <button
                type="button"
                class="restore-btn"
                disabled={busy || (scope === "code" && !cp.git_oid)}
                onclick={() => (confirmingId = cp.id)}
              >
                Restore
              </button>
            </div>
          {/if}
        </div>
      {/each}
    {/if}
  </div>
</div>

<style>
  .checkpoints-panel {
    display: flex;
    flex-direction: column;
    gap: 10px;
    flex: 1;
    min-height: 0;
    padding: 14px 16px;
  }

  .cp-toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .segmented {
    display: inline-flex;
    padding: 2px;
    border-radius: 6px;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
  }

  .segmented button {
    height: 22px;
    padding: 0 8px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-muted);
    font-size: 11px;
  }

  .segmented button.active {
    background: var(--bg-elevated);
    color: var(--text-primary);
  }

  .save-btn {
    height: 26px;
    padding: 0 9px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 11.5px;
  }

  .save-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .save-btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .cp-status {
    padding: 7px 9px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    font-size: 11px;
    color: var(--text-secondary);
  }

  .cp-list {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .empty-cp {
    padding: 16px 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-muted);
    font-size: 12px;
    line-height: 1.5;
  }

  .cp-card {
    padding: 9px 10px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .cp-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .cp-kind {
    font-size: 10.5px;
    padding: 1px 6px;
    border-radius: 4px;
    background: var(--bg-elevated);
    color: var(--text-primary);
  }

  .cp-kind.safety {
    color: var(--status-warn);
  }

  .cp-time,
  .cp-meta {
    font-size: 11px;
    color: var(--text-muted);
    display: flex;
    gap: 5px;
  }

  .cp-actions {
    display: flex;
    justify-content: flex-end;
    margin-top: 2px;
  }

  .restore-btn,
  .ghost-btn {
    height: 24px;
    padding: 0 9px;
    border-radius: 5px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    color: var(--text-secondary);
    font-size: 11px;
  }

  .restore-btn:hover:not(:disabled),
  .ghost-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .restore-btn:disabled {
    opacity: 0.35;
    cursor: not-allowed;
  }

  .confirm-box {
    margin-top: 4px;
    padding: 8px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-strong);
    background: var(--bg-context-bar);
    display: flex;
    flex-direction: column;
    gap: 7px;
  }

  .confirm-text {
    font-size: 11px;
    color: var(--text-secondary);
    line-height: 1.45;
  }

  .confirm-actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
  }

  .cta-btn {
    height: 24px;
    padding: 0 10px;
    border-radius: 5px;
    border: none;
    background: var(--cta-bg);
    color: var(--cta-text);
    font-size: 11px;
    font-weight: 500;
  }

  .cta-btn:hover:not(:disabled) {
    background: var(--cta-hover);
  }
</style>
