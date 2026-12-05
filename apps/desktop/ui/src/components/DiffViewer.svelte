<script lang="ts">
  import { store } from "../lib/store.svelte";
  import type { DiffLineDto } from "../lib/types";

  let viewMode = $state<"unified" | "split">("unified");
  let selectedPath = $state<string | null>(null);

  let diff = $derived(store.activeSessionDiff);
  let files = $derived(diff?.files ?? []);

  $effect(() => {
    if (files.length === 0) {
      selectedPath = null;
    } else if (!selectedPath || !files.some((f) => f.path === selectedPath)) {
      selectedPath = files[0].path;
    }
  });

  let activeFile = $derived.by(() => {
    if (!selectedPath) return files[0] ?? null;
    return files.find((f) => f.path === selectedPath) ?? files[0] ?? null;
  });

  interface SplitRow {
    left: DiffLineDto | null;
    right: DiffLineDto | null;
  }

  function toSplitRows(lines: DiffLineDto[]): SplitRow[] {
    const rows: SplitRow[] = [];
    let i = 0;
    while (i < lines.length) {
      const cur = lines[i];
      if (cur.kind === "context") {
        rows.push({ left: cur, right: cur });
        i += 1;
      } else if (cur.kind === "del") {
        const dels: DiffLineDto[] = [];
        while (i < lines.length && lines[i].kind === "del") {
          dels.push(lines[i]);
          i += 1;
        }
        const adds: DiffLineDto[] = [];
        while (i < lines.length && lines[i].kind === "add") {
          adds.push(lines[i]);
          i += 1;
        }
        const count = Math.max(dels.length, adds.length);
        for (let k = 0; k < count; k += 1) {
          rows.push({ left: dels[k] ?? null, right: adds[k] ?? null });
        }
      } else {
        rows.push({ left: null, right: cur });
        i += 1;
      }
    }
    return rows;
  }

  function statusChar(status: string): string {
    if (status === "added") return "A";
    if (status === "deleted") return "D";
    return "M";
  }
</script>

