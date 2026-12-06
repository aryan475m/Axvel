<script lang="ts">
  import { store } from "../lib/store.svelte";
  import type { DiagnosticItem } from "../lib/types";

  interface Props {
    title?: string;
    defaultExpanded?: boolean;
    compact?: boolean;
  }

  let { title = "Problems", defaultExpanded = false, compact = false }: Props = $props();
  let expanded = $state<boolean | null>(null);
  let isExpanded = $derived(expanded ?? defaultExpanded);

  let sortedDiagnostics = $derived.by<DiagnosticItem[]>(() => {
    const rank = (s: DiagnosticItem["severity"]): number => {
      if (s === "error") return 0;
      if (s === "warning") return 1;
      if (s === "info") return 2;
      return 3;
    };
    return [...store.diagnostics].sort((a, b) => {
      const r = rank(a.severity) - rank(b.severity);
      if (r !== 0) return r;
      const f = a.file.localeCompare(b.file);
      if (f !== 0) return f;
      return a.line - b.line || a.col - b.col;
    });
  });

  function badgeSummary(): string {
    const parts: string[] = [];
    if (store.diagnosticsErrors > 0) {
      parts.push(`${store.diagnosticsErrors} ${store.diagnosticsErrors === 1 ? "error" : "errors"}`);
    }
    if (store.diagnosticsWarnings > 0) {
      parts.push(`${store.diagnosticsWarnings} warn`);
    }
    if (parts.length === 0 && store.diagnostics.length > 0) {
      parts.push(`${store.diagnostics.length} info`);
    }
    return parts.join(" · ");
  }
</script>

{#if store.diagnostics.length > 0}
  <div class="problems-box" class:compact>
    <button
      type="button"
      class="problems-header"
      aria-expanded={isExpanded}
      onclick={() => (expanded = !isExpanded)}
    >
      <span class="ph-left">
        <span
          class="ph-dot"
          class:err={store.diagnosticsErrors > 0}
          class:warn={store.diagnosticsErrors === 0 && store.diagnosticsWarnings > 0}
        ></span>
        <span class="ph-title">{title}</span>
        <span class="ph-summary mono">{badgeSummary()}</span>
      </span>
      <span class="ph-chev mono">{isExpanded ? "▾" : "▸"}</span>
    </button>

    {#if isExpanded}
      <div class="problems-list">
        {#each sortedDiagnostics as diag, idx (`${diag.file}:${diag.line}:${diag.col}:${idx}`)}
          <button
            type="button"
            class="problem-row"
            onclick={() => store.openFileTab(diag.file, diag.line)}
            title={`Open ${diag.file} at line ${diag.line}`}
          >
            <span
              class="sev-dot"
              class:err={diag.severity === "error"}
              class:warn={diag.severity === "warning"}
            ></span>
            <div class="problem-body">
              <div class="problem-top">
                <span class="problem-loc mono">{diag.file}:{diag.line}:{diag.col}</span>
                {#if diag.code || diag.source}
                  <span class="problem-meta mono">
                    {[diag.source, diag.code].filter(Boolean).join(" · ")}
                  </span>
                {/if}
              </div>
              <div class="problem-msg">{diag.message}</div>
            </div>
          </button>
        {/each}
      </div>
    {/if}
  </div>
{/if}

<style>
  .problems-box {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--bg-surface);
    overflow: hidden;
  }

  .problems-box.compact {
    border-radius: var(--radius-sm);
  }

  .problems-header {
    width: 100%;
    height: 32px;
    padding: 0 10px;
    border: none;
    background: var(--bg-context-bar);
    color: var(--text-primary);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    text-align: left;
  }

  .problems-header:hover {
    background: var(--bg-hover);
  }

  .ph-left {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
  }

  .ph-dot,
  .sev-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--text-muted);
    flex-shrink: 0;
  }

  .ph-dot.err,
  .sev-dot.err {
    background: var(--status-err);
  }

  .ph-dot.warn,
  .sev-dot.warn {
    background: var(--status-warn);
  }

  .ph-title {
    font-size: 11.5px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .ph-summary {
    font-size: 11px;
    color: var(--text-secondary);
  }

  .ph-chev {
    font-size: 11px;
    color: var(--text-muted);
  }

  .problems-list {
    max-height: 220px;
    overflow-y: auto;
    border-top: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
  }

  .problem-row {
    width: 100%;
    padding: 7px 10px;
    border: none;
    border-bottom: 1px solid var(--border-subtle);
    background: transparent;
    display: flex;
    align-items: flex-start;
    gap: 8px;
    text-align: left;
  }

  .problem-row:last-child {
    border-bottom: none;
  }

  .problem-row:hover {
    background: var(--bg-hover);
  }

  .sev-dot {
    margin-top: 5px;
  }

  .problem-body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .problem-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .problem-loc {
    font-size: 11px;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .problem-meta {
    font-size: 10px;
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .problem-msg {
    font-size: 11.5px;
    line-height: 1.4;
    color: var(--text-secondary);
    word-break: break-word;
  }
</style>
