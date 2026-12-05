<script lang="ts">
  import "@xterm/xterm/css/xterm.css";
  import { FitAddon } from "@xterm/addon-fit";
  import { WebLinksAddon } from "@xterm/addon-web-links";
  import { WebglAddon } from "@xterm/addon-webgl";
  import { Terminal } from "@xterm/xterm";
  import { onDestroy, onMount } from "svelte";
  import {
    base64ToBytes,
    bytesToBase64,
    fetchTerminalHistory,
    resizeTerminal,
    utf8ToBase64,
    writeTerminal,
  } from "../lib/ipc";
  import { store } from "../lib/store.svelte";
  import type { IsolationLevel } from "../lib/types";

  interface Props {
    terminalId: string;
  }

  let { terminalId }: Props = $props();

  let containerEl: HTMLDivElement | undefined = $state();
  let railOpen = $state(true);
  let termInstance: Terminal | null = null;
  let fitAddon: FitAddon | null = null;
  let webglAddon: WebglAddon | null = null;
  let resizeObserver: ResizeObserver | null = null;
  let fitTimer: ReturnType<typeof setTimeout> | null = null;
  let unsubOutput: (() => void) | null = null;
  let disposed = false;
  let lastCols = 0;
  let lastRows = 0;

  let session = $derived(store.terminals.find((t) => t.id === terminalId) ?? null);

  function formatIsolation(level: IsolationLevel | undefined): string {
    switch (level) {
      case "job_object":
        return "Job Object";
      case "process_group":
        return "Process Group";
      case "sandboxed":
        return "Sandboxed";
      case "unsandboxed":
        return "Unsandboxed";
      default:
        return "Isolated";
    }
  }

  function shortShell(shell: string): string {
    const parts = shell.replace(/\\/g, "/").split("/");
    return parts[parts.length - 1] || shell;
  }

  function shortCwd(cwd: string): string {
    const parts = cwd.replace(/\\/g, "/").replace(/\/+$/, "").split("/");
    if (parts.length <= 2) return cwd;
    return `…/${parts.slice(-2).join("/")}`;
  }

  function scheduleFit(): void {
    if (fitTimer) {
      clearTimeout(fitTimer);
    }
    fitTimer = setTimeout(() => {
      fitTimer = null;
      runFit();
    }, 40);
  }

  function runFit(): void {
    if (disposed || !fitAddon || !termInstance || !containerEl) return;
    if (containerEl.clientWidth <= 0 || containerEl.clientHeight <= 0) return;
    try {
      fitAddon.fit();
      const cols = termInstance.cols;
      const rows = termInstance.rows;
      if (cols > 0 && rows > 0 && (cols !== lastCols || rows !== lastRows)) {
        lastCols = cols;
        lastRows = rows;
        void resizeTerminal(terminalId, cols, rows).catch(() => {});
      }
    } catch {
      // Ignore layout transitions while unmounted or hidden
    }
  }

  function handleClear(): void {
    termInstance?.clear();
    termInstance?.focus();
  }

  function toggleRail(): void {
    railOpen = !railOpen;
    scheduleFit();
  }

  onMount(() => {
    if (!containerEl) return;

    const term = new Terminal({
      cursorStyle: "bar",
      cursorBlink: true,
      fontFamily: '"JetBrains Mono", "Cascadia Code", "Fira Code", Consolas, monospace',
      fontSize: 13,
      lineHeight: 1.35,
      scrollback: 5000,
      allowProposedApi: true,
      theme: {
        background: "#000000",
        foreground: "#e4e4e7",
        cursor: "#ffffff",
        cursorAccent: "#000000",
        selectionBackground: "rgba(255, 255, 255, 0.2)",
        selectionForeground: "#ffffff",
        black: "#09090b",
        red: "#f87171",
        green: "#4ade80",
        yellow: "#fbbf24",
        blue: "#93c5fd",
        magenta: "#c4b5fd",
        cyan: "#67e8f9",
        white: "#e4e4e7",
        brightBlack: "#52525b",
        brightRed: "#fca5a5",
        brightGreen: "#86efac",
        brightYellow: "#fcd34d",
        brightBlue: "#bfdbfe",
        brightMagenta: "#ddd6fe",
        brightCyan: "#a5f3fc",
        brightWhite: "#ffffff",
      },
    });

    const fit = new FitAddon();
    const links = new WebLinksAddon();
    term.loadAddon(fit);
    term.loadAddon(links);
    term.open(containerEl);

    try {
      const webgl = new WebglAddon();
      webgl.onContextLoss(() => {
        webgl.dispose();
        if (webglAddon === webgl) {
          webglAddon = null;
        }
      });
      term.loadAddon(webgl);
      webglAddon = webgl;
    } catch {
      // Fallback gracefully to the default canvas/DOM renderer if WebGL2 is unavailable
    }

    termInstance = term;
    fitAddon = fit;

    term.attachCustomKeyEventHandler((e: KeyboardEvent) => {
      if (e.type !== "keydown") return true;
      const mod = e.ctrlKey || e.metaKey;
      const key = e.key.toLowerCase();

      // Let global App.svelte handle Ctrl+` to toggle/focus Terminal
      if (mod && (e.key === "`" || e.code === "Backquote")) {
        return false;
      }

      // Ctrl+Shift+C: copy selection
      if (mod && e.shiftKey && key === "c") {
        e.preventDefault();
        if (term.hasSelection()) {
          void navigator.clipboard?.writeText(term.getSelection()).catch(() => {});
        }
        return false;
      }

      // Ctrl+Shift+V: paste from clipboard
      if (mod && e.shiftKey && key === "v") {
        e.preventDefault();
        void navigator.clipboard
          ?.readText()
          .then((txt) => {
            if (txt && !disposed) {
              term.paste(txt);
            }
          })
          .catch(() => {});
        return false;
      }

      // Ctrl+C without Shift/Alt: copy when text is selected, otherwise pass SIGINT (\x03) to PTY
      if (mod && !e.shiftKey && !e.altKey && key === "c") {
        if (term.hasSelection()) {
          e.preventDefault();
          void navigator.clipboard?.writeText(term.getSelection()).catch(() => {});
          term.clearSelection();
          return false;
        }
        return true;
      }

      return true;
    });

    term.onData((data) => {
      if (disposed) return;
      void writeTerminal(terminalId, utf8ToBase64(data)).catch(() => {});
    });

    term.onBinary((data) => {
      if (disposed) return;
      const bytes = new Uint8Array(data.length);
      for (let i = 0; i < data.length; i += 1) {
        bytes[i] = data.charCodeAt(i) & 0xff;
      }
      void writeTerminal(terminalId, bytesToBase64(bytes)).catch(() => {});
    });

    let hydrated = false;
    const pendingChunks: Uint8Array[] = [];
    unsubOutput = store.subscribeTerminalOutput(terminalId, (bytes) => {
      if (disposed) return;
      if (!hydrated) {
        pendingChunks.push(bytes);
      } else {
        term.write(bytes);
      }
    });

    void fetchTerminalHistory(terminalId)
      .then((b64) => {
        if (disposed) return;
        const historyBytes = base64ToBytes(b64);
        if (historyBytes.length > 0) {
          term.write(historyBytes);
        }
        hydrated = true;
        for (const chunk of pendingChunks) {
          term.write(chunk);
        }
        pendingChunks.length = 0;
      })
      .catch(() => {
        hydrated = true;
        for (const chunk of pendingChunks) {
          term.write(chunk);
        }
        pendingChunks.length = 0;
      });

    resizeObserver = new ResizeObserver(() => {
      scheduleFit();
    });
    resizeObserver.observe(containerEl);

    requestAnimationFrame(() => {
      runFit();
      term.focus();
    });
  });

  onDestroy(() => {
    disposed = true;
    if (fitTimer) {
      clearTimeout(fitTimer);
      fitTimer = null;
    }
    if (resizeObserver) {
      resizeObserver.disconnect();
      resizeObserver = null;
    }
    if (unsubOutput) {
      unsubOutput();
      unsubOutput = null;
    }
    if (webglAddon) {
      try {
        webglAddon.dispose();
      } catch {
        // Ignore
      }
      webglAddon = null;
    }
    if (termInstance) {
      termInstance.dispose();
      termInstance = null;
    }
    fitAddon = null;
  });
