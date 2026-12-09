<script lang="ts">
  import { tick } from "svelte";
  import { formatCompactTokens, formatExactTokens } from "../lib/format";
  import { store } from "../lib/store.svelte";
  import type { AutonomyLevel } from "../lib/types";
  import ModelSearchSelect from "./ModelSearchSelect.svelte";

  let draft = $state("");
  let textareaEl: HTMLTextAreaElement | undefined = $state();

  let openMenu = $state<"branch" | "model" | "usage" | null>(null);
  let newWtBranch = $state("");
  let newWtBaseRef = $state("");
  let newWtSwitch = $state(true);
  let newWtFormOpen = $state(false);
  let wtBusy = $state(false);
  let wtError = $state<string | null>(null);
  let confirmForceWtPath = $state<string | null>(null);
  let confirmDeleteBranch = $state(false);

  /* Slash-skill & @-MCP/file autocomplete state */
  type AutocompleteItem =
    | {
        kind: "skill";
        key: string;
        slug: string;
        name: string;
        description: string;
        tags: string[];
      }
    | {
        kind: "mcp";
        key: string;
        name: string;
        transport: string;
        toolCount: number;
        connected: boolean;
      }
    | {
        kind: "file";
        key: string;
        path: string;
      };

  let selectedSkills = $state<string[]>([]);
  let selectedMcpServers = $state<string[]>([]);
  let acMode = $state<"skill" | "mention" | null>(null);
  let acQuery = $state("");
  let acRange = $state<{ start: number; end: number } | null>(null);
  let acIndex = $state(0);

  let acItems = $derived.by((): AutocompleteItem[] => {
    if (acMode === "skill") {
      const q = acQuery.trim().toLowerCase();
      const enabled = store.skills.filter((s) => s.enabled);
      const matched = enabled
        .filter((s) => {
          if (!q) return true;
          return (
            s.id.toLowerCase().includes(q) ||
            s.name.toLowerCase().includes(q) ||
            s.description.toLowerCase().includes(q) ||
            s.triggers.some((t) => t.toLowerCase().includes(q))
          );
        })
        .sort((a, b) => {
          const aPref = q && a.id.toLowerCase().startsWith(q) ? 0 : 1;
          const bPref = q && b.id.toLowerCase().startsWith(q) ? 0 : 1;
          return aPref - bPref || a.id.localeCompare(b.id);
        });
      return matched.slice(0, 12).map((s) => ({
        kind: "skill",
        key: `skill:${s.scope}:${s.id}`,
        slug: s.id,
        name: s.name,
        description: s.description,
        tags: s.triggers,
      }));
    }

    if (acMode === "mention") {
      const rawQ = acQuery.trim().toLowerCase();
      const mcpOnly = rawQ.startsWith("mcp:");
      const q = mcpOnly ? rawQ.slice(4) : rawQ;
      const items: AutocompleteItem[] = [];

      const servers = store.mcpServers
        .filter((m) => m.enabled && (!q || m.name.toLowerCase().includes(q)))
        .sort((a, b) => a.name.localeCompare(b.name));
      for (const srv of servers) {
        items.push({
          kind: "mcp",
          key: `mcp:${srv.name}`,
          name: srv.name,
          transport: srv.transport,
          toolCount: srv.tool_count,
          connected: srv.connected,
        });
      }

      if (!mcpOnly) {
        const files = store.workspaceFiles
          .filter((f) => !q || f.path.toLowerCase().includes(q))
          .slice(0, 10);
        for (const f of files) {
          items.push({
            kind: "file",
            key: `file:${f.path}`,
            path: f.path,
          });
        }
      }

      return items.slice(0, 14);
    }

    return [];
  });

  $effect(() => {
    const len = acItems.length;
    if (acIndex >= len) {
      acIndex = 0;
    }
  });

  function shortWorkspaceName(path: string): string {
    const clean = path.replace(/\\/g, "/").replace(/\/+$/, "");
    const parts = clean.split("/");
    return parts[parts.length - 1] || path || "Select workspace";
  }

  function basename(path: string): string {
    const clean = path.replace(/\\/g, "/").replace(/\/+$/, "");
    const parts = clean.split("/");
    return parts[parts.length - 1] || path;
  }

  function resizeTextarea(): void {
    if (!textareaEl) return;
    textareaEl.style.height = "auto";
    textareaEl.style.height = `${Math.min(textareaEl.scrollHeight, 180)}px`;
  }

  function closeAutocomplete(): void {
    acMode = null;
    acQuery = "";
    acRange = null;
    acIndex = 0;
  }

  function detectAutocomplete(): void {
    if (!textareaEl) {
      closeAutocomplete();
      return;
    }
    const caret = textareaEl.selectionStart ?? draft.length;
    if (textareaEl.selectionEnd !== caret) {
      closeAutocomplete();
      return;
    }
    const beforeCaret = draft.slice(0, caret);

    const skillMatch = /(^|\s)\/([a-zA-Z0-9_-]*)$/.exec(beforeCaret);
    if (skillMatch) {
      const start = caret - skillMatch[2].length - 1;
      acMode = "skill";
      acQuery = skillMatch[2];
      acRange = { start, end: caret };
      acIndex = 0;
      return;
    }

    const mentionMatch = /(^|\s)@([^\s]*)$/.exec(beforeCaret);
    if (mentionMatch) {
      const start = caret - mentionMatch[2].length - 1;
      acMode = "mention";
      acQuery = mentionMatch[2];
      acRange = { start, end: caret };
      acIndex = 0;
      if (
        !acQuery.toLowerCase().startsWith("mcp:") &&
        store.workspaceFiles.length === 0 &&
        store.activeWorkspace &&
        store.connection.connected &&
        !store.workspaceFilesLoading
      ) {
        void store.refreshWorkspaceFiles();
      }
      return;
    }

    closeAutocomplete();
  }

  function selectAutocompleteItem(item: AutocompleteItem): void {
    const range = acRange;
    if (item.kind === "skill") {
      if (!selectedSkills.includes(item.slug)) {
        selectedSkills = [...selectedSkills, item.slug];
      }
    } else if (item.kind === "mcp") {
      if (!selectedMcpServers.includes(item.name)) {
        selectedMcpServers = [...selectedMcpServers, item.name];
      }
    } else {
      store.attachFilePath(item.path);
    }

    if (range) {
      const before = draft.slice(0, range.start);
      const after = draft.slice(range.end);
      const spacer =
        before.length > 0 && !/\s$/.test(before) && after.length > 0 && !/^\s/.test(after)
          ? " "
          : "";
      draft = `${before}${spacer}${after}`;
      const nextCaret = before.length + spacer.length;
      void tick().then(() => {
        resizeTextarea();
        textareaEl?.focus();
        textareaEl?.setSelectionRange(nextCaret, nextCaret);
      });
    }
    closeAutocomplete();
  }

  function handleComposerInput(): void {
    resizeTextarea();
    detectAutocomplete();
  }

  function removeSelectedSkill(slug: string): void {
    selectedSkills = selectedSkills.filter((s) => s !== slug);
  }

  function removeSelectedMcp(name: string): void {
    selectedMcpServers = selectedMcpServers.filter((s) => s !== name);
  }

  function composeSubmittedText(): string {
    const trimmed = draft.trim();
    const tokens: string[] = [];
    for (const slug of selectedSkills) {
      const marker = `/${slug}`;
      if (!trimmed.split(/\s+/).includes(marker)) {
        tokens.push(marker);
      }
    }
    for (const srv of selectedMcpServers) {
      const marker = `@mcp:${srv}`;
      if (!trimmed.split(/\s+/).includes(marker) && !trimmed.split(/\s+/).includes(`@${srv}`)) {
        tokens.push(marker);
      }
    }
    if (tokens.length === 0) return trimmed;
    return trimmed ? `${tokens.join(" ")} ${trimmed}` : tokens.join(" ");
  }

  async function handleSubmit(): Promise<void> {
    const finalText = composeSubmittedText();
    if (
      (!finalText && store.attachedFiles.length === 0) ||
      store.connecting ||
      store.submittingTurn
    ) {
      return;
    }
    openMenu = null;
    closeAutocomplete();
    const sent = await store.sendMessage(finalText);
    if (sent) {
      draft = "";
      selectedSkills = [];
      selectedMcpServers = [];
      if (textareaEl) {
        textareaEl.style.height = "auto";
      }
    }
  }

  $effect(() => {
    if (openMenu !== null) {
      return store.registerBlockingOverlay();
    }
  });

  $effect(() => {
    if (store.composerFocusSeq > 0) {
      void tick().then(() => {
        textareaEl?.focus();
      });
    }
  });

  function handleKeydown(e: KeyboardEvent): void {
    if (acMode !== null) {
      if (e.key === "Escape") {
        e.preventDefault();
        closeAutocomplete();
        return;
      }
      if (acItems.length > 0) {
        if (e.key === "ArrowDown") {
          e.preventDefault();
          acIndex = (acIndex + 1) % acItems.length;
          return;
        }
        if (e.key === "ArrowUp") {
          e.preventDefault();
          acIndex = (acIndex - 1 + acItems.length) % acItems.length;
          return;
        }
        if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
          e.preventDefault();
          const chosen = acItems[acIndex] ?? acItems[0];
          if (chosen) {
            selectAutocompleteItem(chosen);
          }
          return;
        }
      }
    }

    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void handleSubmit();
    } else if (e.key === "Escape" && openMenu) {
      openMenu = null;
    }
  }

  function toggleMenu(name: "branch" | "model" | "usage"): void {
    openMenu = openMenu === name ? null : name;
    wtError = null;
    confirmForceWtPath = null;
    confirmDeleteBranch = false;
    if (openMenu === "branch") {
      void store.refreshWorktrees();
    } else if (openMenu === "usage") {
      void store.refreshUsageSummary();
    }
  }

  function isDirtyWorktreeError(message: string): boolean {
    const lower = message.toLowerCase();
    return (
      lower.includes("modified") ||
      lower.includes("untracked") ||
      lower.includes("--force") ||
      lower.includes("dirty") ||
      lower.includes("contains") ||
      lower.includes("not empty")
    );
  }

  async function handleCreateWorktree(): Promise<void> {
    const branch = newWtBranch.trim();
    if (!branch || wtBusy) return;
    wtBusy = true;
    wtError = null;
    confirmForceWtPath = null;
    try {
      const baseRef = newWtBaseRef.trim() || undefined;
      await store.createNewWorktree(branch, baseRef, newWtSwitch);
      newWtBranch = "";
      newWtBaseRef = "";
      newWtFormOpen = false;
      if (newWtSwitch) {
        openMenu = null;
      }
    } catch (err) {
      wtError = err instanceof Error ? err.message : String(err);
    } finally {
      wtBusy = false;
    }
  }

  async function handleSwitchWorktree(path: string, isActive: boolean): Promise<void> {
    if (wtBusy) return;
    if (isActive) {
      openMenu = null;
      return;
    }
    wtBusy = true;
    wtError = null;
    confirmForceWtPath = null;
    try {
      await store.switchToWorkspace({ path });
      openMenu = null;
    } catch (err) {
      wtError = err instanceof Error ? err.message : String(err);
    } finally {
      wtBusy = false;
    }
  }

  async function handleRemoveWorktree(path: string, dirty: boolean): Promise<void> {
    if (wtBusy) return;
    if (dirty) {
      confirmForceWtPath = path;
      confirmDeleteBranch = false;
      wtError = null;
      return;
    }
    wtBusy = true;
    wtError = null;
    confirmForceWtPath = null;
    try {
      await store.removeExistingWorktree(path, false, false);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (isDirtyWorktreeError(msg)) {
        confirmForceWtPath = path;
        confirmDeleteBranch = false;
      } else {
        wtError = msg;
      }
    } finally {
      wtBusy = false;
    }
  }

  async function handleForceRemoveWorktree(path: string): Promise<void> {
    if (wtBusy) return;
    wtBusy = true;
    wtError = null;
    try {
      await store.removeExistingWorktree(path, true, confirmDeleteBranch);
      confirmForceWtPath = null;
      confirmDeleteBranch = false;
    } catch (err) {
      wtError = err instanceof Error ? err.message : String(err);
    } finally {
      wtBusy = false;
    }
  }

  function handleWindowClick(e: MouseEvent): void {
    const target = e.target as HTMLElement | null;
    if (target && target.closest(".composer-wrapper")) return;
    openMenu = null;
    confirmForceWtPath = null;
    closeAutocomplete();
  }

  let daemonHostLabel = $derived.by(() => {
    const c = store.connection;
    if (c.target_kind === "remote") {
      const name = c.profile_name ?? "remote";
      if (c.connected) {
        return c.latency_ms != null ? `Remote · ${name} · ${c.latency_ms}ms` : `Remote · ${name}`;
      }
      if (c.connection_state === "reconnecting") {
        return `Remote · ${name} · reconnecting`;
      }
      if (c.connection_state === "auth_failed") {
        return `Remote · ${name} · auth failed`;
      }
      return `Remote · ${name} · offline`;
    }
    if (!c.connected) return store.connecting ? "Reconnecting…" : "Local · offline";
    if (c.mode === "embedded") return "Local · embedded";
    return "Local · axveld";
  });

  let daemonDotState = $derived.by(() => {
    const c = store.connection;
    if (c.connected) return "ok";
    if (c.connection_state === "reconnecting" || store.connecting) return "warn";
    return "err";
  });

  let contextLabel = $derived.by(() => {
    const u = store.activeContextUsage;
    if (u) {
      const used = u.prefix + u.compaction + u.tail;
      const pct = Math.round(u.cache_hit_ratio * 100);
      return `${used.toLocaleString()} / ${u.limit.toLocaleString()} · ${pct}% KV`;
    }
    const totals = store.activeSessionUsage?.totals;
    if (totals && totals.total_tokens > 0) {
      return `${formatCompactTokens(totals.total_tokens)} tok`;
    }
    return null;
  });

  let diffSummary = $derived(store.activeSessionDiff);
  let dirtyCount = $derived.by(() => {
    const gs = store.gitStatus;
    if (!gs || !gs.is_repo) return 0;
    return gs.staged_count + gs.modified_count + gs.untracked_count;
  });

  let canSend = $derived(
    !store.connecting &&
      !store.submittingTurn &&
      (draft.trim().length > 0 ||
        store.attachedFiles.length > 0 ||
        selectedSkills.length > 0 ||
        selectedMcpServers.length > 0),
  );
