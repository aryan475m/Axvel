<script lang="ts">
  import { onMount } from "svelte";
  import { formatFileSize, getFileBadge, splitFilePath } from "../lib/fileIcons";
  import { store } from "../lib/store.svelte";

  type ScopeFilter = "all" | "recent" | "changed";

  interface QuickOpenItem {
    path: string;
    sizeBytes?: number;
    group: "Recent" | "Changed" | "Files";
  }

  let query = $state("");
  let scopeFilter = $state<ScopeFilter>("all");
  let scopeMenuOpen = $state(false);
  let selectedIdx = $state(0);
  let inputEl: HTMLInputElement | undefined = $state();
  let queryTimer: ReturnType<typeof setTimeout> | null = null;

  onMount(() => {
    inputEl?.focus();
    return () => {
      if (queryTimer) clearTimeout(queryTimer);
    };
  });

  function close(): void {
    store.closeQuickOpen();
  }

  function scoreMatch(path: string, q: string): number | null {
    const lower = path.toLowerCase();
    const { base } = splitFilePath(lower);
    if (!q) return 1;
    if (base === q) return 10000;
    if (base.startsWith(q)) return 8000 - base.length;
    const baseIdx = base.indexOf(q);
    if (baseIdx >= 0) return 6000 - baseIdx * 4 - base.length;
    const pathIdx = lower.indexOf(q);
    if (pathIdx >= 0) return 4000 - pathIdx * 2 - lower.length;

    // Fuzzy subsequence check
    let qi = 0;
    for (let i = 0; i < base.length && qi < q.length; i += 1) {
      if (base[i] === q[qi]) qi += 1;
    }
    if (qi === q.length) return 2000 - base.length;

    qi = 0;
    for (let i = 0; i < lower.length && qi < q.length; i += 1) {
      if (lower[i] === q[qi]) qi += 1;
    }
    if (qi === q.length) return 1000 - lower.length;
    return null;
  }

  let items = $derived.by<QuickOpenItem[]>(() => {
    const q = query.trim().toLowerCase();
    const sizeMap = new Map<string, number>();
    for (const f of store.workspaceFiles) {
      sizeMap.set(f.path, f.size_bytes);
    }

    const changedPaths = new Set<string>();
    for (const f of store.gitDiff?.files ?? []) {
      changedPaths.add(f.path);
    }

    const pool: QuickOpenItem[] = [];
    const seen = new Set<string>();

    if (scopeFilter === "all" || scopeFilter === "recent") {
      for (const p of store.recentFiles) {
        if (!seen.has(p)) {
          seen.add(p);
          pool.push({ path: p, sizeBytes: sizeMap.get(p), group: "Recent" });
        }
      }
    }

    if (scopeFilter === "all" || scopeFilter === "changed") {
      for (const p of changedPaths) {
        if (!seen.has(p)) {
          seen.add(p);
          pool.push({ path: p, sizeBytes: sizeMap.get(p), group: "Changed" });
        }
      }
    }

    if (scopeFilter === "all") {
      for (const f of store.workspaceFiles) {
        if (!seen.has(f.path)) {
          seen.add(f.path);
          pool.push({ path: f.path, sizeBytes: f.size_bytes, group: "Files" });
        }
      }
    }

    if (!q) {
      return pool.slice(0, 120);
    }

    const scored: { item: QuickOpenItem; score: number }[] = [];
    for (const item of pool) {
      const s = scoreMatch(item.path, q);
      if (s !== null) {
        const boost = item.group === "Recent" ? 120 : item.group === "Changed" ? 80 : 0;
        scored.push({ item, score: s + boost });
      }
    }
    scored.sort((a, b) => b.score - a.score || a.item.path.localeCompare(b.item.path));
    return scored.slice(0, 120).map((x) => x.item);
  });

  $effect(() => {
    const len = items.length;
    if (selectedIdx >= len) {
      selectedIdx = Math.max(0, len - 1);
    }
  });

  function handleQueryInput(): void {
    selectedIdx = 0;
    if (store.workspaceFilesTruncated) {
      if (queryTimer) clearTimeout(queryTimer);
      queryTimer = setTimeout(() => {
        void store.refreshWorkspaceFiles(query);
      }, 180);
    }
  }

  function openItem(item: QuickOpenItem): void {
    close();
    store.openFileTab(item.path);
  }

  function handleKeydown(e: KeyboardEvent): void {
    if (e.key === "Escape") {
      e.preventDefault();
      if (scopeMenuOpen) {
        scopeMenuOpen = false;
      } else {
        close();
      }
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      if (items.length > 0) {
        selectedIdx = (selectedIdx + 1) % items.length;
      }
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      if (items.length > 0) {
        selectedIdx = (selectedIdx - 1 + items.length) % items.length;
      }
    } else if (e.key === "Enter") {
      e.preventDefault();
      const target = items[selectedIdx];
      if (target) openItem(target);
    }
  }

  function handleBackdropClick(e: MouseEvent): void {
    if (e.target === e.currentTarget) {
      close();
    }
  }

  let scopeLabel = $derived(
    scopeFilter === "recent" ? "Recent" : scopeFilter === "changed" ? "Changed" : "Files",
  );
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="qo-backdrop" onclick={handleBackdropClick}>
  <div class="qo-modal" role="dialog" aria-modal="true" aria-label="Quick Open File">
    <div class="qo-input-row">
      <div class="scope-wrap">
        <button
          type="button"
          class="scope-pill"
          onclick={() => (scopeMenuOpen = !scopeMenuOpen)}
        >
          <span>{scopeLabel}</span>
          <span class="chev">▾</span>
        </button>
        {#if scopeMenuOpen}
          <div class="scope-menu">
            <button
              type="button"
              class:active={scopeFilter === "all"}
              onclick={() => {
                scopeFilter = "all";
                scopeMenuOpen = false;
              }}
            >
              All Files
            </button>
            <button
              type="button"
              class:active={scopeFilter === "recent"}
              onclick={() => {
                scopeFilter = "recent";
                scopeMenuOpen = false;
              }}
            >
              Recent Files
            </button>
            <button
              type="button"
              class:active={scopeFilter === "changed"}
              onclick={() => {
                scopeFilter = "changed";
                scopeMenuOpen = false;
              }}
            >
              Changed Files
            </button>
          </div>
        {/if}
      </div>

      <span class="qo-sep" aria-hidden="true">|</span>

      <input
        bind:this={inputEl}
        type="text"
        bind:value={query}
        placeholder="Search for files in the project…"
        oninput={handleQueryInput}
        onkeydown={handleKeydown}
      />

      {#if store.workspaceFilesLoading}
        <span class="loading-dot mono">…</span>
      {/if}
      <kbd class="mono">ESC</kbd>
    </div>

    <div class="qo-list">
      {#if !store.activeWorkspace}
        <div class="qo-empty">Open a workspace folder first to browse files.</div>
      {:else if items.length === 0}
        <div class="qo-empty">
          {store.workspaceFilesLoading ? "Indexing workspace files…" : "No matching files found."}
        </div>
      {:else}
        {#each items as item, idx (item.path)}
          {@const parts = splitFilePath(item.path)}
          {@const badge = getFileBadge(item.path)}
          <button
            type="button"
            class="qo-row"
            class:selected={idx === selectedIdx}
            onmouseenter={() => (selectedIdx = idx)}
            onclick={() => openItem(item)}
          >
            <span
              class="file-badge mono"
              style={`color: ${badge.color}; border-color: ${badge.color}33`}
            >
              {badge.label}
            </span>
            <span class="qo-base mono">{parts.base}</span>
            {#if parts.dir}
              <span class="qo-dir mono" title={item.path}>{parts.dir}</span>
            {/if}
            <span class="qo-right">
              {#if item.group !== "Files"}
                <span class="qo-tag mono">{item.group}</span>
              {/if}
              {#if item.sizeBytes !== undefined}
                <span class="qo-size mono">{formatFileSize(item.sizeBytes)}</span>
              {/if}
            </span>
          </button>
        {/each}
      {/if}
    </div>
  </div>
</div>

<style>
  .qo-backdrop {
    position: fixed;
    inset: 0;
    z-index: 75;
    background: rgba(0, 0, 0, 0.68);
    backdrop-filter: blur(6px);
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding-top: 12vh;
  }

  .qo-modal {
    width: min(640px, calc(100vw - 32px));
    background: var(--bg-surface);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    overflow: hidden;
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.78);
  }

  .qo-input-row {
    height: 48px;
    padding: 0 14px;
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    gap: 10px;
  }

  .scope-wrap {
    position: relative;
    flex-shrink: 0;
  }

  .scope-pill {
    height: 26px;
    padding: 0 8px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    color: var(--text-secondary);
    font-size: 11.5px;
    font-weight: 500;
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }

  .scope-pill:hover {
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .chev {
    font-size: 10px;
    color: var(--text-muted);
  }

  .scope-menu {
    position: absolute;
    top: calc(100% + 5px);
    left: 0;
    z-index: 5;
    min-width: 140px;
    padding: 4px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-strong);
    background: var(--bg-elevated);
    box-shadow: 0 10px 28px rgba(0, 0, 0, 0.6);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .scope-menu button {
    height: 28px;
    padding: 0 9px;
    border: none;
    border-radius: 5px;
    background: transparent;
    color: var(--text-secondary);
    font-size: 12px;
    text-align: left;
  }

  .scope-menu button:hover,
  .scope-menu button.active {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .qo-sep {
    color: var(--border-strong);
    font-size: 14px;
    flex-shrink: 0;
  }

  .qo-input-row input {
    flex: 1;
    min-width: 0;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 13.5px;
    outline: none;
  }

  .qo-input-row input::placeholder {
    color: var(--text-muted);
  }

  .loading-dot {
    font-size: 12px;
    color: var(--text-muted);
  }

  .qo-input-row kbd {
    font-size: 10px;
    padding: 2px 6px;
    border-radius: 4px;
    border: 1px solid var(--border-subtle);
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .qo-list {
    max-height: 390px;
    overflow-y: auto;
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .qo-empty {
    padding: 24px 12px;
    font-size: 12.5px;
    color: var(--text-muted);
    text-align: center;
  }

  .qo-row {
    height: 36px;
    padding: 0 10px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    display: flex;
    align-items: center;
    gap: 9px;
    text-align: left;
    flex-shrink: 0;
  }

  .qo-row.selected {
    background: var(--bg-hover);
  }

  .file-badge {
    width: 24px;
    height: 18px;
    display: grid;
    place-items: center;
    font-size: 9px;
    font-weight: 600;
    border-radius: 4px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    flex-shrink: 0;
  }

  .qo-base {
    font-size: 12.5px;
    font-weight: 500;
    color: var(--text-primary);
    flex-shrink: 0;
  }

  .qo-dir {
    flex: 1;
    min-width: 0;
    font-size: 11px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .qo-right {
    margin-left: auto;
    display: inline-flex;
    align-items: center;
    gap: 7px;
    flex-shrink: 0;
  }

  .qo-tag {
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 999px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .qo-size {
    font-size: 10.5px;
    color: var(--text-muted);
  }
</style>
