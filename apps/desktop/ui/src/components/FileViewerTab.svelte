<script lang="ts">
  import { formatFileSize, getFileBadge, splitFilePath } from "../lib/fileIcons";
  import { highlightLines } from "../lib/highlight";
  import { readWorkspaceFile } from "../lib/ipc";
  import { store } from "../lib/store.svelte";
  import type { WorkspaceReadFileResult } from "../lib/types";

  interface Props {
    filePath: string;
  }

  let { filePath }: Props = $props();

  let loading = $state(false);
  let error = $state<string | null>(null);
  let fileData = $state<WorkspaceReadFileResult | null>(null);
  let copied = $state(false);

  let pathInfo = $derived(splitFilePath(filePath));
  let badge = $derived(getFileBadge(filePath));
  let renderedLines = $derived.by(() => {
    if (!fileData || fileData.binary || !fileData.content) return [];
    const lang = fileData.language ?? badge.lang;
    return highlightLines(fileData.content, lang);
  });

  async function loadFile(): Promise<void> {
    const ws = store.activeWorkspace;
    if (!ws || !filePath) {
      error = "No active workspace selected.";
      fileData = null;
      return;
    }
    loading = true;
    error = null;
    try {
      fileData = await readWorkspaceFile({
        workspace: ws,
        path: filePath,
      });
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
      fileData = null;
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    const _ws = store.activeWorkspace;
    const _path = filePath;
    if (_ws && _path) {
      void loadFile();
    }
  });

  function copyPath(): void {
    void navigator.clipboard.writeText(filePath).then(() => {
      copied = true;
      setTimeout(() => {
        copied = false;
      }, 1400);
    });
  }

  function attachToChat(): void {
    const target = fileData?.path ?? filePath;
    if (!store.attachedFiles.includes(target)) {
      store.attachedFiles = [...store.attachedFiles, target];
    }
  }
</script>

<div class="file-viewer">
  <div class="fv-header">
    <div class="fv-path-wrap">
      <span class="file-badge mono" style={`color: ${badge.color}; border-color: ${badge.color}33`}>
        {badge.label}
      </span>
      <span class="fv-dir mono" title={filePath}>
        {#if pathInfo.dir}
          {pathInfo.dir}/
        {/if}
      </span>
      <span class="fv-name mono">{pathInfo.base}</span>
      {#if fileData}
        <span class="fv-meta mono">
          {#if fileData.language}
            <span>{fileData.language}</span>
            <span>·</span>
          {/if}
          <span>{fileData.total_lines} lines</span>
          <span>·</span>
          <span>{formatFileSize(fileData.size_bytes)}</span>
        </span>
      {/if}
    </div>

    <div class="fv-actions">
      <button type="button" class="fv-btn" onclick={attachToChat}>
        + Attach
      </button>
      <button type="button" class="fv-btn" onclick={copyPath}>
        {copied ? "Copied" : "Copy path"}
      </button>
      <button
        type="button"
        class="fv-btn"
        title="Reload file"
        disabled={loading}
        onclick={() => void loadFile()}
      >
        ↻
      </button>
    </div>
  </div>

  {#if fileData?.truncated}
    <div class="fv-notice mono">
      File exceeds 1 MiB preview cap — showing leading portion.
    </div>
  {/if}

  <div class="fv-body">
    {#if loading && !fileData}
      <div class="fv-state">Loading {pathInfo.base}…</div>
    {:else if error}
      <div class="fv-state err mono">{error}</div>
    {:else if fileData?.binary}
      <div class="fv-state">
        Binary file ({formatFileSize(fileData.size_bytes)}) — text preview unavailable.
      </div>
    {:else if renderedLines.length === 0}
      <div class="fv-state">File is empty.</div>
    {:else}
      <div class="code-scroll mono">
        {#each renderedLines as htmlLine, idx (idx)}
          <div class="code-row">
            <span class="gutter">{idx + 1}</span>
            <span class="code-line">{@html htmlLine}</span>
          </div>
        {/each}
      </div>
    {/if}
  </div>
</div>

<style>
  .file-viewer {
    flex: 1;
    min-height: 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-canvas);
  }

  .fv-header {
    height: 38px;
    padding: 0 12px;
    background: var(--bg-context-bar);
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-shrink: 0;
  }

  .fv-path-wrap {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 6px;
    overflow: hidden;
  }

  .file-badge {
    font-size: 9.5px;
    font-weight: 600;
    padding: 1px 5px;
    border-radius: 4px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    flex-shrink: 0;
  }

  .fv-dir {
    font-size: 11.5px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .fv-name {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-primary);
    flex-shrink: 0;
  }

  .fv-meta {
    margin-left: 8px;
    font-size: 10.5px;
    color: var(--text-muted);
    display: inline-flex;
    align-items: center;
    gap: 5px;
    flex-shrink: 0;
  }

  .fv-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .fv-btn {
    height: 24px;
    padding: 0 8px;
    border-radius: 5px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11px;
  }

  .fv-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .fv-notice {
    padding: 6px 12px;
    font-size: 11px;
    color: var(--status-warn);
    background: var(--status-warn-bg);
    border-bottom: 1px solid var(--border-subtle);
    flex-shrink: 0;
  }

  .fv-body {
    flex: 1;
    min-height: 0;
    overflow: auto;
    user-select: text;
    -webkit-user-select: text;
  }

  .fv-state {
    padding: 24px 18px;
    font-size: 12.5px;
    color: var(--text-muted);
  }

  .fv-state.err {
    color: var(--status-err);
  }

  .code-scroll {
    min-width: max-content;
    padding: 8px 0;
    font-size: 12px;
    line-height: 1.56;
  }

  .code-row {
    display: flex;
    align-items: baseline;
    padding-right: 20px;
  }

  .code-row:hover {
    background: rgba(255, 255, 255, 0.025);
  }

  .gutter {
    width: 52px;
    padding-right: 14px;
    text-align: right;
    color: #52525b;
    flex-shrink: 0;
    user-select: none;
    -webkit-user-select: none;
  }

  .code-line {
    white-space: pre;
    color: var(--text-primary);
  }
</style>
