<script lang="ts">
  import { store } from "../lib/store.svelte";

  interface Props {
    name: string;
    callId: string;
    args: unknown;
    status: "running" | "ok" | "error";
    summary?: string;
    blob?: string | null;
    lspErrors?: number | null;
    lspWarnings?: number | null;
    hooksRan?: string[];
  }

  let {
    name,
    callId,
    args,
    status,
    summary,
    blob,
    lspErrors = null,
    lspWarnings = null,
    hooksRan = [],
  }: Props = $props();
  let expanded = $state(false);

  let isBrowserTool = $derived(
    name === "browser_navigate" || name === "browser_screenshot" || name.startsWith("browser_"),
  );

  let argsText = $derived.by(() => {
    try {
      return JSON.stringify(args, null, 2);
    } catch {
      return String(args);
    }
  });

  let argsPreview = $derived.by(() => {
    if (args && typeof args === "object" && !Array.isArray(args)) {
      const entries = Object.entries(args as Record<string, unknown>);
      if (entries.length === 0) return "";
      const [k, v] = entries[0];
      const valStr = typeof v === "string" ? v : JSON.stringify(v);
      const clipped = valStr.length > 52 ? `${valStr.slice(0, 52)}…` : valStr;
      return `${k}=${clipped}`;
    }
    return "";
  });
</script>

<div class="tool-row" class:is-error={status === "error"}>
  <div class="tool-head">
    <button
      type="button"
      class="tool-trigger"
      onclick={() => (expanded = !expanded)}
      aria-expanded={expanded}
    >
      <span class="tool-left">
        <span
          class="dot"
          class:running={status === "running"}
          class:ok={status === "ok"}
          class:err={status === "error"}
        ></span>
        <span class="tool-name mono">{name}</span>
        {#if argsPreview}
          <span class="tool-preview mono">{argsPreview}</span>
        {/if}
      </span>
      <span class="tool-right">
        {#if hooksRan && hooksRan.length > 0}
          <span class="meta-pill mono" title={`Hooks: ${hooksRan.join(", ")}`}>
            {hooksRan.length === 1 ? `hook:${hooksRan[0]}` : `${hooksRan.length} hooks`}
          </span>
        {/if}
        {#if lspErrors !== null && lspErrors !== undefined}
          <span
            class="meta-pill mono"
            class:diag-err={lspErrors > 0}
            class:diag-warn={lspErrors === 0 && (lspWarnings ?? 0) > 0}
            class:diag-ok={lspErrors === 0 && (lspWarnings ?? 0) === 0}
          >
            {lspErrors > 0
              ? `${lspErrors} err`
              : (lspWarnings ?? 0) > 0
                ? `${lspWarnings} warn`
                : "lsp ok"}
          </span>
        {/if}
        <span class="state-label mono">
          {status === "running" ? "running" : status === "ok" ? "done" : "failed"}
        </span>
        <span class="chevron" class:open={expanded}>▸</span>
      </span>
    </button>

    {#if isBrowserTool}
      <button
        type="button"
        class="open-browser-btn mono"
        onclick={() => store.openBrowserTab()}
      >
        Open Browser →
      </button>
    {/if}
  </div>

  {#if expanded}
    <div class="tool-detail">
      <div class="detail-meta mono">id: {callId}</div>
      <div class="detail-section">
        <div class="detail-label">Arguments</div>
        <pre class="detail-code mono">{argsText}</pre>
      </div>
      {#if summary}
        <div class="detail-section">
          <div class="detail-label">Output</div>
          <pre class="detail-code mono">{summary}</pre>
        </div>
      {/if}
      {#if hooksRan && hooksRan.length > 0}
        <div class="detail-meta mono">hooks: {hooksRan.join(", ")}</div>
      {/if}
      {#if blob}
        <div class="blob-chip mono">blob:{blob.slice(0, 16)}…</div>
      {/if}
    </div>
  {/if}
</div>

<style>
  .tool-row {
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    border-radius: var(--radius-sm);
    overflow: hidden;
  }

  .tool-row.is-error {
    border-color: rgba(248, 113, 113, 0.35);
  }

  .tool-head {
    display: flex;
    align-items: center;
    min-width: 0;
  }

  .tool-trigger {
    flex: 1;
    min-width: 0;
    height: 32px;
    padding: 0 11px;
    border: none;
    background: transparent;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    text-align: left;
    transition: background-color 110ms ease;
  }

  .open-browser-btn {
    height: 22px;
    margin-right: 8px;
    padding: 0 8px;
    border-radius: var(--radius-xs);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 10.5px;
    flex-shrink: 0;
    transition: background-color 110ms ease, color 110ms ease, border-color 110ms ease;
  }

  .open-browser-btn:hover {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .tool-trigger:hover {
    background: var(--bg-hover);
  }

  .tool-left {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    flex-shrink: 0;
  }

  .dot.running {
    background: var(--text-primary);
    animation: pulse 1.1s ease-in-out infinite;
  }

  .dot.ok {
    background: var(--status-ok);
  }

  .dot.err {
    background: var(--status-err);
  }

  .tool-name {
    font-size: 12px;
    font-weight: 500;
    color: var(--text-primary);
    flex-shrink: 0;
  }

  .tool-preview {
    font-size: 11px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tool-right {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .state-label {
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .meta-pill {
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
  }

  .meta-pill.diag-err {
    border-color: rgba(248, 113, 113, 0.35);
    background: var(--status-err-bg);
    color: var(--status-err);
  }

  .meta-pill.diag-warn {
    border-color: rgba(251, 191, 36, 0.35);
    background: var(--status-warn-bg);
    color: var(--status-warn);
  }

  .meta-pill.diag-ok {
    color: var(--status-ok);
  }

  .chevron {
    font-size: 10px;
    color: var(--text-muted);
    transition: transform 110ms ease;
  }

  .chevron.open {
    transform: rotate(90deg);
  }

  .tool-detail {
    border-top: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    user-select: text;
  }

  .detail-meta {
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .detail-label {
    font-size: 10.5px;
    color: var(--text-muted);
    margin-bottom: 4px;
  }

  .detail-code {
    margin: 0;
    padding: 8px 10px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 6px;
    font-size: 11.5px;
    line-height: 1.5;
    color: var(--text-secondary);
    max-height: 220px;
    overflow: auto;
    white-space: pre-wrap;
    word-break: break-word;
  }

  .blob-chip {
    align-self: flex-start;
    font-size: 10.5px;
    padding: 2px 7px;
    border-radius: 5px;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-muted);
  }

  @keyframes pulse {
    0%,
    100% {
      opacity: 1;
    }
    50% {
      opacity: 0.3;
    }
  }
</style>