</script>

<div class="terminal-shell">
  <div class="term-toolbar">
    <div class="term-meta">
      <span
        class="status-dot"
        class:running={session?.running ?? true}
        class:exited={session ? !session.running : false}
      ></span>
      <span class="shell-name mono">{session ? shortShell(session.shell) : "shell"}</span>
      {#if session?.cwd}
        <span class="cwd-chip mono" title={session.cwd}>{shortCwd(session.cwd)}</span>
      {/if}
      <span class="iso-pill mono" title="Active OS process isolation">
        {formatIsolation(session?.isolation ?? store.defaultIsolation ?? undefined)}
      </span>
      {#if session && !session.running}
        <span class="exit-pill mono">
          exited{session.exit_code !== null && session.exit_code !== undefined
            ? ` (${session.exit_code})`
            : ""}
        </span>
      {/if}
    </div>

    <div class="term-actions">
      <button
        type="button"
        class="tool-btn"
        title="Open new Terminal tab"
        onclick={() => void store.openTerminalTab({ forceNew: true })}
      >
        + New
      </button>
      <button type="button" class="tool-btn" title="Clear terminal buffer" onclick={handleClear}>
        Clear
      </button>
      <button
        type="button"
        class="tool-btn"
        class:active={railOpen}
        title={railOpen ? "Hide terminals & tasks rail" : "Show terminals & tasks rail"}
        onclick={toggleRail}
      >
        Rail
      </button>
    </div>
  </div>

  <div class="term-split">
    <!-- svelte-ignore a11y_click_events_have_key_events -->
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="terminal-surface"
      bind:this={containerEl}
      onclick={() => termInstance?.focus()}
    ></div>

    {#if railOpen}
      <aside class="term-rail" aria-label="Terminals and background tasks">
        <div class="rail-section">
          <div class="rail-head">
            <span class="rail-title">Terminals</span>
            <button
              type="button"
              class="rail-add mono"
              title="New Terminal"
              onclick={() => void store.openTerminalTab({ forceNew: true })}
            >
              + New
            </button>
          </div>

          <div class="rail-list">
            {#if store.terminals.length === 0}
              <div class="rail-empty">No active terminals.</div>
            {:else}
              {#each store.terminals as t (t.id)}
                <div class="rail-item" class:active={t.id === terminalId}>
                  <button
                    type="button"
                    class="rail-item-btn"
                    title={`${t.shell} — ${t.cwd}`}
                    onclick={() => store.selectOrOpenTerminalById(t.id)}
                  >
                    <span
                      class="rail-dot"
                      class:running={t.running}
                      class:exited={!t.running}
                    ></span>
                    <span class="rail-name mono">{shortShell(t.shell)}</span>
                    {#if !t.running}
                      <span class="rail-exit mono">
                        {t.exit_code !== null && t.exit_code !== undefined ? t.exit_code : "exit"}
                      </span>
                    {/if}
                  </button>
                  <button
                    type="button"
                    class="rail-kill"
                    title="Kill terminal"
                    aria-label={`Kill ${shortShell(t.shell)}`}
                    onclick={() => void store.killTerminal(t.id)}
                  >
                    ×
                  </button>
                </div>
              {/each}
            {/if}
          </div>
        </div>

        <div class="rail-divider"></div>

        <div class="rail-section tasks-section">
          <div class="rail-head">
            <span class="rail-title">Background Tasks</span>
            <span class="rail-count mono">{store.backgroundTasks.length}</span>
          </div>

          <div class="rail-list">
            {#if store.backgroundTasks.length === 0}
              <div class="rail-empty">No active background tasks.</div>
            {:else}
              {#each store.backgroundTasks as task (task.id)}
                <div class="task-card">
                  <div class="task-row-top">
                    <span
                      class="task-dot"
                      class:running={task.status === "running"}
                      class:ok={task.status === "ok"}
                      class:err={task.status === "error"}
                    ></span>
                    <span class="task-title mono" title={task.title}>{task.title}</span>
                    {#if task.cancellableId}
                      <button
                        type="button"
                        class="task-cancel mono"
                        onclick={() => void store.cancelDownload(task.cancellableId ?? "")}
                      >
                        ×
                      </button>
                    {/if}
                  </div>
                  {#if task.detail}
                    <div class="task-detail" title={task.detail}>{task.detail}</div>
                  {/if}
                </div>
              {/each}
            {/if}
          </div>
        </div>
      </aside>
    {/if}
  </div>
</div>

<style>
  .terminal-shell {
    flex: 1;
    min-height: 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-canvas);
  }

  .term-toolbar {
    height: 34px;
    padding: 0 10px;
    background: var(--bg-context-bar);
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-shrink: 0;
  }

  .term-meta {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
    overflow: hidden;
  }

  .status-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    flex-shrink: 0;
  }

  .status-dot.running {
    background: var(--status-ok);
  }

  .status-dot.exited {
    background: var(--text-muted);
  }

  .shell-name {
    font-size: 11.5px;
    font-weight: 600;
    color: var(--text-primary);
    flex-shrink: 0;
  }

  .cwd-chip {
    font-size: 11px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .iso-pill,
  .exit-pill {
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .exit-pill {
    color: var(--status-warn);
  }

  .term-actions {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }

  .tool-btn {
    height: 22px;
    padding: 0 8px;
    border-radius: 5px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11px;
    transition: background-color 110ms ease, color 110ms ease, border-color 110ms ease;
  }

  .tool-btn:hover,
  .tool-btn.active {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .term-split {
    flex: 1;
    min-height: 0;
    min-width: 0;
    display: flex;
  }

  .terminal-surface {
    flex: 1;
    min-width: 0;
    min-height: 0;
    background: #000000;
    padding: 8px 6px 6px 10px;
    overflow: hidden;
  }

  .terminal-surface :global(.xterm) {
    height: 100%;
    width: 100%;
  }

  .terminal-surface :global(.xterm-viewport) {
    background-color: #000000 !important;
  }

  .term-rail {
    width: 210px;
    flex-shrink: 0;
    background: var(--bg-chrome);
    border-left: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    min-height: 0;
  }

  .rail-section {
    padding: 10px 8px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-height: 0;
  }

  .tasks-section {
    flex: 1;
    min-height: 0;
  }

  .rail-divider {
    height: 1px;
    background: var(--border-subtle);
    flex-shrink: 0;
  }

  .rail-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 4px;
  }

  .rail-title {
    font-size: 10.5px;
    font-weight: 600;
    letter-spacing: 0.03em;
    color: var(--text-muted);
    text-transform: uppercase;
  }

  .rail-count {
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .rail-add {
    height: 20px;
    padding: 0 7px;
    border-radius: 5px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 10.5px;
  }

  .rail-add:hover {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .rail-list {
    display: flex;
    flex-direction: column;
    gap: 3px;
    overflow-y: auto;
    min-height: 0;
  }

  .rail-empty {
    padding: 8px 6px;
    font-size: 11px;
    color: var(--text-muted);
  }

  .rail-item {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 2px 4px;
    border-radius: 6px;
    border: 1px solid transparent;
    transition: background-color 110ms ease, border-color 110ms ease;
  }

  .rail-item:hover {
    background: var(--bg-hover);
  }

  .rail-item.active {
    background: var(--bg-surface);
    border-color: var(--border-subtle);
  }

  .rail-item-btn {
    flex: 1;
    min-width: 0;
    border: none;
    background: transparent;
    padding: 4px;
    display: flex;
    align-items: center;
    gap: 6px;
    text-align: left;
    color: var(--text-secondary);
  }

  .rail-item.active .rail-item-btn {
    color: var(--text-primary);
  }

  .rail-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    flex-shrink: 0;
  }

  .rail-dot.running {
    background: var(--status-ok);
  }

  .rail-dot.exited {
    background: var(--text-muted);
  }

  .rail-name {
    flex: 1;
    min-width: 0;
    font-size: 11.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .rail-exit {
    font-size: 10px;
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .rail-kill {
    width: 18px;
    height: 18px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-muted);
    font-size: 13px;
    line-height: 1;
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }

  .rail-kill:hover {
    background: var(--bg-elevated);
    color: var(--status-err);
  }

  .task-card {
    padding: 6px 7px;
    border-radius: 6px;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .task-row-top {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }

  .task-dot {
    width: 5px;
    height: 5px;
    border-radius: 50%;
    flex-shrink: 0;
  }

  .task-dot.running {
    background: var(--text-primary);
  }

  .task-dot.ok {
    background: var(--status-ok);
  }

  .task-dot.err {
    background: var(--status-err);
  }

  .task-title {
    flex: 1;
    min-width: 0;
    font-size: 11px;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .task-cancel {
    border: none;
    background: transparent;
    color: var(--text-muted);
    font-size: 12px;
    line-height: 1;
    padding: 0 3px;
  }

  .task-cancel:hover {
    color: var(--text-primary);
  }

  .task-detail {
    font-size: 10.5px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    padding-left: 11px;
  }
</style>