</script>

<svelte:window onclick={handleWindowClick} />

<div class="composer-dock">
  <div class="composer-wrapper">
    {#if diffSummary && diffSummary.files.length > 0}
      <div class="change-bar">
        <div class="change-left mono">
          <span class="change-files">
            {diffSummary.files.length} {diffSummary.files.length === 1 ? "file" : "files"} changed
          </span>
          <span class="add">+{diffSummary.total_added}</span>
          <span class="del">-{diffSummary.total_removed}</span>
        </div>
        <button
          type="button"
          class="review-btn"
          onclick={() => store.openDiffReview()}
        >
          Review
        </button>
      </div>
    {/if}

    <div class="context-bar">
      <div class="ctx-left">
        <button
          type="button"
          class="host-pill daemon-pill"
          class:disconnected={!store.connection.connected && daemonDotState === "err"}
          class:reconnecting={daemonDotState === "warn"}
          title="Switch Local / Remote Daemon connection"
          onclick={() => {
            openMenu = null;
            store.openDaemonModal();
          }}
        >
          <span
            class="host-dot"
            class:ok={daemonDotState === "ok"}
            class:warn={daemonDotState === "warn"}
            class:pulsing={daemonDotState === "warn"}
          ></span>
          <span>{daemonHostLabel}</span>
        </button>

        <span class="ctx-sep" aria-hidden="true">·</span>

        <div class="popover-anchor">
          <button
            type="button"
            class="ctx-btn"
            title={store.activeWorkspace ? `${store.activeWorkspace} — Switch workspace` : "Choose workspace folder"}
            onclick={() => {
              openMenu = null;
              store.openWorkspaceSwitcher();
            }}
          >
            <svg width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
              <path
                d="M2 4.2C2 3.54 2.54 3 3.2 3H6.4L7.7 4.4H12.8C13.46 4.4 14 4.94 14 5.6V11.8C14 12.46 13.46 13 12.8 13H3.2C2.54 13 2 12.46 2 11.8V4.2Z"
                stroke="currentColor"
                stroke-width="1.25"
              />
            </svg>
            <span class="mono">{shortWorkspaceName(store.activeWorkspace)}</span>
            <span class="chevron">▾</span>
          </button>
        </div>

        {#if store.gitBranch || store.gitStatus?.is_repo}
          <span class="ctx-sep" aria-hidden="true">·</span>

          <div class="popover-anchor">
            <button
              type="button"
              class="ctx-btn"
              title="Git branch & worktree isolation"
              onclick={() => toggleMenu("branch")}
            >
              <svg width="11" height="11" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <circle cx="4.5" cy="3.5" r="1.5" stroke="currentColor" stroke-width="1.3" />
                <circle cx="4.5" cy="12.5" r="1.5" stroke="currentColor" stroke-width="1.3" />
                <circle cx="11.5" cy="6" r="1.5" stroke="currentColor" stroke-width="1.3" />
                <path d="M4.5 5V11M4.5 10.5C4.5 8 11.5 9 11.5 7.5" stroke="currentColor" stroke-width="1.3" />
              </svg>
              <span class="mono">{store.gitBranch ?? "HEAD"}</span>
              {#if dirtyCount > 0}
                <span class="dirty-dot" title="{dirtyCount} uncommitted change(s)"></span>
              {/if}
              {#if store.gitStatus?.is_worktree}
                <span class="wt-chip mono">WT</span>
              {/if}
              <span class="chevron">▾</span>
            </button>

            {#if openMenu === "branch"}
              <div class="popover-menu top wide">
                <div class="pop-head">
                  <span>Git &amp; Worktrees</span>
                  {#if store.gitStatus?.dirty}
                    <span class="dirty-summary mono">
                      {store.gitStatus.staged_count}S · {store.gitStatus.modified_count}M · {store.gitStatus.untracked_count}U
                    </span>
                  {:else}
                    <span class="dirty-summary mono">clean</span>
                  {/if}
                </div>

                {#if wtError}
                  <div class="pop-err mono">{wtError}</div>
                {/if}

                <div class="wt-list">
                  {#each store.worktreeItems as wt (wt.path)}
                    <div class="wt-entry">
                      <div class="wt-row">
                        <button
                          type="button"
                          class="wt-attach mono"
                          class:active={wt.is_active}
                          disabled={wtBusy}
                          onclick={() => void handleSwitchWorktree(wt.path, wt.is_active)}
                          title={wt.path}
                        >
                          <span class="wt-left">
                            <span class="wt-dot" class:active={wt.is_active}></span>
                            <span class="wt-branch">
                              {wt.branch ?? wt.head_short ?? "detached"}
                            </span>
                          </span>
                          <span class="wt-meta">
                            {#if wt.dirty}
                              <span class="wt-dirty mono" title="{wt.dirty_count} uncommitted change(s)">
                                {wt.dirty_count}M
                              </span>
                            {/if}
                            <span class="wt-tag">
                              {wt.is_active ? "active" : wt.is_main ? "main" : "WT"}
                            </span>
                          </span>
                        </button>
                        {#if !wt.is_main}
                          <button
                            type="button"
                            class="wt-del"
                            title="Remove worktree"
                            aria-label="Remove worktree"
                            disabled={wtBusy}
                            onclick={() => void handleRemoveWorktree(wt.path, wt.dirty)}
                          >
                            ×
                          </button>
                        {/if}
                      </div>

                      {#if confirmForceWtPath === wt.path}
                        <div class="wt-force-box">
                          <span class="wt-force-msg">
                            {wt.dirty
                              ? "Uncommitted changes exist in this worktree. Force remove?"
                              : "Contains modified or untracked files. Force remove?"}
                          </span>
                          <label class="wt-check-row">
                            <input type="checkbox" bind:checked={confirmDeleteBranch} />
                            <span>Also delete branch</span>
                          </label>
                          <div class="wt-force-actions">
                            <button
                              type="button"
                              class="wt-cancel-btn"
                              disabled={wtBusy}
                              onclick={() => {
                                confirmForceWtPath = null;
                                confirmDeleteBranch = false;
                                wtError = null;
                              }}
                            >
                              Cancel
                            </button>
                            <button
                              type="button"
                              class="wt-force-btn"
                              disabled={wtBusy}
                              onclick={() => void handleForceRemoveWorktree(wt.path)}
                            >
                              {wtBusy ? "Removing…" : "Force Remove"}
                            </button>
                          </div>
                        </div>
                      {/if}
                    </div>
                  {/each}
                </div>

                <div class="pop-divider"></div>
                {#if !newWtFormOpen}
                  <button
                    type="button"
                    class="pop-item wt-new-trigger"
                    onclick={() => {
                      newWtFormOpen = true;
                      wtError = null;
                    }}
                  >
                    <span>+ New Worktree</span>
                  </button>
                {:else}
                  <div class="wt-create-col">
                    <div class="wt-create">
                      <input
                        type="text"
                        class="wt-input mono"
                        bind:value={newWtBranch}
                        placeholder="branch-name"
                        onkeydown={(e) => {
                          if (e.key === "Enter") {
                            e.preventDefault();
                            void handleCreateWorktree();
                          }
                        }}
                      />
                      <button
                        type="button"
                        class="wt-create-btn"
                        disabled={wtBusy || !newWtBranch.trim() || !store.connection.connected}
                        onclick={() => void handleCreateWorktree()}
                      >
                        {wtBusy ? "…" : "Create"}
                      </button>
                    </div>
                    <input
                      type="text"
                      class="wt-input mono wt-base-input"
                      bind:value={newWtBaseRef}
                      placeholder="Base ref (optional, e.g. main)"
                      onkeydown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          void handleCreateWorktree();
                        }
                      }}
                    />
                    <div class="wt-create-opts">
                      <label class="wt-check-row">
                        <input type="checkbox" bind:checked={newWtSwitch} />
                        <span>Switch now</span>
                      </label>
                      <button
                        type="button"
                        class="wt-cancel-link"
                        onclick={() => {
                          newWtFormOpen = false;
                          wtError = null;
                        }}
                      >
                        Cancel
                      </button>
                    </div>
                  </div>
                {/if}
              </div>
            {/if}
          </div>
        {/if}
      </div>

      {#if contextLabel}
        <div class="popover-anchor">
          <button
            type="button"
            class="kv-pill-btn mono"
            title="Inspect context window & session token usage"
            onclick={() => toggleMenu("usage")}
          >
            <span>{contextLabel}</span>
            <span class="chevron">▾</span>
          </button>

          {#if openMenu === "usage"}
            {@const ctx = store.activeContextUsage}
            {@const sessTotals = store.activeSessionUsage?.totals}
            {@const limit = ctx && ctx.limit > 0 ? ctx.limit : 1}
            {@const used = ctx ? ctx.prefix + ctx.compaction + ctx.tail : 0}
            {@const prefixPct = ctx ? Math.min(100, (ctx.prefix / limit) * 100) : 0}
            {@const compPct = ctx ? Math.min(100 - prefixPct, (ctx.compaction / limit) * 100) : 0}
            {@const tailPct = ctx ? Math.min(100 - prefixPct - compPct, (ctx.tail / limit) * 100) : 0}
            <div class="popover-menu top align-right usage-popover">
              <div class="pop-head">
                <span>Token Usage</span>
                <span class="dirty-summary mono">
                  {sessTotals ? `${sessTotals.turn_count} ${sessTotals.turn_count === 1 ? "turn" : "turns"}` : "active session"}
                </span>
              </div>

              {#if ctx}
                <div class="usage-ctx-block">
                  <div class="usage-ctx-row mono">
                    <span>Context window</span>
                    <span>{used.toLocaleString()} / {ctx.limit.toLocaleString()} · {Math.round(ctx.cache_hit_ratio * 100)}% KV</span>
                  </div>
                  <div class="usage-bar-track" aria-label="Context window fill">
                    <div class="usage-seg prefix" style={`width: ${prefixPct}%`} title={`Prefix: ${ctx.prefix.toLocaleString()} tokens`}></div>
                    <div class="usage-seg compaction" style={`width: ${compPct}%`} title={`Compaction: ${ctx.compaction.toLocaleString()} tokens`}></div>
                    <div class="usage-seg tail" style={`width: ${tailPct}%`} title={`Tail: ${ctx.tail.toLocaleString()} tokens`}></div>
                  </div>
                  <div class="usage-ctx-legend mono">
                    <span>Prefix {formatCompactTokens(ctx.prefix)}</span>
                    <span>Compaction {formatCompactTokens(ctx.compaction)}</span>
                    <span>Tail {formatCompactTokens(ctx.tail)}</span>
                  </div>
                </div>
              {/if}

              <div class="usage-stat-grid">
                <div class="usage-stat" title={`${formatExactTokens(sessTotals?.input_tokens ?? 0)} input tokens`}>
                  <span class="usage-stat-k">Input</span>
                  <span class="usage-stat-v mono">{formatCompactTokens(sessTotals?.input_tokens ?? 0)}</span>
                </div>
                <div class="usage-stat" title={`${formatExactTokens(sessTotals?.output_tokens ?? 0)} output tokens`}>
                  <span class="usage-stat-k">Output</span>
                  <span class="usage-stat-v mono">{formatCompactTokens(sessTotals?.output_tokens ?? 0)}</span>
                </div>
                <div class="usage-stat" title={`${formatExactTokens(sessTotals?.cached_tokens ?? 0)} cached tokens`}>
                  <span class="usage-stat-k">Cached</span>
                  <span class="usage-stat-v mono">
                    {formatCompactTokens(sessTotals?.cached_tokens ?? 0)}
                    {#if sessTotals && sessTotals.input_tokens > 0}
                      <span class="usage-stat-sub">({Math.round(sessTotals.cache_hit_pct)}%)</span>
                    {/if}
                  </span>
                </div>
                <div class="usage-stat" title={`${formatExactTokens(sessTotals?.total_tokens ?? 0)} total tokens`}>
                  <span class="usage-stat-k">Total</span>
                  <span class="usage-stat-v mono">{formatCompactTokens(sessTotals?.total_tokens ?? 0)}</span>
                </div>
              </div>

              <div class="pop-divider"></div>
              <button
                type="button"
                class="pop-item usage-all-btn"
                onclick={() => {
                  openMenu = null;
                  store.openSettings("usage");
                }}
              >
                <span class="pop-label">View All Usage →</span>
              </button>
            </div>
          {/if}
        </div>
      {/if}
    </div>

    <div class="input-card">
      {#if acMode !== null}
        <div
          class="autocomplete-popover"
          role="listbox"
          aria-label={acMode === "skill" ? "Skill suggestions" : "MCP and file mentions"}
        >
          <div class="ac-head mono">
            <span>
              {acMode === "skill"
                ? "Skills (/slug)"
                : acQuery.toLowerCase().startsWith("mcp:")
                  ? "MCP Servers (@mcp:)"
                  : "MCP Servers & Files (@)"}
            </span>
            <span class="ac-hint">↑↓ navigate · Enter/Tab select · Esc</span>
          </div>

          {#if acItems.length === 0}
            <div class="ac-empty">
              {acMode === "skill"
                ? "No enabled skills match."
                : "No matching MCP servers or workspace files."}
            </div>
          {:else}
            <div class="ac-list">
              {#each acItems as item, idx (item.key)}
                <button
                  type="button"
                  role="option"
                  aria-selected={idx === acIndex}
                  class="ac-item"
                  class:active={idx === acIndex}
                  onmouseenter={() => (acIndex = idx)}
                  onmousedown={(e) => {
                    e.preventDefault();
                    selectAutocompleteItem(item);
                  }}
                >
                  {#if item.kind === "skill"}
                    <div class="ac-item-main">
                      <span class="ac-slug mono">/{item.slug}</span>
                      <span class="ac-desc">{item.description}</span>
                    </div>
                    <span class="ac-badge mono">SKILL</span>
                  {:else if item.kind === "mcp"}
                    <div class="ac-item-main">
                      <span class="ac-slug mono">@mcp:{item.name}</span>
                      <span class="ac-desc">
                        {item.transport} · {item.toolCount} tool{item.toolCount === 1 ? "" : "s"}
                      </span>
                    </div>
                    <span class="ac-badge mono">MCP</span>
                  {:else}
                    <div class="ac-item-main">
                      <span class="ac-slug mono">{basename(item.path)}</span>
                      <span class="ac-desc mono">{item.path}</span>
                    </div>
                    <span class="ac-badge mono">FILE</span>
                  {/if}
                </button>
              {/each}
            </div>
          {/if}
        </div>
      {/if}

      {#if selectedSkills.length > 0 || selectedMcpServers.length > 0 || store.attachedFiles.length > 0}
        <div class="attachments-row">
          {#each selectedSkills as slug (slug)}
            <span class="attach-chip skill-pill mono" title={`Pre-load skill /${slug} for this turn`}>
              <span>/{slug}</span>
              <button
                type="button"
                class="attach-remove"
                aria-label={`Remove skill ${slug}`}
                onclick={() => removeSelectedSkill(slug)}
              >
                ×
              </button>
            </span>
          {/each}
          {#each selectedMcpServers as srv (srv)}
            <span class="attach-chip mcp-pill mono" title={`Pin MCP server ${srv} for this turn`}>
              <span>@mcp:{srv}</span>
              <button
                type="button"
                class="attach-remove"
                aria-label={`Remove MCP server ${srv}`}
                onclick={() => removeSelectedMcp(srv)}
              >
                ×
              </button>
            </span>
          {/each}
          {#each store.attachedFiles as file}
            <span class="attach-chip mono" title={file}>
              <span>{basename(file)}</span>
              <button
                type="button"
                class="attach-remove"
                aria-label="Remove attachment"
                onclick={() => store.removeAttachedFile(file)}
              >
                ×
              </button>
            </span>
          {/each}
        </div>
      {/if}

      <textarea
        bind:this={textareaEl}
        bind:value={draft}
        rows={1}
        placeholder="Ask anything, / for skills, @ or @mcp: for servers & files..."
        oninput={handleComposerInput}
        onclick={detectAutocomplete}
        onkeydown={handleKeydown}
      ></textarea>

      <div class="controls-row">
        <div class="controls-left">
          <button
            type="button"
            class="plus-btn"
            title="Attach workspace file reference"
            aria-label="Attach file"
            disabled={!store.connection.connected}
            onclick={() => store.attachFile()}
          >
            <svg width="14" height="14" viewBox="0 0 16 16" fill="none">
              <path d="M8 3.2V12.8M3.2 8H12.8" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
            </svg>
          </button>

          <ModelSearchSelect
            options={store.modelOptions}
            value={store.selectedProfile || "orchestrator"}
            displayValue={store.activeModelLabel}
            recentSpecs={store.recentModels}
            placement="top"
            align="left"
            variant="pill"
            ariaLabel="Select model or orchestrator"
            title="Select Orchestrator or specific model"
            open={openMenu === "model"}
            onOpenChange={(next) => {
              if (next) {
                openMenu = "model";
                wtError = null;
                confirmForceWtPath = null;
              } else if (openMenu === "model") {
                openMenu = null;
              }
            }}
            pinnedOption={{
              value: "orchestrator",
              label: "Orchestrator (Role Map)",
              sublabel: `${store.roleMapping.planner || "auto"} → ${store.roleMapping.executor || "auto"}`,
              searchTerms: "orchestrator role map auto planner executor",
            }}
            footerAction={{
              label: "Configure Models & Role Map…",
              onclick: () => store.openSettings("models"),
            }}
            onSelect={(val) => {
              void store.setSessionProfile(val);
            }}
          />

          <div class="mode-switch" role="group" aria-label="Execution mode">
            <button
              type="button"
              class="mode-opt"
              class:active={store.draftMode === "auto"}
              onclick={() => store.setMode("auto")}
            >
              Auto
            </button>
            <button
              type="button"
              class="mode-opt"
              class:active={store.draftMode === "plan"}
              onclick={() => store.setMode("plan")}
            >
              Plan
            </button>
          </div>
        </div>

        <div class="controls-right">
          <select
            class="autonomy-select mono"
            aria-label="Autonomy policy"
            title="Autonomy level: Ask, Auto-Edit, or Turbo"
            value={store.autonomy}
            onchange={(e) =>
              void store.setAutonomy((e.currentTarget as HTMLSelectElement).value as AutonomyLevel)}
          >
            <option value="ask">Ask</option>
            <option value="auto_edit">Auto-Edit</option>
            <option value="turbo">Turbo</option>
          </select>

          {#if store.isTurnRunning}
            <button
              type="button"
              class="circle-cta stop"
              title="Stop generation"
              aria-label="Stop generation"
              onclick={() => store.stopActiveTurn()}
            >
              <span class="stop-sq"></span>
            </button>
          {:else}
            <button
              type="button"
              class="circle-cta"
              title="Send (Enter)"
              aria-label="Send message"
              disabled={!canSend}
              onclick={() => handleSubmit()}
            >
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none">
                <path
                  d="M8 12.5V3.5M8 3.5L4 7.5M8 3.5L12 7.5"
                  stroke="currentColor"
                  stroke-width="1.7"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                />
              </svg>
            </button>
          {/if}
        </div>
      </div>
    </div>
  </div>
</div>

<style>
  .composer-dock {
    flex-shrink: 0;
    padding: 0 24px 18px;
  }

  .composer-wrapper {
    max-width: 780px;
    margin: 0 auto;
    display: flex;
    flex-direction: column;
  }

  .change-bar {
    margin: 0 18px;
    height: 28px;
    padding: 0 10px 0 12px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    border-bottom: none;
    border-top-left-radius: 9px;
    border-top-right-radius: 9px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 11px;
  }

  .change-left {
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--text-secondary);
  }

  .add {
    color: var(--status-ok);
  }

  .del {
    color: var(--status-err);
  }

  .review-btn {
    height: 20px;
    padding: 0 9px;
    border-radius: 5px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 11px;
    font-weight: 500;
  }

  .review-btn:hover {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .context-bar {
    margin: 0 12px;
    height: 30px;
    padding: 0 12px;
    background: var(--bg-context-bar);
    border: 1px solid var(--border-subtle);
    border-bottom: none;
    border-top-left-radius: 10px;
    border-top-right-radius: 10px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    font-size: 11.5px;
    color: var(--text-muted);
  }

  .ctx-left {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
  }

  .host-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .daemon-pill {
    border: 1px solid transparent;
    border-radius: 5px;
    background: transparent;
    padding: 2px 6px;
    font-size: 11.5px;
    transition: background-color 120ms ease, border-color 120ms ease, color 120ms ease;
  }

  .daemon-pill:hover {
    background: var(--bg-hover);
    border-color: var(--border-subtle);
    color: var(--text-primary);
  }

  .daemon-pill.reconnecting {
    color: var(--status-warn);
  }

  .daemon-pill.disconnected {
    border-color: rgba(248, 113, 113, 0.35);
    background: var(--status-err-bg);
    color: var(--status-err);
  }

  .host-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--status-err);
  }

  .host-dot.ok {
    background: var(--status-ok);
  }

  .host-dot.warn {
    background: var(--status-warn);
  }

  .host-dot.pulsing {
    animation: host-dot-pulse 1.3s ease-in-out infinite;
  }

  @keyframes host-dot-pulse {
    0%, 100% {
      opacity: 1;
    }
    50% {
      opacity: 0.35;
    }
  }

  .ctx-sep {
    color: var(--border-strong);
  }

  .popover-anchor {
    position: relative;
    display: inline-flex;
    align-items: center;
  }

  .ctx-btn {
    border: none;
    background: transparent;
    padding: 2px 5px;
    border-radius: 5px;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    color: var(--text-secondary);
    min-width: 0;
    transition: background-color 110ms ease, color 110ms ease;
  }

  .ctx-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .dirty-dot {
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--status-warn);
  }

  .wt-chip {
    font-size: 9.5px;
    padding: 0 4px;
    border-radius: 3px;
    background: var(--bg-elevated);
    border: 1px solid var(--border-subtle);
    color: var(--text-primary);
  }

  .popover-menu {
    position: absolute;
    left: 0;
    bottom: calc(100% + 6px);
    z-index: 40;
    min-width: 230px;
    max-height: 280px;
    overflow-y: auto;
    padding: 6px;
    border-radius: var(--radius-md);
    background: var(--bg-surface);
    border: 1px solid var(--border-strong);
    box-shadow: 0 16px 40px rgba(0, 0, 0, 0.72);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .popover-menu.wide {
    min-width: 280px;
  }

  .popover-menu.align-right {
    left: auto;
    right: 0;
  }

  .usage-popover {
    width: 300px;
  }

  .pop-head {
    padding: 4px 8px 6px;
    font-size: 10.5px;
    font-weight: 600;
    color: var(--text-muted);
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .dirty-summary {
    font-weight: 400;
    color: var(--text-secondary);
  }

  .pop-item {
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--text-secondary);
    padding: 6px 8px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    font-size: 12px;
    text-align: left;
  }

  .pop-item:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .pop-label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .pop-divider {
    height: 1px;
    background: var(--border-subtle);
    margin: 4px 2px;
  }

  .pop-err {
    padding: 4px 8px;
    font-size: 11px;
    color: var(--status-err);
  }

  .wt-list {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .wt-entry {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .wt-row {
    display: flex;
    align-items: center;
    gap: 4px;
  }

  .wt-force-box {
    margin: 2px 4px 4px;
    padding: 7px 8px;
    border-radius: 6px;
    border: 1px solid rgba(251, 191, 36, 0.35);
    background: var(--status-warn-bg);
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .wt-force-msg {
    font-size: 11px;
    line-height: 1.35;
    color: var(--status-warn);
  }

  .wt-force-actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
  }

  .wt-cancel-btn,
  .wt-force-btn {
    height: 22px;
    padding: 0 8px;
    border-radius: 5px;
    font-size: 11px;
    font-weight: 500;
  }

  .wt-cancel-btn {
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
  }

  .wt-cancel-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .wt-force-btn {
    border: 1px solid rgba(248, 113, 113, 0.45);
    background: var(--status-err-bg);
    color: var(--status-err);
  }

  .wt-force-btn:hover:not(:disabled) {
    border-color: var(--status-err);
  }

  .wt-cancel-btn:disabled,
  .wt-force-btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .wt-attach {
    flex: 1;
    min-width: 0;
    border: none;
    border-radius: 6px;
    background: transparent;
    padding: 5px 8px;
    color: var(--text-secondary);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    font-size: 11.5px;
  }

  .wt-attach:hover:not(:disabled),
  .wt-attach.active {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .wt-left {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }

  .wt-dot {
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--border-strong);
    flex-shrink: 0;
  }

  .wt-dot.active {
    background: var(--status-ok);
  }

  .wt-meta {
    display: flex;
    align-items: center;
    gap: 5px;
    flex-shrink: 0;
  }

  .wt-dirty {
    font-size: 9.5px;
    padding: 0 4px;
    border-radius: 3px;
    border: 1px solid rgba(251, 191, 36, 0.35);
    color: var(--status-warn);
  }

  .wt-branch {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .wt-tag {
    font-size: 10px;
    color: var(--text-muted);
  }

  .wt-del {
    width: 22px;
    height: 22px;
    border: none;
    border-radius: 5px;
    background: transparent;
    color: var(--text-muted);
  }

  .wt-del:hover:not(:disabled) {
    background: var(--bg-hover);
    color: var(--status-err);
  }

  .wt-new-trigger {
    font-weight: 500;
    color: var(--text-primary);
  }

  .wt-create-col {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 4px 2px 2px;
  }

  .wt-create {
    display: flex;
    gap: 6px;
  }

  .wt-base-input {
    width: 100%;
    box-sizing: border-box;
  }

  .wt-create-opts {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 0 2px;
  }

  .wt-check-row {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 11px;
    color: var(--text-secondary);
    cursor: pointer;
  }

  .wt-cancel-link {
    border: none;
    background: transparent;
    color: var(--text-muted);
    font-size: 11px;
    padding: 2px 4px;
  }

  .wt-cancel-link:hover {
    color: var(--text-primary);
  }

  .wt-input {
    flex: 1;
    min-width: 0;
    height: 26px;
    padding: 0 8px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    color: var(--text-primary);
    font-size: 11.5px;
  }

  .wt-create-btn {
    height: 26px;
    padding: 0 9px;
    border-radius: 6px;
    border: none;
    background: var(--cta-bg);
    color: var(--cta-text);
    font-size: 11px;
    font-weight: 500;
  }

  .wt-create-btn:disabled {
    opacity: 0.35;
    cursor: not-allowed;
  }

  .kv-pill-btn {
    border: none;
    background: transparent;
    padding: 2px 6px;
    border-radius: 5px;
    font-size: 11px;
    color: var(--text-muted);
    display: inline-flex;
    align-items: center;
    gap: 5px;
    flex-shrink: 0;
    transition: background-color 110ms ease, color 110ms ease;
  }

  .kv-pill-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .usage-ctx-block {
    padding: 4px 8px 6px;
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .usage-ctx-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    font-size: 10.5px;
    color: var(--text-secondary);
  }

  .usage-bar-track {
    height: 6px;
    border-radius: 999px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    overflow: hidden;
    display: flex;
  }

  .usage-seg {
    height: 100%;
    transition: width 150ms ease;
  }

  .usage-seg.prefix {
    background: rgba(255, 255, 255, 0.85);
  }

  .usage-seg.compaction {
    background: rgba(255, 255, 255, 0.45);
  }

  .usage-seg.tail {
    background: rgba(255, 255, 255, 0.22);
  }

  .usage-ctx-legend {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    font-size: 10px;
    color: var(--text-muted);
  }

  .usage-stat-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px;
    padding: 4px 6px 6px;
  }

  .usage-stat {
    padding: 6px 8px;
    border-radius: 6px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .usage-stat-k {
    font-size: 10px;
    color: var(--text-muted);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }

  .usage-stat-v {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .usage-stat-sub {
    font-size: 10.5px;
    font-weight: 400;
    color: var(--text-muted);
  }

  .usage-all-btn {
    color: var(--text-primary);
    font-weight: 500;
  }

  .input-card {
    position: relative;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-composer);
    padding: 12px 12px 10px 14px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    transition: border-color 140ms ease;
  }

  .autocomplete-popover {
    position: absolute;
    left: 0;
    right: 0;
    bottom: calc(100% + 8px);
    z-index: 45;
    border-radius: var(--radius-md);
    background: var(--bg-surface);
    border: 1px solid var(--border-strong);
    box-shadow: 0 18px 44px rgba(0, 0, 0, 0.78);
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .ac-head {
    padding: 3px 8px 5px;
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .ac-hint {
    font-size: 10px;
    color: var(--text-muted);
  }

  .ac-empty {
    padding: 10px 8px;
    font-size: 12px;
    color: var(--text-muted);
  }

  .ac-list {
    max-height: 240px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .ac-item {
    border: none;
    border-radius: 6px;
    background: transparent;
    padding: 6px 8px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    text-align: left;
    color: var(--text-secondary);
  }

  .ac-item:hover,
  .ac-item.active {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .ac-item-main {
    min-width: 0;
    flex: 1;
    display: flex;
    align-items: baseline;
    gap: 8px;
  }

  .ac-slug {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-primary);
    flex-shrink: 0;
  }

  .ac-desc {
    font-size: 11.5px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .ac-badge {
    font-size: 9.5px;
    padding: 1px 5px;
    border-radius: 4px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-elevated);
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .skill-pill,
  .mcp-pill {
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .input-card:focus-within {
    border-color: var(--border-strong);
  }

  .attachments-row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .attach-chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 6px;
    background: var(--bg-elevated);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .attach-remove {
    border: none;
    background: transparent;
    padding: 0;
    color: var(--text-muted);
    font-size: 13px;
    line-height: 1;
  }

  .attach-remove:hover {
    color: var(--text-primary);
  }

  textarea {
    width: 100%;
    resize: none;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 13.5px;
    line-height: 1.5;
    max-height: 180px;
    outline: none;
    padding: 0;
  }

  textarea::placeholder {
    color: var(--text-muted);
  }

  textarea:disabled {
    opacity: 0.5;
  }

  .controls-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }

  .controls-left,
  .controls-right {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .plus-btn {
    width: 28px;
    height: 28px;
    border-radius: 50%;
    border: 1px solid var(--border-subtle);
    background: transparent;
    color: var(--text-secondary);
    display: grid;
    place-items: center;
    transition: background-color 110ms ease, color 110ms ease, border-color 110ms ease;
  }

  .plus-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .plus-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .chevron {
    font-size: 10px;
    color: var(--text-muted);
  }

  .mode-switch {
    height: 28px;
    padding: 2px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    display: inline-flex;
    align-items: center;
  }

  .mode-opt {
    height: 22px;
    padding: 0 10px;
    border: none;
    border-radius: 999px;
    background: transparent;
    color: var(--text-muted);
    font-size: 11.5px;
    font-weight: 500;
    transition: background-color 110ms ease, color 110ms ease;
  }

  .mode-opt:hover {
    color: var(--text-secondary);
  }

  .mode-opt.active {
    background: var(--bg-elevated);
    color: var(--text-primary);
  }

  .autonomy-select {
    height: 28px;
    padding: 0 8px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    color: var(--text-secondary);
    font-size: 11px;
    cursor: pointer;
  }

  .autonomy-select:hover {
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .circle-cta {
    width: 30px;
    height: 30px;
    border-radius: 50%;
    border: none;
    background: var(--cta-bg);
    color: var(--cta-text);
    display: grid;
    place-items: center;
    transition: background-color 110ms ease, opacity 110ms ease, transform 110ms ease;
  }

  .circle-cta:hover:not(:disabled) {
    background: var(--cta-hover);
  }

  .circle-cta:disabled {
    opacity: 0.25;
    cursor: not-allowed;
  }

  .circle-cta.stop {
    background: var(--bg-elevated);
    color: var(--text-primary);
    border: 1px solid var(--border-strong);
  }

  .stop-sq {
    width: 9px;
    height: 9px;
    border-radius: 2px;
    background: var(--text-primary);
  }
</style>
