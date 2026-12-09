<script lang="ts">
  import { onMount } from "svelte";
  import { store } from "../lib/store.svelte";
  import type { WorkspaceSummaryDto } from "../lib/types";

  let query = $state("");
  let selectedIdx = $state(0);
  let inputEl: HTMLInputElement | undefined = $state();

  onMount(() => {
    const release = store.registerBlockingOverlay();
    void store.refreshWorkspaces();
    inputEl?.focus();
    return release;
  });

  function close(): void {
    store.closeWorkspaceSwitcher();
  }

  function fuzzyScore(text: string, q: string): number | null {
    const hay = text.toLowerCase();
    if (!q) return 1;
    if (hay === q) return 10000;
    if (hay.startsWith(q)) return 8000 - hay.length;
    const idx = hay.indexOf(q);
    if (idx >= 0) return 5000 - idx * 3 - hay.length;

    let qi = 0;
    for (let i = 0; i < hay.length && qi < q.length; i += 1) {
      if (hay[i] === q[qi]) qi += 1;
    }
    if (qi === q.length) return 1500 - hay.length;
    return null;
  }

  let filtered = $derived.by<WorkspaceSummaryDto[]>(() => {
    const q = query.trim().toLowerCase();
    if (!q) return store.registeredWorkspaces;

    const scored: { ws: WorkspaceSummaryDto; score: number }[] = [];
    for (const ws of store.registeredWorkspaces) {
      const nameScore = fuzzyScore(ws.name, q);
      const branchScore = ws.branch ? fuzzyScore(ws.branch, q) : null;
      const pathScore = fuzzyScore(ws.root_path, q);
      const wtTag = ws.is_worktree && "worktree wt".includes(q) ? 2000 : null;
      const best = Math.max(
        nameScore !== null ? nameScore + 500 : -1,
        branchScore !== null ? branchScore + 250 : -1,
        pathScore !== null ? pathScore : -1,
        wtTag ?? -1,
      );
      if (best >= 0) {
        scored.push({ ws, score: best });
      }
    }
    scored.sort((a, b) => b.score - a.score);
    return scored.map((s) => s.ws);
  });

  $effect(() => {
    const len = filtered.length;
    if (selectedIdx >= len) {
      selectedIdx = Math.max(0, len - 1);
    }
  });

  async function selectWorkspace(ws: WorkspaceSummaryDto): Promise<void> {
    close();
    await store.switchToWorkspace({ workspaceId: ws.id });
  }

  async function handleOpenFolder(): Promise<void> {
    close();
    await store.browseWorkspace();
  }

  function handleKeydown(e: KeyboardEvent): void {
    if (e.key === "Escape") {
      e.preventDefault();
      close();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      if (filtered.length > 0) {
        selectedIdx = (selectedIdx + 1) % filtered.length;
      }
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      if (filtered.length > 0) {
        selectedIdx = (selectedIdx - 1 + filtered.length) % filtered.length;
      }
    } else if (e.key === "Enter") {
      e.preventDefault();
      const target = filtered[selectedIdx];
      if (target) {
        void selectWorkspace(target);
      } else if (!query.trim()) {
        void handleOpenFolder();
      }
    }
  }

  function handleBackdropClick(e: MouseEvent): void {
    if (e.target === e.currentTarget) {
      close();
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="ws-backdrop" onclick={handleBackdropClick}>
  <div class="ws-modal" role="dialog" aria-modal="true" aria-label="Switch Workspace">
    <div class="ws-input-row">
      <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
        <path
          d="M2 4.2C2 3.54 2.54 3 3.2 3H6.4L7.7 4.4H12.8C13.46 4.4 14 4.94 14 5.6V11.8C14 12.46 13.46 13 12.8 13H3.2C2.54 13 2 12.46 2 11.8V4.2Z"
          stroke="currentColor"
          stroke-width="1.3"
        />
      </svg>
      <input
        bind:this={inputEl}
        type="text"
        bind:value={query}
        placeholder="Search workspaces, worktrees, or branches…"
        onkeydown={handleKeydown}
      />
      <kbd class="mono">ESC</kbd>
    </div>

    <div class="ws-list">
      {#if filtered.length === 0}
        <div class="empty">
          {store.registeredWorkspaces.length === 0
            ? "No recent workspaces registered yet."
            : "No matching workspaces or worktrees."}
        </div>
      {:else}
        {#each filtered as ws, idx (ws.id)}
          <div
            class="ws-row"
            class:selected={idx === selectedIdx}
            class:active={ws.active}
            onmouseenter={() => (selectedIdx = idx)}
          >
            <button
              type="button"
              class="ws-main-btn"
              disabled={!ws.exists}
              title={ws.exists ? ws.root_path : `${ws.root_path} (missing on disk)`}
              onclick={() => void selectWorkspace(ws)}
            >
              <span class="ws-dot" class:active={ws.active} aria-hidden="true"></span>
              <div class="ws-text">
                <div class="ws-top">
                  <span class="ws-name">{ws.name}</span>
                  {#if ws.is_worktree}
                    <span class="ws-badge wt mono">WT</span>
                  {/if}
                  {#if ws.branch}
                    <span class="ws-badge branch mono">{ws.branch}</span>
                  {/if}
                  {#if ws.dirty_count > 0}
                    <span class="ws-badge dirty mono" title="{ws.dirty_count} uncommitted change(s)">
                      {ws.dirty_count}M
                    </span>
                  {/if}
                  {#if !ws.exists}
                    <span class="ws-badge missing mono">missing</span>
                  {/if}
                </div>
                <div class="ws-path mono">{ws.root_path}</div>
              </div>
            </button>

            <div class="ws-actions">
              <button
                type="button"
                class="ws-act-btn"
                class:pinned={ws.pinned}
                title={ws.pinned ? "Unpin workspace" : "Pin workspace"}
                aria-label={ws.pinned ? "Unpin workspace" : "Pin workspace"}
                onclick={(e) => {
                  e.stopPropagation();
                  void store.togglePinWorkspace(ws);
                }}
              >
                {ws.pinned ? "★" : "☆"}
              </button>
              {#if !ws.active}
                <button
                  type="button"
                  class="ws-act-btn del"
                  title="Remove from recents"
                  aria-label="Remove workspace from recents"
                  onclick={(e) => {
                    e.stopPropagation();
                    void store.removeRecentWorkspace(ws);
                  }}
                >
                  ×
                </button>
              {/if}
            </div>
          </div>
        {/each}
      {/if}
    </div>

    <div class="ws-footer">
      <button type="button" class="open-folder-btn" onclick={() => void handleOpenFolder()}>
        <span>+ Open Folder…</span>
      </button>
      <span class="ws-hint mono">↑↓ select · Enter switch · ★ pin</span>
    </div>
  </div>
</div>

<style>
  .ws-backdrop {
    position: fixed;
    inset: 0;
    z-index: 72;
    background: rgba(0, 0, 0, 0.65);
    backdrop-filter: blur(6px);
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding-top: 13vh;
  }

  .ws-modal {
    width: min(600px, calc(100vw - 32px));
    background: var(--bg-surface);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    overflow: hidden;
    box-shadow: 0 20px 56px rgba(0, 0, 0, 0.72);
  }

  .ws-input-row {
    height: 46px;
    padding: 0 14px;
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    gap: 10px;
    color: var(--text-muted);
  }

  .ws-input-row input {
    flex: 1;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 13.5px;
    outline: none;
  }

  .ws-input-row input::placeholder {
    color: var(--text-muted);
  }

  .ws-input-row kbd {
    font-size: 10px;
    padding: 2px 6px;
    border-radius: 4px;
    border: 1px solid var(--border-subtle);
    color: var(--text-muted);
  }

  .ws-list {
    max-height: 360px;
    overflow-y: auto;
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .empty {
    padding: 22px 12px;
    font-size: 12.5px;
    color: var(--text-muted);
    text-align: center;
  }

  .ws-row {
    border-radius: var(--radius-sm);
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 4px 6px 4px 8px;
    transition: background-color 110ms ease;
  }

  .ws-row.selected {
    background: var(--bg-hover);
  }

  .ws-row.active {
    border-left: 2px solid var(--text-primary);
    padding-left: 6px;
  }

  .ws-main-btn {
    flex: 1;
    min-width: 0;
    border: none;
    background: transparent;
    padding: 3px 0;
    display: flex;
    align-items: center;
    gap: 10px;
    text-align: left;
  }

  .ws-main-btn:disabled {
    opacity: 0.45;
  }

  .ws-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--border-strong);
    flex-shrink: 0;
  }

  .ws-dot.active {
    background: var(--status-ok);
  }

  .ws-text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .ws-top {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }

  .ws-name {
    font-size: 12.5px;
    font-weight: 500;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .ws-badge {
    font-size: 10px;
    padding: 1px 5px;
    border-radius: 4px;
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    background: var(--bg-elevated);
    flex-shrink: 0;
  }

  .ws-badge.wt {
    color: var(--text-primary);
    border-color: var(--border-strong);
  }

  .ws-badge.dirty {
    color: var(--status-warn);
    border-color: rgba(251, 191, 36, 0.35);
  }

  .ws-badge.missing {
    color: var(--status-err);
    border-color: rgba(248, 113, 113, 0.35);
  }

  .ws-path {
    font-size: 10.5px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .ws-actions {
    display: flex;
    align-items: center;
    gap: 2px;
    flex-shrink: 0;
  }

  .ws-act-btn {
    width: 24px;
    height: 24px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-muted);
    font-size: 13px;
    display: grid;
    place-items: center;
    transition: background-color 110ms ease, color 110ms ease;
  }

  .ws-act-btn:hover {
    background: var(--bg-elevated);
    color: var(--text-primary);
  }

  .ws-act-btn.pinned {
    color: var(--text-primary);
  }

  .ws-act-btn.del:hover {
    color: var(--status-err);
  }

  .ws-footer {
    border-top: 1px solid var(--border-subtle);
    padding: 8px 12px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    background: var(--bg-chrome);
  }

  .open-folder-btn {
    height: 26px;
    padding: 0 10px;
    border-radius: 5px;
    border: 1px solid var(--border-strong);
    background: var(--bg-elevated);
    color: var(--text-primary);
    font-size: 11.5px;
    font-weight: 500;
  }

  .open-folder-btn:hover {
    background: var(--bg-hover);
  }

  .ws-hint {
    font-size: 10.5px;
    color: var(--text-muted);
  }
</style>
