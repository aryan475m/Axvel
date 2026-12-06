<script lang="ts">
  import { getFileBadge, splitFilePath } from "../lib/fileIcons";
  import { highlightLine } from "../lib/highlight";
  import { fetchCheckpointDiff, readWorkspaceFile } from "../lib/ipc";
  import { store } from "../lib/store.svelte";
  import type { DiffHunkDto, DiffLineDto, FileDiffDto, SessionDiffResult } from "../lib/types";
  import ProblemsList from "./ProblemsList.svelte";

  type ScopeOption =
    | { kind: "uncommitted" }
    | { kind: "session" }
    | { kind: "checkpoint"; id: string };

  let scopeKey = $state("uncommitted");
  let viewMode = $state<"unified" | "split">("unified");
  let showFileRail = $state(true);
  let showFilter = $state(false);
  let showProblems = $state(false);
  let filterQuery = $state("");
  let activeFilePath = $state<string | null>(null);
  let collapsedFiles = $state<Record<string, boolean>>({});
  let revertConfirmPath = $state<string | null>(null);
  let expandedContexts = $state<Record<string, DiffLineDto[]>>({});
  let expandingKey = $state<string | null>(null);
  let checkpointDiff = $state<SessionDiffResult | null>(null);
  let loadingScopeDiff = $state(false);
  let gitBusy = $state(false);
  let actionStatus = $state<{ level: "ok" | "err"; text: string } | null>(null);

  let commitPopoverOpen = $state(false);
  let commitMessage = $state("");
  let commitStageAll = $state(false);
  let commitBusy = $state(false);

  let feedEl: HTMLDivElement | undefined = $state();
  let filterInputEl: HTMLInputElement | undefined = $state();

  let checkpoints = $derived([...store.activeCheckpoints].reverse());

  let parsedScope = $derived.by<ScopeOption>(() => {
    if (scopeKey === "session") return { kind: "session" };
    if (scopeKey.startsWith("cp:")) {
      return { kind: "checkpoint", id: scopeKey.slice(3) };
    }
    return { kind: "uncommitted" };
  });

  let isUncommittedGitScope = $derived(parsedScope.kind === "uncommitted");

  let activeDiff = $derived.by<SessionDiffResult | null>(() => {
    if (parsedScope.kind === "uncommitted") {
      if (store.gitDiff && store.gitDiff.files.length > 0) {
        return store.gitDiff;
      }
      if (store.gitStatus?.is_repo) {
        return store.gitDiff ?? { files: [], total_added: 0, total_removed: 0 };
      }
      return store.activeSessionDiff;
    }
    if (parsedScope.kind === "session") {
      return store.activeSessionDiff;
    }
    return checkpointDiff;
  });

  let allFiles = $derived(activeDiff?.files ?? []);

  let filteredFiles = $derived.by(() => {
    const q = filterQuery.trim().toLowerCase();
    if (!q) return allFiles;
    return allFiles.filter((f) => f.path.toLowerCase().includes(q));
  });

  let stagedRailFiles = $derived(filteredFiles.filter((f) => Boolean(f.staged)));
  let unstagedRailFiles = $derived(filteredFiles.filter((f) => !f.staged || f.unstaged));

  $effect(() => {
    if (filteredFiles.length === 0) {
      activeFilePath = null;
    } else if (!activeFilePath || !filteredFiles.some((f) => f.path === activeFilePath)) {
      activeFilePath = filteredFiles[0].path;
    }
  });

  async function loadCheckpointScopeDiff(scope: ScopeOption): Promise<void> {
    if (scope.kind === "uncommitted") {
      await store.refreshReviewDiff();
      return;
    }
    if (!store.activeSessionId || !store.connection.connected) return;
    if (scope.kind === "session") {
      await store.refreshSessionDiff(store.activeSessionId);
      return;
    }
    loadingScopeDiff = true;
    try {
      checkpointDiff = await fetchCheckpointDiff({
        sessionId: store.activeSessionId,
        checkpointId: scope.id,
      });
    } catch {
      checkpointDiff = { files: [], total_added: 0, total_removed: 0 };
    } finally {
      loadingScopeDiff = false;
    }
  }

  $effect(() => {
    const sc = parsedScope;
    const _sid = store.activeSessionId;
    if (sc.kind === "checkpoint" && _sid) {
      void loadCheckpointScopeDiff(sc);
    }
  });

  function formatCpTime(iso: string): string {
    const dt = new Date(iso);
    if (Number.isNaN(dt.getTime())) return iso;
    return dt.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  }

  function statusBadge(file: FileDiffDto): { char: string; cls: string } {
    const raw = file.git_status;
    if (raw === "?") return { char: "?", cls: "untracked" };
    if (raw === "A" || file.status === "added") return { char: "A", cls: "added" };
    if (raw === "D" || file.status === "deleted") return { char: "D", cls: "deleted" };
    if (raw === "R") return { char: "R", cls: "modified" };
    return { char: "M", cls: "modified" };
  }

  function toggleCollapse(path: string): void {
    collapsedFiles = { ...collapsedFiles, [path]: !collapsedFiles[path] };
  }

  function toggleFilter(): void {
    showFilter = !showFilter;
    if (showFilter) {
      queueMicrotask(() => filterInputEl?.focus());
    } else {
      filterQuery = "";
    }
  }

  function fileDomId(path: string): string {
    let hash = 0;
    for (let i = 0; i < path.length; i += 1) {
      hash = (hash * 31 + path.charCodeAt(i)) | 0;
    }
    return `diff_file_${Math.abs(hash).toString(36)}`;
  }

  function jumpToFile(path: string): void {
    activeFilePath = path;
    if (collapsedFiles[path]) {
      collapsedFiles = { ...collapsedFiles, [path]: false };
    }
    queueMicrotask(() => {
      const el = document.getElementById(fileDomId(path));
      el?.scrollIntoView({ behavior: "smooth", block: "start" });
    });
  }

  function handleFeedScroll(): void {
    if (!feedEl) return;
    const top = feedEl.getBoundingClientRect().top;
    let bestPath: string | null = null;
    let bestDist = Infinity;
    for (const f of filteredFiles) {
      const el = document.getElementById(fileDomId(f.path));
      if (!el) continue;
      const dist = Math.abs(el.getBoundingClientRect().top - top - 12);
      if (dist < bestDist) {
        bestDist = dist;
        bestPath = f.path;
      }
    }
    if (bestPath && bestPath !== activeFilePath) {
      activeFilePath = bestPath;
    }
  }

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

  function gapInfo(
    hunks: DiffHunkDto[],
    hunkIdx: number,
  ): { key: string; startNew: number; endNew: number; count: number } | null {
    const cur = hunks[hunkIdx];
    const prevEnd =
      hunkIdx === 0
        ? 1
        : hunks[hunkIdx - 1].new_start + Math.max(1, hunks[hunkIdx - 1].new_lines);
    const curStart = cur.new_start;
    const count = curStart - prevEnd;
    if (count <= 0) return null;
    return {
      key: `${hunkIdx}:${prevEnd}:${curStart}`,
      startNew: prevEnd,
      endNew: curStart - 1,
      count,
    };
  }

  async function expandGap(file: FileDiffDto, hunkIdx: number): Promise<void> {
    const info = gapInfo(file.hunks, hunkIdx);
    if (!info || !store.activeWorkspace) return;
    const fullKey = `${file.path}::${info.key}`;
    if (expandingKey === fullKey) return;

    const already = expandedContexts[fullKey] ?? [];
    const remainingEnd = info.endNew - already.length;
    if (remainingEnd < info.startNew) return;

    const sliceStart = Math.max(info.startNew, remainingEnd - 9);
    expandingKey = fullKey;
    try {
      const res = await readWorkspaceFile({
        workspace: store.activeWorkspace,
        path: file.path,
        startLine: sliceStart,
        endLine: remainingEnd,
      });
      if (res.binary || !res.content) return;
      const lines = res.content.split(/\r?\n/);
      const newDtos: DiffLineDto[] = lines.map((text, idx) => {
        const newLn = sliceStart + idx;
        const delta = file.hunks[hunkIdx].new_start - file.hunks[hunkIdx].old_start;
        const oldLn = Math.max(1, newLn - delta);
        return {
          kind: "context",
          old_line: oldLn,
          new_line: newLn,
          text,
        };
      });
      expandedContexts = {
        ...expandedContexts,
        [fullKey]: [...newDtos, ...already],
      };
    } catch {
      // Ignore read errors for deleted/missing files
    } finally {
      expandingKey = null;
    }
  }

  async function handleStageToggle(file: FileDiffDto): Promise<void> {
    if (gitBusy) return;
    gitBusy = true;
    actionStatus = null;
    try {
      const shouldUnstage = Boolean(file.staged && !file.unstaged);
      await store.stageFiles([file.path], shouldUnstage);
    } catch (err) {
      actionStatus = { level: "err", text: err instanceof Error ? err.message : String(err) };
    } finally {
      gitBusy = false;
    }
  }

  async function handleStageAll(): Promise<void> {
    if (gitBusy) return;
    gitBusy = true;
    actionStatus = null;
    try {
      await store.stageAllFiles(false);
    } catch (err) {
      actionStatus = { level: "err", text: err instanceof Error ? err.message : String(err) };
    } finally {
      gitBusy = false;
    }
  }

  async function handleRevertFile(path: string): Promise<void> {
    if (gitBusy) return;
    if (revertConfirmPath !== path) {
      revertConfirmPath = path;
      return;
    }
    gitBusy = true;
    actionStatus = null;
    try {
      await store.revertFile(path);
      revertConfirmPath = null;
      actionStatus = { level: "ok", text: `Reverted ${splitFilePath(path).base}` };
    } catch (err) {
      actionStatus = { level: "err", text: err instanceof Error ? err.message : String(err) };
    } finally {
      gitBusy = false;
    }
  }

  async function handleCommit(): Promise<void> {
    const msg = commitMessage.trim();
    if (!msg || commitBusy) return;
    commitBusy = true;
    actionStatus = null;
    try {
      const hasStaged = (store.gitStatus?.staged_count ?? 0) > 0;
      const stageAll = commitStageAll || !hasStaged;
      const res = await store.commitChanges(msg, stageAll);
      commitMessage = "";
      commitPopoverOpen = false;
      actionStatus = { level: "ok", text: `Committed ${res.commit_oid}: ${res.summary}` };
    } catch (err) {
      actionStatus = { level: "err", text: err instanceof Error ? err.message : String(err) };
    } finally {
      commitBusy = false;
    }
  }
