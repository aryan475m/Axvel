<script lang="ts">
  import { onMount } from "svelte";
  import { store } from "../lib/store.svelte";
  import type { WorkspaceSummaryDto } from "../lib/types";

  interface PaletteItem {
    id: string;
    label: string;
    group: string;
    hint?: string;
    sublabel?: string;
    workspace?: WorkspaceSummaryDto;
    run: () => void;
  }

  let query = $state("");
  let selectedIdx = $state(0);
  let inputEl: HTMLInputElement | undefined = $state();

  onMount(() => {
    void store.refreshWorkspaces();
    inputEl?.focus();
  });

  function close(): void {
    store.commandPaletteOpen = false;
  }

  let items = $derived.by<PaletteItem[]>(() => {
    const workspaceItems: PaletteItem[] = store.registeredWorkspaces.map((ws) => {
      const parts: string[] = [];
      if (ws.pinned) parts.push("★");
      if (ws.is_worktree) parts.push("WT");
      if (ws.branch) parts.push(ws.branch);
      if (ws.dirty_count > 0) parts.push(`${ws.dirty_count}M`);
      if (ws.active) parts.push("ACTIVE");
      return {
        id: `ws-${ws.id}`,
        label: ws.name,
        sublabel: ws.root_path,
        group: ws.is_worktree ? "Worktree" : "Workspace",
        hint: parts.join(" · ") || undefined,
        workspace: ws,
        run: () => void store.switchToWorkspace({ workspaceId: ws.id }),
      };
    });

    const base: PaletteItem[] = [
      {
        id: "open-folder",
        label: "+ Open Folder…",
        group: "Actions",
        run: () => void store.browseWorkspace(),
      },
      {
        id: "workspace-switcher",
        label: "Open Workspace Switcher…",
        group: "Actions",
        run: () => store.openWorkspaceSwitcher(),
      },
      {
        id: "new-session",
        label: "New Session",
        group: "Actions",
        hint: "Ctrl+N",
        run: () => store.startNewSession(),
      },
      {
        id: "toggle-sidebar",
        label: store.sidebarOpen ? "Hide Sidebar" : "Show Sidebar",
        group: "Actions",
        hint: "Ctrl+B",
        run: () => store.toggleSidebar(),
      },
      {
        id: "open-file",
        label: "Open File in Workbench…",
        group: "Actions",
        hint: "Ctrl+P",
        run: () => store.openQuickOpen(),
      },
      {
        id: "toggle-workbench",
        label: store.workbenchOpen ? "Hide Workbench Pane" : "Show Workbench Pane",
        group: "Actions",
        hint: "Ctrl+I",
        run: () => store.toggleWorkbench(),
      },
      {
        id: "toggle-terminal",
        label: "Toggle / Focus Terminal",
        group: "Actions",
        hint: "Ctrl+`",
        run: () => void store.focusOrCreateTerminalTab(),
      },
      {
        id: "new-terminal",
        label: "Open New Terminal Tab",
        group: "Actions",
        run: () => void store.openTerminalTab({ forceNew: true }),
      },
      {
        id: "side-question",
        label: "Ask Isolated Side Question",
        group: "Actions",
        run: () => store.openSideQuestion(true),
      },
      {
        id: "mode-auto",
        label: "Switch to Auto Mode",
        group: "Actions",
        run: () => void store.setMode("auto"),
      },
      {
        id: "mode-plan",
        label: "Switch to Plan Mode",
        group: "Actions",
        run: () => void store.setMode("plan"),
      },
      {
        id: "diff-review",
        label: "Open Diff Review",
        group: "Navigation",
        run: () => store.openDiffReview(),
      },
      {
        id: "browser-preview",
        label: "Open Browser Preview",
        group: "Navigation",
        run: () => store.openBrowserTab(),
      },
      {
        id: "checkpoints",
        label: "Open Checkpoints Timeline",
        group: "Navigation",
        run: () => store.openCheckpoints(),
      },
      {
        id: "hardware-runtime",
        label: "Open Hardware & Telemetry",
        group: "Navigation",
        run: () => store.openHardwareTab(),
      },
      {
        id: "models-runtime",
        label: "Open Models & Runtime",
        group: "Navigation",
        run: () => store.openModelsRuntime(),
      },
      {
        id: "skills-mcp",
        label: "Open Skills & MCP",
        group: "Navigation",
        run: () => store.openSkillsMcp(),
      },
      {
        id: "browse-ws",
        label: "Switch Workspace Folder…",
        group: "Navigation",
        run: () => void store.browseWorkspace(),
      },
      {
        id: "settings",
        label: "Open Settings",
        group: "Navigation",
        hint: "Ctrl+,",
        run: () => store.openSettings("general"),
      },
    ];

    const sessionItems: PaletteItem[] = store.workspaceSessions.map((s) => ({
      id: `sess-${s.id}`,
      label: s.title,
      group: "Sessions",
      hint: s.mode.toUpperCase(),
      run: () => store.selectSession(s.id),
    }));

    const all = [...workspaceItems, ...base, ...sessionItems];
    const q = query.trim().toLowerCase();
    if (!q) return all;
    return all.filter(
      (i) =>
        i.label.toLowerCase().includes(q) ||
        i.group.toLowerCase().includes(q) ||
        (i.hint && i.hint.toLowerCase().includes(q)) ||
        (i.sublabel && i.sublabel.toLowerCase().includes(q)),
    );
  });

  $effect(() => {
    const len = items.length;
    if (selectedIdx >= len) {
      selectedIdx = Math.max(0, len - 1);
    }
  });

  function runItem(item: PaletteItem): void {
    close();
    item.run();
  }

  function handleKeydown(e: KeyboardEvent): void {
    if (e.key === "Escape") {
      e.preventDefault();
      close();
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
      if (target) runItem(target);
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
<div class="palette-backdrop" onclick={handleBackdropClick}>
  <div class="palette" role="dialog" aria-modal="true" aria-label="Command Palette">
    <div class="palette-input-row">
      <input
        bind:this={inputEl}
        type="text"
        bind:value={query}
        placeholder="Type a command or jump to session…"
        onkeydown={handleKeydown}
      />
      <kbd class="mono">ESC</kbd>
    </div>

    <div class="palette-list">
      {#if items.length === 0}
        <div class="empty">No matching commands or sessions.</div>
      {:else}
        {#each items as item, idx (item.id)}
          <div
            class="palette-row-wrap"
            class:selected={idx === selectedIdx}
            onmouseenter={() => (selectedIdx = idx)}
          >
            <button
              type="button"
              class="palette-row"
              onclick={() => runItem(item)}
            >
              <span class="row-group mono">{item.group}</span>
              <span class="row-label" title={item.sublabel ?? item.label}>{item.label}</span>
              {#if item.hint}
                <span class="row-hint mono">{item.hint}</span>
              {/if}
            </button>
            {#if item.workspace}
              {@const ws = item.workspace}
              <div class="row-ws-actions">
                <button
                  type="button"
                  class="row-ws-btn"
                  class:pinned={ws.pinned}
                  title={ws.pinned ? "Unpin workspace" : "Pin workspace"}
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
                    class="row-ws-btn del"
                    title="Remove from recents"
                    onclick={(e) => {
                      e.stopPropagation();
                      void store.removeRecentWorkspace(ws);
                    }}
                  >
                    ×
                  </button>
                {/if}
              </div>
            {/if}
          </div>
        {/each}
      {/if}
    </div>
  </div>
</div>

<style>
  .palette-backdrop {
    position: fixed;
    inset: 0;
    z-index: 70;
    background: rgba(0, 0, 0, 0.65);
    backdrop-filter: blur(6px);
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding-top: 13vh;
  }

  .palette {
    width: min(560px, calc(100vw - 32px));
    background: var(--bg-surface);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    overflow: hidden;
    box-shadow: 0 20px 56px rgba(0, 0, 0, 0.7);
  }

  .palette-input-row {
    height: 46px;
    padding: 0 14px;
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    gap: 10px;
  }

  .palette-input-row input {
    flex: 1;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 13.5px;
    outline: none;
  }

  .palette-input-row input::placeholder {
    color: var(--text-muted);
  }

  .palette-input-row kbd {
    font-size: 10px;
    padding: 2px 6px;
    border-radius: 4px;
    border: 1px solid var(--border-subtle);
    color: var(--text-muted);
  }

  .palette-list {
    max-height: 340px;
    overflow-y: auto;
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .empty {
    padding: 18px 12px;
    font-size: 12.5px;
    color: var(--text-muted);
    text-align: center;
  }

  .palette-row-wrap {
    border-radius: var(--radius-sm);
    display: flex;
    align-items: center;
    gap: 4px;
    padding-right: 4px;
  }

  .palette-row-wrap.selected {
    background: var(--bg-hover);
  }

  .palette-row {
    flex: 1;
    min-width: 0;
    height: 34px;
    padding: 0 10px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    display: flex;
    align-items: center;
    gap: 10px;
    text-align: left;
  }

  .row-ws-actions {
    display: flex;
    align-items: center;
    gap: 2px;
    flex-shrink: 0;
  }

  .row-ws-btn {
    width: 22px;
    height: 22px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-muted);
    font-size: 12px;
    display: grid;
    place-items: center;
  }

  .row-ws-btn:hover {
    background: var(--bg-elevated);
    color: var(--text-primary);
  }

  .row-ws-btn.pinned {
    color: var(--text-primary);
  }

  .row-ws-btn.del:hover {
    color: var(--status-err);
  }

  .row-group {
    width: 72px;
    flex-shrink: 0;
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .row-label {
    flex: 1;
    min-width: 0;
    font-size: 12.5px;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .row-hint {
    font-size: 10.5px;
    color: var(--text-muted);
    flex-shrink: 0;
  }
</style>
