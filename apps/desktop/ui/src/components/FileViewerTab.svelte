<script lang="ts">
  import { tick } from "svelte";
  import { formatFileSize, getFileBadge, splitFilePath } from "../lib/fileIcons";
  import { highlightLines } from "../lib/highlight";
  import { readWorkspaceFile } from "../lib/ipc";
  import { store } from "../lib/store.svelte";
  import type { DiagnosticItem, WorkspaceReadFileResult } from "../lib/types";

  interface Props {
    filePath: string;
    targetLine?: number;
    targetLineSeq?: number;
  }

  let { filePath, targetLine, targetLineSeq }: Props = $props();

  let loading = $state(false);
  let error = $state<string | null>(null);
  let fileData = $state<WorkspaceReadFileResult | null>(null);
  let copied = $state(false);
  let scrollEl: HTMLDivElement | undefined = $state();

  let pathInfo = $derived(splitFilePath(filePath));
  let badge = $derived(getFileBadge(filePath));
  let fileDiagnosticsByLine = $derived.by(() => {
    const map = new Map<number, DiagnosticItem[]>();
    const normTarget = filePath.replace(/\\/g, "/").toLowerCase();
    for (const d of store.diagnostics) {
      const normDiag = d.file.replace(/\\/g, "/").toLowerCase();
      if (normDiag === normTarget || normTarget.endsWith(`/${normDiag}`)) {
        const list = map.get(d.line) ?? [];
        list.push(d);
        map.set(d.line, list);
      }
    }
    return map;
  });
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

  $effect(() => {
    const line = targetLine;
    void targetLineSeq;
    const loaded = renderedLines.length;
    if (!line || line <= 0 || loaded === 0) return;
    void tick().then(() => {
      const row = scrollEl?.querySelector<HTMLElement>(`[data-line="${line}"]`);
      row?.scrollIntoView({ behavior: "smooth", block: "center" });
    });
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
      <div class="code-scroll mono" bind:this={scrollEl}>
        {#each renderedLines as htmlLine, idx (idx)}
          {@const lineNum = idx + 1}
          {@const lineDiags = fileDiagnosticsByLine.get(lineNum)}
          {@const hasErr = lineDiags?.some((d) => d.severity === "error") ?? false}
          {@const hasWarn = !hasErr && (lineDiags?.some((d) => d.severity === "warning") ?? false)}
          <div
            class="code-row"
            class:is-target={targetLine === lineNum}
            class:has-diag-err={hasErr}
            class:has-diag-warn={hasWarn}
            data-line={lineNum}
            title={lineDiags?.map((d) => d.message).join("\n")}
          >
            <span class="gutter">
              {#if lineDiags && lineDiags.length > 0}
                <span class="diag-dot" class:err={hasErr} class:warn={hasWarn}></span>
              {/if}
              <span>{lineNum}</span>
            </span>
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

  .code-row.is-target {
    background: rgba(255, 255, 255, 0.06);
  }

  .code-row.has-diag-err {
    background: rgba(248, 113, 113, 0.06);
  }

  .code-row.has-diag-warn {
    background: rgba(251, 191, 36, 0.05);
  }

  .gutter {
    width: 56px;
    padding-right: 14px;
    text-align: right;
    color: #52525b;
    flex-shrink: 0;
    user-select: none;
    -webkit-user-select: none;
    display: inline-flex;
    align-items: center;
    justify-content: flex-end;
    gap: 5px;
  }

  .diag-dot {
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--text-muted);
    flex-shrink: 0;
  }

  .diag-dot.err {
    background: var(--status-err);
  }

  .diag-dot.warn {
    background: var(--status-warn);
  }

  .code-line {
    white-space: pre;
    color: var(--text-primary);
  }
</style>