</script>

<div class="review-root">
  <div class="review-toolbar">
    <div class="toolbar-left">
      <select
        class="scope-select mono"
        aria-label="Diff scope"
        bind:value={scopeKey}
        onchange={() => void loadCheckpointScopeDiff(parsedScope)}
      >
        <option value="uncommitted">Uncommitted</option>
        {#if store.activeSessionId}
          <option value="session">Session Changes</option>
          {#each checkpoints as cp (cp.id)}
            <option value={`cp:${cp.id}`}>
              Checkpoint · {cp.kind} ({formatCpTime(cp.created_at)})
            </option>
          {/each}
        {/if}
      </select>

      <div class="summary-stats mono">
        {#if allFiles.length > 0}
          <span>{allFiles.length} {allFiles.length === 1 ? "file" : "files"}</span>
          <span class="add">+{activeDiff?.total_added ?? 0}</span>
          <span class="del">-{activeDiff?.total_removed ?? 0}</span>
        {:else}
          <span>Clean</span>
        {/if}
      </div>
    </div>

    <div class="toolbar-right">
      {#if store.diagnosticsErrors > 0 || store.diagnosticsWarnings > 0}
        <button
          type="button"
          class="diag-toolbar-btn mono"
          class:active={showProblems}
          title="Toggle LSP problems list"
          onclick={() => (showProblems = !showProblems)}
        >
          <span
            class="diag-toolbar-dot"
            class:err={store.diagnosticsErrors > 0}
            class:warn={store.diagnosticsErrors === 0 && store.diagnosticsWarnings > 0}
          ></span>
          <span>
            {store.diagnosticsErrors} {store.diagnosticsErrors === 1 ? "error" : "errors"}
            {#if store.diagnosticsWarnings > 0}
              · {store.diagnosticsWarnings} warn
            {/if}
          </span>
        </button>
      {/if}

      {#if isUncommittedGitScope && store.gitStatus?.is_repo}
        <button
          type="button"
          class="tool-btn"
          disabled={gitBusy || allFiles.length === 0}
          onclick={() => void handleStageAll()}
        >
          Stage All
        </button>

        <div class="commit-anchor">
          <button
            type="button"
            class="commit-trigger"
            disabled={gitBusy || allFiles.length === 0}
            onclick={() => (commitPopoverOpen = !commitPopoverOpen)}
          >
            <span>Commit</span>
            <span class="chev">▾</span>
          </button>

          {#if commitPopoverOpen}
            <div class="commit-popover">
              <div class="pop-title">Commit Changes</div>
              <textarea
                rows={3}
                bind:value={commitMessage}
                placeholder="Commit message…"
                onkeydown={(e) => {
                  if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
                    e.preventDefault();
                    void handleCommit();
                  }
                }}
              ></textarea>
              <label class="stage-all-check">
                <input type="checkbox" bind:checked={commitStageAll} />
                <span>
                  {(store.gitStatus?.staged_count ?? 0) > 0
                    ? "Stage all remaining changes"
                    : "Stage all changes (nothing staged yet)"}
                </span>
              </label>
              <div class="pop-actions">
                <button
                  type="button"
                  class="tool-btn"
                  onclick={() => (commitPopoverOpen = false)}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  class="cta-btn"
                  disabled={!commitMessage.trim() || commitBusy}
                  onclick={() => void handleCommit()}
                >
                  {commitBusy ? "Committing…" : "Commit"}
                </button>
              </div>
            </div>
          {/if}
        </div>
      {/if}

      <div class="segmented" role="group" aria-label="Diff layout mode">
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
        class="icon-tool-btn"
        class:active={showFilter}
        title="Filter diff files"
        aria-label="Filter diff files"
        onclick={toggleFilter}
      >
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <circle cx="7" cy="7" r="4.5" stroke="currentColor" stroke-width="1.35" />
          <path d="M10.5 10.5L13.5 13.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" />
        </svg>
      </button>

      <button
        type="button"
        class="icon-tool-btn"
        class:active={showFileRail}
        title={showFileRail ? "Hide file rail" : "Show file rail"}
        aria-label="Toggle file rail"
        onclick={() => (showFileRail = !showFileRail)}
      >
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <rect x="2" y="2.5" width="12" height="11" rx="1.8" stroke="currentColor" stroke-width="1.3" />
          <path d="M10 2.5V13.5" stroke="currentColor" stroke-width="1.3" />
        </svg>
      </button>

      <button
        type="button"
        class="icon-tool-btn"
        title="Refresh diff"
        aria-label="Refresh diff"
        disabled={loadingScopeDiff}
        onclick={() => void loadCheckpointScopeDiff(parsedScope)}
      >
        ↻
      </button>
    </div>
  </div>

  {#if showProblems && store.diagnostics.length > 0}
    <div class="review-problems-wrap">
      <ProblemsList title="Problems" defaultExpanded={true} compact={true} />
    </div>
  {/if}

  {#if showFilter}
    <div class="filter-bar">
      <input
        bind:this={filterInputEl}
        type="text"
        bind:value={filterQuery}
        placeholder="Filter changed files by path…"
      />
      {#if filterQuery}
        <button type="button" class="clear-filter" onclick={() => (filterQuery = "")}>×</button>
      {/if}
    </div>
  {/if}

  {#if actionStatus}
    <div class="action-banner mono" class:err={actionStatus.level === "err"}>
      <span>{actionStatus.text}</span>
      <button type="button" onclick={() => (actionStatus = null)}>×</button>
    </div>
  {/if}

  {#if allFiles.length === 0}
    <div class="empty-review">
      <div class="empty-title">No file changes</div>
      <div class="empty-sub">
        {loadingScopeDiff
          ? "Loading diff…"
          : "Working tree and session changes are clean. Edits made by the agent or in the workspace will appear here."}
      </div>
    </div>
  {:else}
    <div class="review-body">
      <div class="diff-feed" bind:this={feedEl} onscroll={handleFeedScroll}>
        {#each filteredFiles as file (file.path)}
          {@const pathInfo = splitFilePath(file.path)}
          {@const fileBadge = getFileBadge(file.path)}
          {@const gitBadge = statusBadge(file)}
          {@const isCollapsed = Boolean(collapsedFiles[file.path])}
          <section class="file-section" id={fileDomId(file.path)}>
            <div class="file-sticky-head">
              <div class="fh-left">
                <button
                  type="button"
                  class="collapse-btn"
                  aria-label={isCollapsed ? `Expand ${file.path}` : `Collapse ${file.path}`}
                  onclick={() => toggleCollapse(file.path)}
                >
                  <span class="chevron-rot" class:collapsed={isCollapsed}>▾</span>
                </button>

                <span
                  class="file-type-chip mono"
                  style={`color: ${fileBadge.color}; border-color: ${fileBadge.color}33`}
                >
                  {fileBadge.label}
                </span>

                <button
                  type="button"
                  class="fh-name mono"
                  title={`Open ${file.path} in file tab`}
                  onclick={() => store.openFileTab(file.path)}
                >
                  {pathInfo.base}
                </button>

                {#if pathInfo.dir}
                  <span class="fh-dir mono" title={file.path}>{pathInfo.dir}</span>
                {/if}
              </div>

              <div class="fh-right">
                <span class="fh-counts mono">
                  <span class="add">+{file.added}</span>
                  <span class="del">-{file.removed}</span>
                </span>

                <span class="st-badge mono {gitBadge.cls}">{gitBadge.char}</span>

                {#if isUncommittedGitScope && store.gitStatus?.is_repo}
                  <button
                    type="button"
                    class="fh-action"
                    disabled={gitBusy}
                    onclick={() => void handleStageToggle(file)}
                  >
                    {file.staged && !file.unstaged ? "Unstage" : "Stage"}
                  </button>
                  <button
                    type="button"
                    class="fh-action danger"
                    class:confirming={revertConfirmPath === file.path}
                    disabled={gitBusy}
                    onblur={() => {
                      if (revertConfirmPath === file.path) revertConfirmPath = null;
                    }}
                    onclick={() => void handleRevertFile(file.path)}
                  >
                    {revertConfirmPath === file.path ? "Confirm?" : "Revert"}
                  </button>
                {/if}
              </div>
            </div>

            {#if !isCollapsed}
              <div class="file-code-body">
                {#if file.hunks.length === 0}
                  <div class="no-hunks mono">
                    {file.status === "added" ? "Empty new file." : "No textual hunk differences."}
                  </div>
                {:else}
                  {#each file.hunks as hunk, hIdx (hIdx)}
                    {@const gap = gapInfo(file.hunks, hIdx)}
                    {#if gap}
                      {@const fullKey = `${file.path}::${gap.key}`}
                      {@const extraLines = expandedContexts[fullKey] ?? []}
                      {@const remaining = Math.max(0, gap.count - extraLines.length)}
                      {#if remaining > 0}
                        <div class="gap-divider mono">
                          <span class="gap-label">
                            {hIdx === 0 ? `${remaining} lines above` : `${remaining} hidden lines`}
                          </span>
                          <button
                            type="button"
                            class="gap-expand-btn"
                            disabled={expandingKey === fullKey}
                            onclick={() => void expandGap(file, hIdx)}
                          >
                            {expandingKey === fullKey ? "Loading…" : `+${Math.min(10, remaining)}`}
                          </button>
                        </div>
                      {/if}

                      {#if extraLines.length > 0}
                        {#if viewMode === "unified"}
                          <div class="code-scroll mono">
                            <div class="code-table">
                              {#each extraLines as ln, eli (eli)}
                                <div class="diff-line">
                                  <span class="ln-num">{ln.old_line ?? ""}</span>
                                  <span class="ln-num">{ln.new_line ?? ""}</span>
                                  <span class="ln-sig"> </span>
                                  <span class="ln-text">{@html highlightLine(ln.text, fileBadge.lang)}</span>
                                </div>
                              {/each}
                            </div>
                          </div>
                        {:else}
                          <div class="code-scroll mono">
                            <div class="split-table">
                              {#each extraLines as ln, eli (eli)}
                                <div class="split-row">
                                  <div class="split-cell">
                                    <span class="ln-num">{ln.old_line ?? ""}</span>
                                    <span class="ln-sig"> </span>
                                    <span class="ln-text">{@html highlightLine(ln.text, fileBadge.lang)}</span>
                                  </div>
                                  <div class="split-cell">
                                    <span class="ln-num">{ln.new_line ?? ""}</span>
                                    <span class="ln-sig"> </span>
                                    <span class="ln-text">{@html highlightLine(ln.text, fileBadge.lang)}</span>
                                  </div>
                                </div>
                              {/each}
                            </div>
                          </div>
                        {/if}
                      {/if}
                    {/if}

                    <div class="hunk-block">
                      {#if viewMode === "unified"}
                        <div class="code-scroll mono">
                          <div class="code-table">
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
                                <span class="ln-text">{@html highlightLine(ln.text, fileBadge.lang)}</span>
                              </div>
                            {/each}
                          </div>
                        </div>
                      {:else}
                        <div class="code-scroll mono">
                          <div class="split-table">
                            {#each toSplitRows(hunk.lines) as row, ri (ri)}
                              <div class="split-row">
                                <div
                                  class="split-cell"
                                  class:is-del={row.left?.kind === "del"}
                                  class:is-empty={!row.left}
                                >
                                  <span class="ln-num">{row.left?.old_line ?? ""}</span>
                                  <span class="ln-sig">{row.left?.kind === "del" ? "-" : " "}</span>
                                  <span class="ln-text">
                                    {#if row.left}
                                      {@html highlightLine(row.left.text, fileBadge.lang)}
                                    {/if}
                                  </span>
                                </div>
                                <div
                                  class="split-cell"
                                  class:is-add={row.right?.kind === "add"}
                                  class:is-empty={!row.right}
                                >
                                  <span class="ln-num">{row.right?.new_line ?? ""}</span>
                                  <span class="ln-sig">{row.right?.kind === "add" ? "+" : " "}</span>
                                  <span class="ln-text">
                                    {#if row.right}
                                      {@html highlightLine(row.right.text, fileBadge.lang)}
                                    {/if}
                                  </span>
                                </div>
                              </div>
                            {/each}
                          </div>
                        </div>
                      {/if}
                    </div>
                  {/each}
                {/if}
              </div>
            {/if}
          </section>
        {/each}
      </div>

      {#if showFileRail}
        <aside class="file-rail" aria-label="Changed files">
          {#if stagedRailFiles.length > 0}
            <div class="rail-group-head">
              <span>Staged Changes</span>
              <span class="rail-count mono">{stagedRailFiles.length}</span>
            </div>
            <div class="rail-list">
              {#each stagedRailFiles as f (f.path + "::staged")}
                {@const p = splitFilePath(f.path)}
                {@const fb = getFileBadge(f.path)}
                {@const gb = statusBadge(f)}
                <button
                  type="button"
                  class="rail-row"
                  class:active={activeFilePath === f.path}
                  title={f.path}
                  onclick={() => jumpToFile(f.path)}
                >
                  <span class="rail-dot" style={`background: ${fb.color}`}></span>
                  <div class="rail-text">
                    <span class="rail-name mono">{p.base}</span>
                    {#if p.dir}
                      <span class="rail-dir mono">{p.dir}</span>
                    {/if}
                  </div>
                  <span class="st-badge mono {gb.cls}">{gb.char}</span>
                </button>
              {/each}
            </div>
          {/if}

          <div class="rail-group-head">
            <span>Changes</span>
            <span class="rail-count mono">{unstagedRailFiles.length}</span>
          </div>
          <div class="rail-list">
            {#if unstagedRailFiles.length === 0}
              <div class="rail-empty">All changes staged</div>
            {:else}
              {#each unstagedRailFiles as f (f.path + "::changes")}
                {@const p = splitFilePath(f.path)}
                {@const fb = getFileBadge(f.path)}
                {@const gb = statusBadge(f)}
                <button
                  type="button"
                  class="rail-row"
                  class:active={activeFilePath === f.path}
                  title={f.path}
                  onclick={() => jumpToFile(f.path)}
                >
                  <span class="rail-dot" style={`background: ${fb.color}`}></span>
                  <div class="rail-text">
                    <span class="rail-name mono">{p.base}</span>
                    {#if p.dir}
                      <span class="rail-dir mono">{p.dir}</span>
                    {/if}
                  </div>
                  <span class="st-badge mono {gb.cls}">{gb.char}</span>
                </button>
              {/each}
            {/if}
          </div>
        </aside>
      {/if}
    </div>
  {/if}
</div>

<style>
  .review-root {
    flex: 1;
    min-height: 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-canvas);
  }

  .review-toolbar {
    min-height: 40px;
    padding: 6px 12px;
    background: var(--bg-chrome);
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    flex-shrink: 0;
  }

  .toolbar-left,
  .toolbar-right {
    display: flex;
    align-items: center;
    gap: 7px;
    flex-wrap: wrap;
  }

  .scope-select {
    height: 26px;
    max-width: 210px;
    padding: 0 8px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 11.5px;
    outline: none;
  }

  .scope-select:hover {
    border-color: var(--border-strong);
  }

  .summary-stats {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    font-size: 11.5px;
    color: var(--text-secondary);
  }

  .add {
    color: var(--status-ok);
  }

  .del {
    color: var(--status-err);
  }

  .tool-btn,
  .commit-trigger,
  .icon-tool-btn {
    height: 26px;
    padding: 0 9px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11.5px;
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }

  .icon-tool-btn {
    width: 26px;
    padding: 0;
    justify-content: center;
  }

  .tool-btn:hover:not(:disabled),
  .commit-trigger:hover:not(:disabled),
  .icon-tool-btn:hover:not(:disabled),
  .icon-tool-btn.active {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .tool-btn:disabled,
  .commit-trigger:disabled,
  .icon-tool-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .chev {
    font-size: 10px;
    color: var(--text-muted);
  }

  .commit-anchor {
    position: relative;
  }

  .commit-popover {
    position: absolute;
    top: calc(100% + 6px);
    right: 0;
    z-index: 30;
    width: 300px;
    padding: 10px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-strong);
    background: var(--bg-elevated);
    box-shadow: 0 18px 44px rgba(0, 0, 0, 0.72);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .pop-title {
    font-size: 11.5px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .commit-popover textarea {
    width: 100%;
    padding: 7px 9px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 12px;
    resize: vertical;
    outline: none;
  }

  .commit-popover textarea:focus {
    border-color: var(--border-strong);
  }

  .stage-all-check {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 11.5px;
    color: var(--text-secondary);
    cursor: pointer;
  }

  .pop-actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
  }

  .cta-btn {
    height: 26px;
    padding: 0 12px;
    border: none;
    border-radius: 6px;
    background: var(--cta-bg);
    color: var(--cta-text);
    font-size: 11.5px;
    font-weight: 600;
  }

  .cta-btn:hover:not(:disabled) {
    background: var(--cta-hover);
  }

  .cta-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .segmented {
    display: inline-flex;
    padding: 2px;
    border-radius: 6px;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
  }

  .segmented button {
    height: 20px;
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

  .diag-toolbar-btn {
    height: 24px;
    padding: 0 8px;
    border-radius: 5px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11px;
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .diag-toolbar-btn:hover,
  .diag-toolbar-btn.active {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .diag-toolbar-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--text-muted);
  }

  .diag-toolbar-dot.err {
    background: var(--status-err);
  }

  .diag-toolbar-dot.warn {
    background: var(--status-warn);
  }

  .review-problems-wrap {
    padding: 8px 12px;
    background: var(--bg-chrome);
    border-bottom: 1px solid var(--border-subtle);
    flex-shrink: 0;
  }

  .filter-bar {
    height: 34px;
    padding: 0 12px;
    background: var(--bg-context-bar);
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .filter-bar input {
    flex: 1;
    min-width: 0;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 12px;
    outline: none;
  }

  .filter-bar input::placeholder {
    color: var(--text-muted);
  }

  .clear-filter {
    width: 20px;
    height: 20px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-muted);
  }

  .clear-filter:hover {
    color: var(--text-primary);
    background: var(--bg-hover);
  }

  .action-banner {
    padding: 6px 12px;
    font-size: 11.5px;
    background: var(--bg-surface);
    border-bottom: 1px solid var(--border-subtle);
    color: var(--status-ok);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-shrink: 0;
  }

  .action-banner.err {
    background: var(--status-err-bg);
    color: var(--status-err);
  }

  .action-banner button {
    border: none;
    background: transparent;
    color: inherit;
    font-size: 14px;
  }

  .empty-review {
    flex: 1;
    display: grid;
    place-content: center;
    text-align: center;
    padding: 24px;
    gap: 6px;
  }

  .empty-title {
    font-size: 14px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .empty-sub {
    max-width: 340px;
    font-size: 12.5px;
    color: var(--text-muted);
    line-height: 1.5;
  }

  .review-body {
    flex: 1;
    min-height: 0;
    min-width: 0;
    display: flex;
  }

  .diff-feed {
    flex: 1;
    min-width: 0;
    min-height: 0;
    overflow-y: auto;
    overflow-x: hidden;
    display: flex;
    flex-direction: column;
  }

  .file-section {
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    border-bottom: 1px solid var(--border-subtle);
  }

  .file-sticky-head {
    position: sticky;
    top: 0;
    z-index: 4;
    height: 36px;
    padding: 0 12px;
    background: var(--bg-context-bar);
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-shrink: 0;
  }

  .fh-left {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 7px;
  }

  .collapse-btn {
    width: 20px;
    height: 20px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-muted);
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }

  .collapse-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .chevron-rot {
    display: inline-block;
    font-size: 11px;
    transition: transform 120ms ease;
  }

  .chevron-rot.collapsed {
    transform: rotate(-90deg);
  }

  .file-type-chip {
    font-size: 9px;
    font-weight: 600;
    padding: 1px 5px;
    border-radius: 4px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    flex-shrink: 0;
  }

  .fh-name {
    border: none;
    background: transparent;
    padding: 0;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-primary);
    flex-shrink: 0;
  }

  .fh-name:hover {
    text-decoration: underline;
    text-underline-offset: 3px;
  }

  .fh-dir {
    font-size: 11px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .fh-right {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .fh-counts {
    display: inline-flex;
    gap: 5px;
    font-size: 11px;
  }

  .st-badge {
    width: 16px;
    text-align: center;
    font-size: 10.5px;
    font-weight: 700;
    flex-shrink: 0;
  }

  .st-badge.modified {
    color: var(--status-warn);
  }

  .st-badge.added,
  .st-badge.untracked {
    color: var(--status-ok);
  }

  .st-badge.deleted {
    color: var(--status-err);
  }

  .fh-action {
    height: 22px;
    padding: 0 7px;
    border-radius: 5px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 10.5px;
  }

  .fh-action:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .fh-action.danger.confirming {
    border-color: rgba(248, 113, 113, 0.55);
    background: var(--status-err-bg);
    color: var(--status-err);
  }

  .file-code-body {
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-canvas);
  }

  .no-hunks {
    padding: 12px 16px;
    font-size: 11.5px;
    color: var(--text-muted);
  }

  .gap-divider {
    flex-shrink: 0;
    height: 26px;
    padding: 0 12px;
    background: #0c0c0f;
    border-top: 1px solid rgba(255, 255, 255, 0.04);
    border-bottom: 1px solid rgba(255, 255, 255, 0.04);
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .gap-expand-btn {
    height: 18px;
    padding: 0 7px;
    border-radius: 4px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 10px;
  }

  .gap-expand-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .hunk-block {
    flex-shrink: 0;
  }

  .code-scroll {
    flex-shrink: 0;
    overflow-x: auto;
    overflow-y: hidden;
    font-size: 12px;
    line-height: 1.54;
    user-select: text;
    -webkit-user-select: text;
  }

  .code-table {
    min-width: 100%;
    width: max-content;
  }

  .diff-line {
    display: grid;
    grid-template-columns: 44px 44px 18px minmax(0, 1fr);
    padding: 0 12px 0 6px;
    white-space: pre;
    min-height: 20px;
    align-items: baseline;
  }

  .split-table {
    min-width: 100%;
    width: max-content;
  }

  .split-row {
    display: grid;
    grid-template-columns: minmax(420px, 1fr) minmax(420px, 1fr);
    border-bottom: 1px solid rgba(255, 255, 255, 0.02);
  }

  .split-cell {
    display: grid;
    grid-template-columns: 40px 16px minmax(0, 1fr);
    padding: 0 10px 0 6px;
    white-space: pre;
    min-height: 20px;
    align-items: baseline;
    border-right: 1px solid var(--border-subtle);
  }

  .split-cell:last-child {
    border-right: none;
  }

  .split-cell.is-empty {
    background: #08080a;
  }

  .is-add {
    background: #122b1a;
    box-shadow: inset 3px 0 0 #22c55e;
  }

  .is-del {
    background: #2c1518;
    box-shadow: inset 3px 0 0 #ef4444;
  }

  .is-add .ln-sig {
    color: #4ade80;
  }

  .is-del .ln-sig {
    color: #f87171;
  }

  .ln-num {
    color: #52525b;
    text-align: right;
    padding-right: 8px;
    user-select: none;
    -webkit-user-select: none;
  }

  .ln-sig {
    color: var(--text-muted);
    user-select: none;
    -webkit-user-select: none;
  }

  .ln-text {
    color: var(--text-primary);
  }

  /* Right collapsible file rail */
  .file-rail {
    width: 230px;
    flex-shrink: 0;
    background: var(--bg-chrome);
    border-left: 1px solid var(--border-subtle);
    overflow-y: auto;
    padding: 8px 6px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .rail-group-head {
    padding: 4px 8px 2px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 11px;
    font-weight: 600;
    color: var(--text-muted);
  }

  .rail-count {
    font-size: 10.5px;
  }

  .rail-list {
    display: flex;
    flex-direction: column;
    gap: 2px;
    margin-bottom: 6px;
  }

  .rail-empty {
    padding: 6px 8px;
    font-size: 11px;
    color: var(--text-muted);
  }

  .rail-row {
    padding: 6px 8px;
    border: none;
    border-radius: 6px;
    background: transparent;
    display: flex;
    align-items: center;
    gap: 8px;
    text-align: left;
    min-width: 0;
  }

  .rail-row:hover {
    background: var(--bg-hover);
  }

  .rail-row.active {
    background: var(--bg-surface);
    box-shadow: inset 2px 0 0 var(--text-primary);
  }

  .rail-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    flex-shrink: 0;
  }

  .rail-text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }

  .rail-name {
    font-size: 11.5px;
    font-weight: 500;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .rail-dir {
    font-size: 10px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