<div class="diff-viewer">
  <div class="diff-toolbar">
    <div class="summary-stats mono">
      {#if diff && files.length > 0}
        <span>{files.length} {files.length === 1 ? "file" : "files"}</span>
        <span class="add">+{diff.total_added}</span>
        <span class="del">-{diff.total_removed}</span>
      {:else}
        <span>No file changes</span>
      {/if}
    </div>

    <div class="toolbar-actions">
      <div class="segmented" role="group" aria-label="Diff view mode">
        <button
          type="button"
          class:active={viewMode === "unified"}
          onclick={() => (viewMode = "unified")}
        >
          Unified
        </button>
        <button
          type="button"
          class:active={viewMode === "split"}
          onclick={() => (viewMode = "split")}
        >
          Split
        </button>
      </div>

      <button
        type="button"
        class="tool-btn"
        title={store.inspectorExpanded ? "Restore inspector width" : "Expand diff view"}
        onclick={() => store.toggleInspectorExpanded()}
      >
        {store.inspectorExpanded ? "Collapse" : "Expand"}
      </button>

      <button
        type="button"
        class="tool-btn"
        title="Refresh diff"
        disabled={!store.activeSessionId}
        onclick={() => void store.refreshSessionDiff()}
      >
        ↻
      </button>
    </div>
  </div>

  {#if files.length === 0}
    <div class="empty-diff">
      No modified files detected for this session yet. Edits made during turns or uncommitted Git changes appear here.
    </div>
  {:else}
    <div class="file-tabs">
      {#each files as f (f.path)}
        <button
          type="button"
          class="file-pill mono"
          class:active={activeFile?.path === f.path}
          title={f.path}
          onclick={() => (selectedPath = f.path)}
        >
          <span class="f-badge" class:added={f.status === "added"} class:deleted={f.status === "deleted"}>
            {statusChar(f.status)}
          </span>
          <span class="f-name">{f.path}</span>
          <span class="f-counts">
            <span class="add">+{f.added}</span>
            <span class="del">-{f.removed}</span>
          </span>
        </button>
      {/each}
    </div>

    {#if activeFile}
      <div class="hunks-scroll">
        {#each activeFile.hunks as hunk, idx (idx)}
          <div class="hunk-box">
            <div class="hunk-head mono">{hunk.header}</div>

            {#if viewMode === "unified"}
              <div class="code-lines mono">
                {#each hunk.lines as ln, li (li)}
                  <div
                    class="diff-line"
                    class:is-add={ln.kind === "add"}
                    class:is-del={ln.kind === "del"}
                  >
                    <span class="ln-num">{ln.old_line ?? ""}</span>
                    <span class="ln-num">{ln.new_line ?? ""}</span>
                    <span class="ln-sig">
                      {ln.kind === "add" ? "+" : ln.kind === "del" ? "-" : " "}
                    </span>
                    <span class="ln-text">{ln.text}</span>
                  </div>
                {/each}
              </div>
            {:else}
              <div class="split-lines mono">
                {#each toSplitRows(hunk.lines) as row, ri (ri)}
                  <div class="split-row">
                    <div class="split-cell" class:is-del={row.left?.kind === "del"}>
                      <span class="ln-num">{row.left?.old_line ?? ""}</span>
                      <span class="ln-sig">{row.left?.kind === "del" ? "-" : " "}</span>
                      <span class="ln-text">{row.left?.text ?? ""}</span>
                    </div>
                    <div class="split-cell" class:is-add={row.right?.kind === "add"}>
                      <span class="ln-num">{row.right?.new_line ?? ""}</span>
                      <span class="ln-sig">{row.right?.kind === "add" ? "+" : " "}</span>
                      <span class="ln-text">{row.right?.text ?? ""}</span>
                    </div>
                  </div>
                {/each}
              </div>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  {/if}
</div>

<style>
  .diff-viewer {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-height: 0;
    flex: 1;
  }

  .diff-toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }

  .summary-stats {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 11.5px;
    color: var(--text-secondary);
  }

  .add {
    color: var(--status-ok);
  }

  .del {
    color: var(--status-err);
  }

  .toolbar-actions {
    display: flex;
    align-items: center;
    gap: 6px;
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

  .tool-btn {
    height: 26px;
    padding: 0 8px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11px;
  }

  .tool-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .empty-diff {
    padding: 18px 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-muted);
    font-size: 12px;
    line-height: 1.5;
  }

  .file-tabs {
    display: flex;
    flex-direction: column;
    gap: 4px;
    max-height: 140px;
    overflow-y: auto;
  }

  .file-pill {
    padding: 6px 9px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 11px;
    text-align: left;
  }

  .file-pill:hover,
  .file-pill.active {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .f-badge {
    font-size: 10px;
    font-weight: 600;
    color: var(--status-warn);
    flex-shrink: 0;
  }

  .f-badge.added {
    color: var(--status-ok);
  }

  .f-badge.deleted {
    color: var(--status-err);
  }

  .f-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .f-counts {
    display: inline-flex;
    gap: 5px;
    flex-shrink: 0;
  }

  .hunks-scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .hunk-box {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--bg-canvas);
    overflow: hidden;
  }

  .hunk-head {
    padding: 5px 10px;
    font-size: 11px;
    color: var(--text-muted);
    background: var(--bg-context-bar);
    border-bottom: 1px solid var(--border-subtle);
  }

  .code-lines,
  .split-lines {
    overflow-x: auto;
    font-size: 11.5px;
    line-height: 1.5;
    user-select: text;
  }

  .diff-line {
    display: grid;
    grid-template-columns: 36px 36px 16px 1fr;
    padding: 0 8px;
    white-space: pre;
  }

  .split-row {
    display: grid;
    grid-template-columns: 1fr 1fr;
    border-bottom: 1px solid rgba(255, 255, 255, 0.02);
  }

  .split-cell {
    display: grid;
    grid-template-columns: 32px 14px 1fr;
    padding: 0 6px;
    white-space: pre;
    overflow: hidden;
    border-right: 1px solid var(--border-subtle);
  }

  .split-cell:last-child {
    border-right: none;
  }

  .is-add {
    background: rgba(74, 222, 128, 0.09);
  }

  .is-del {
    background: rgba(248, 113, 113, 0.09);
  }

  .is-add .ln-sig {
    color: var(--status-ok);
  }

  .is-del .ln-sig {
    color: var(--status-err);
  }

  .ln-num {
    color: var(--text-muted);
    text-align: right;
    padding-right: 6px;
    user-select: none;
  }

  .ln-sig {
    color: var(--text-muted);
    user-select: none;
  }

  .ln-text {
    color: var(--text-primary);
  }
</style>
