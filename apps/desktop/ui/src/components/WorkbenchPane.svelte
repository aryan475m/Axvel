<script lang="ts">
  import { getFileBadge, splitFilePath } from "../lib/fileIcons";
  import { store } from "../lib/store.svelte";
  import type { WorkbenchTab } from "../lib/types";
  import { isExplicitUrl, looksLikeUrlOrDomain, normalizeBrowserUrl } from "../lib/url";
  import ArtifactViewerTab from "./ArtifactViewerTab.svelte";
  import BrowserTab from "./BrowserTab.svelte";
  import CheckpointsPanel from "./CheckpointsPanel.svelte";
  import DiffViewer from "./DiffViewer.svelte";
  import FileViewerTab from "./FileViewerTab.svelte";
  import HardwarePanel from "./HardwarePanel.svelte";
  import MissionControlTab from "./MissionControlTab.svelte";
  import ProblemsList from "./ProblemsList.svelte";
  import SideQuestionTab from "./SideQuestionTab.svelte";
  import TerminalView from "./TerminalView.svelte";

  interface Props {
    widthStyle?: string;
  }

  let { widthStyle = "" }: Props = $props();

  let launcherQuery = $state("");

  let activeTab = $derived(store.activeWorkbenchTab);

  let diffCount = $derived.by(() => {
    const gitCount = store.gitDiff?.files.length ?? 0;
    const sessCount = store.activeSessionDiff?.files.length ?? 0;
    return Math.max(gitCount, sessCount);
  });

  let cpCount = $derived(store.activeCheckpoints.length);
  let orchCount = $derived(store.orchestrationRuns.length);
  let artCount = $derived(store.artifacts.length);
  let diagErrors = $derived(store.diagnosticsErrors);
  let diagWarnings = $derived(store.diagnosticsWarnings);
  let diagTotal = $derived(diagErrors + diagWarnings);
  let browserActive = $derived(store.activeBrowserState.active);
  let browserErrorCount = $derived(
    store.activeBrowserState.consoleErrorCount + store.activeBrowserState.networkErrorCount,
  );

  interface LauncherAction {
    id: string;
    label: string;
    subtitle: string;
    hint: string;
    run: () => void;
  }

  let launcherActions = $derived.by<LauncherAction[]>(() => [
    {
      id: "terminal",
      label: "Terminal",
      subtitle: "Interactive shell session inside an isolated PTY",
      hint: "Ctrl+`",
      run: () => void store.openTerminalTab({ forceNew: true }),
    },
    {
      id: "browser",
      label: "Browser",
      subtitle: "Live preview, DOM snapshot, console & network inspector",
      hint: browserActive
        ? browserErrorCount > 0
          ? `${browserErrorCount} err · Active`
          : "Active"
        : "Idle",
      run: () => store.openBrowserTab(),
    },
    {
      id: "mission_control",
      label: "Mission Control",
      subtitle: "Launch multi-agent DAG runs, approve plans, and inspect slots",
      hint:
        orchCount > 0
          ? `${orchCount} run${orchCount === 1 ? "" : "s"}`
          : `${store.slotUtilization.local_in_use}/${store.slotUtilization.local_max} local`,
      run: () => store.openMissionControl(),
    },
    {
      id: "artifacts",
      label: "Artifacts",
      subtitle: "Review versioned plans, reports, and inline comments",
      hint: artCount > 0 ? `${artCount}` : "Empty",
      run: () => store.openArtifactTab(),
    },
    {
      id: "review",
      label: "Review",
      subtitle: "Inspect diffs, stage hunks, and commit changes",
      hint:
        diagErrors > 0
          ? `${diagErrors} err · ${diffCount} changed`
          : diffCount > 0
            ? `${diffCount} changed`
            : "Clean",
      run: () => store.openDiffReview(),
    },
    {
      id: "open_file",
      label: "Open File",
      subtitle: "Fuzzy-find and read any workspace file",
      hint: "Ctrl+P",
      run: () => store.openQuickOpen(),
    },
    {
      id: "checkpoints",
      label: "Checkpoints",
      subtitle: "Browse snapshots and rewind code or chat",
      hint: `${cpCount}`,
      run: () => store.openCheckpoints(),
    },
    {
      id: "side_question",
      label: "Side Question",
      subtitle: "Ask a side question without touching the main KV prefix",
      hint: "Isolated",
      run: () => store.openSideQuestion(),
    },
    {
      id: "hardware",
      label: "Hardware & Runtime",
      subtitle: "CPU/GPU telemetry, sidecar runtime, and diagnostics",
      hint:
        diagTotal > 0
          ? `${diagErrors} err · ${diagWarnings} warn`
          : (store.runtimeStatus?.state ?? "stopped"),
      run: () => store.openHardwareTab(),
    },
  ]);

  let filteredActions = $derived.by(() => {
    const q = launcherQuery.trim().toLowerCase();
    if (!q) return launcherActions;
    return launcherActions.filter(
      (a) =>
        a.label.toLowerCase().includes(q) ||
        a.subtitle.toLowerCase().includes(q) ||
        a.hint.toLowerCase().includes(q),
    );
  });

  let matchingFiles = $derived.by(() => {
    const q = launcherQuery.trim().toLowerCase();
    if (!q) return [];
    return store.workspaceFiles
      .filter((f) => f.path.toLowerCase().includes(q))
      .slice(0, 6);
  });

  let detectedUrl = $derived.by<string | null>(() => {
    const q = launcherQuery.trim();
    if (!q) return null;
    if (isExplicitUrl(q)) {
      return normalizeBrowserUrl(q);
    }
    if (matchingFiles.length === 0 && looksLikeUrlOrDomain(q)) {
      return normalizeBrowserUrl(q);
    }
    return null;
  });

  let webSearchUrl = $derived.by<string | null>(() => {
    const q = launcherQuery.trim();
    if (!q || detectedUrl || matchingFiles.length > 0 || filteredActions.length > 0) {
      return null;
    }
    return normalizeBrowserUrl(q);
  });

  let filteredTasks = $derived.by(() => {
    const q = launcherQuery.trim().toLowerCase();
    if (!q) return store.backgroundTasks;
    return store.backgroundTasks.filter(
      (t) =>
        t.title.toLowerCase().includes(q) ||
        t.kind.toLowerCase().includes(q) ||
        (t.detail && t.detail.toLowerCase().includes(q)),
    );
  });

  function tabBadgeCount(tab: WorkbenchTab): number | null {
    if (tab.kind === "review" && diffCount > 0) return diffCount;
    if (tab.kind === "checkpoints" && cpCount > 0) return cpCount;
    if (tab.kind === "mission_control" && orchCount > 0) return orchCount;
    if (tab.kind === "artifact" && !tab.artifactId && artCount > 0) return artCount;
    return null;
  }

  function handleLauncherSearchInput(): void {
    if (launcherQuery.trim().length > 0 && store.workspaceFiles.length === 0) {
      void store.refreshWorkspaceFiles();
    }
  }
</script>

<aside
  class="workbench"
  class:expanded={store.workbenchExpanded}
  style={store.workbenchExpanded ? "" : widthStyle}
>
  <div class="wb-header">
    <div class="tab-strip" role="tablist" aria-label="Workbench tabs">
      {#each store.workbenchTabs as tab (tab.id)}
        {@const active = tab.id === activeTab.id}
        {@const count = tabBadgeCount(tab)}
        <div
          class="wb-tab"
          class:active
          role="tab"
          aria-selected={active}
          tabindex={0}
          onclick={() => store.selectWorkbenchTab(tab.id)}
          onkeydown={(e) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              store.selectWorkbenchTab(tab.id);
            }
          }}
          onauxclick={(e) => {
            if (e.button === 1) {
              e.preventDefault();
              store.closeWorkbenchTab(tab.id);
            }
          }}
        >
          {#if tab.kind === "file" && tab.filePath}
            {@const fb = getFileBadge(tab.filePath)}
            <span class="tab-dot" style={`background: ${fb.color}`}></span>
          {:else if tab.kind === "review"}
            <span class="tab-kind mono">±</span>
          {:else if tab.kind === "side_question"}
            <span class="tab-kind mono">?</span>
          {:else if tab.kind === "checkpoints"}
            <span class="tab-kind mono">↺</span>
          {:else if tab.kind === "hardware"}
            <span class="tab-kind mono">◈</span>
          {:else if tab.kind === "terminal"}
            <span class="tab-kind mono">&gt;_</span>
          {:else if tab.kind === "mission_control"}
            <span class="tab-kind mono">⌘</span>
          {:else if tab.kind === "artifact"}
            <span class="tab-kind mono">§</span>
          {:else if tab.kind === "browser"}
            <span class="tab-kind mono">◎</span>
          {/if}

          <span class="tab-title" title={tab.filePath ?? tab.title}>{tab.title}</span>

          {#if count !== null}
            <span class="tab-count mono">{count}</span>
          {/if}

          {#if tab.kind === "browser" && browserActive}
            {#if browserErrorCount > 0}
              <span
                class="tab-diag err mono"
                title={`${browserErrorCount} browser console/network error${browserErrorCount === 1 ? "" : "s"}`}
              >
                ● {browserErrorCount}
              </span>
            {:else}
              <span class="tab-dot browser-active" title="Browser session active"></span>
            {/if}
          {/if}

          {#if tab.kind === "review" && diagTotal > 0}
            <span
              class="tab-diag mono"
              class:err={diagErrors > 0}
              class:warn={diagErrors === 0 && diagWarnings > 0}
              title={`${diagErrors} errors, ${diagWarnings} warnings`}
            >
              ● {diagErrors > 0 ? diagErrors : diagWarnings}
            </span>
          {/if}

          {#if store.workbenchTabs.length > 1 || tab.kind !== "launcher"}
            <button
              type="button"
              class="tab-close"
              title="Close tab"
              aria-label={`Close ${tab.title}`}
              onclick={(e) => {
                e.stopPropagation();
                store.closeWorkbenchTab(tab.id);
              }}
            >
              ×
            </button>
          {/if}
        </div>
      {/each}

      <button
        type="button"
        class="new-tab-btn"
        title="Open Workbench Launcher tab"
        aria-label="New Workbench tab"
        onclick={() => store.openNewLauncherTab()}
      >
        +
      </button>
      <button
        type="button"
        class="new-term-btn mono"
        title="New Terminal tab (Ctrl+`)"
        aria-label="New Terminal tab"
        onclick={() => void store.openTerminalTab({ forceNew: true })}
      >
        &gt;_
      </button>
    </div>

    <div class="wb-controls">
      <button
        type="button"
        class="wb-ctrl-btn"
        class:active={store.workbenchExpanded}
        title={store.workbenchExpanded ? "Restore split view" : "Fullscreen expand"}
        aria-label={store.workbenchExpanded ? "Restore split view" : "Fullscreen expand"}
        onclick={() => store.toggleWorkbenchExpanded()}
      >
        {#if store.workbenchExpanded}
          <svg width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
            <path
              d="M6 2.5V6H2.5M10 2.5V6H13.5M6 13.5V10H2.5M10 13.5V10H13.5"
              stroke="currentColor"
              stroke-width="1.35"
              stroke-linecap="round"
              stroke-linejoin="round"
            />
          </svg>
        {:else}
          <svg width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
            <path
              d="M2.5 6V2.5H6M13.5 6V2.5H10M2.5 10V13.5H6M13.5 10V13.5H10"
              stroke="currentColor"
              stroke-width="1.35"
              stroke-linecap="round"
              stroke-linejoin="round"
            />
          </svg>
        {/if}
      </button>

      <button
        type="button"
        class="wb-ctrl-btn"
        title="Close Workbench pane (Ctrl+I)"
        aria-label="Close Workbench pane"
        onclick={() => store.closeWorkbench()}
      >
        <svg width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <path
            d="M4 4L12 12M12 4L4 12"
            stroke="currentColor"
            stroke-width="1.4"
            stroke-linecap="round"
          />
        </svg>
      </button>
    </div>
  </div>

  <div class="wb-body">
    {#if activeTab.kind === "review"}
      <DiffViewer />
    {:else if activeTab.kind === "file"}
      <FileViewerTab
        filePath={activeTab.filePath ?? ""}
        targetLine={activeTab.targetLine}
        targetLineSeq={activeTab.targetLineSeq}
      />
    {:else if activeTab.kind === "side_question"}
      <SideQuestionTab tabId={activeTab.id} />
    {:else if activeTab.kind === "checkpoints"}
      <CheckpointsPanel />
    {:else if activeTab.kind === "hardware"}
      <HardwarePanel />
    {:else if activeTab.kind === "terminal" && activeTab.terminalId}
      {#key activeTab.terminalId}
        <TerminalView terminalId={activeTab.terminalId} />
      {/key}
    {:else if activeTab.kind === "mission_control"}
      <MissionControlTab runId={activeTab.runId} />
    {:else if activeTab.kind === "artifact"}
      <ArtifactViewerTab artifactId={activeTab.artifactId} />
    {:else if activeTab.kind === "browser"}
      <BrowserTab />
    {:else}
      <div class="launcher-scroll">
        <div class="launcher-center">
          <div class="launcher-head">
            <div class="launcher-title">Workbench</div>
            <div class="launcher-sub">
              Review diffs, inspect project files, track background tasks, or ask a side question.
            </div>
          </div>

          <div class="launcher-search">
            <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
              <circle cx="7" cy="7" r="4.5" stroke="currentColor" stroke-width="1.3" />
              <path
                d="M10.5 10.5L13.5 13.5"
                stroke="currentColor"
                stroke-width="1.3"
                stroke-linecap="round"
              />
            </svg>
            <input
              type="text"
              bind:value={launcherQuery}
              placeholder="Search or enter a URL"
              aria-label="Search or enter a URL"
              oninput={handleLauncherSearchInput}
              onkeydown={(e) => {
                if (e.key === "Enter") {
                  if (detectedUrl) {
                    e.preventDefault();
                    const target = detectedUrl;
                    launcherQuery = "";
                    store.openBrowserTab(target);
                  } else if (matchingFiles.length > 0) {
                    store.openFileTab(matchingFiles[0].path);
                  } else if (filteredActions.length > 0) {
                    filteredActions[0].run();
                  } else if (webSearchUrl) {
                    e.preventDefault();
                    const target = webSearchUrl;
                    launcherQuery = "";
                    store.openBrowserTab(target);
                  }
                }
              }}
            />
          </div>

          {#if detectedUrl}
            <div class="launcher-section">
              <div class="section-label">Browser</div>
              <div class="action-card">
                <button
                  type="button"
                  class="launcher-row"
                  onclick={() => {
                    const target = detectedUrl;
                    if (!target) return;
                    launcherQuery = "";
                    store.openBrowserTab(target);
                  }}
                >
                  <div class="row-left">
                    <span class="tab-kind mono">◎</span>
                    <span class="row-title">Open in Browser</span>
                    <span class="row-sub mono">{detectedUrl}</span>
                  </div>
                  <span class="row-hint mono">Enter</span>
                </button>
              </div>
            </div>
          {:else if webSearchUrl}
            <div class="launcher-section">
              <div class="section-label">Browser</div>
              <div class="action-card">
                <button
                  type="button"
                  class="launcher-row"
                  onclick={() => {
                    const target = webSearchUrl;
                    if (!target) return;
                    launcherQuery = "";
                    store.openBrowserTab(target);
                  }}
                >
                  <div class="row-left">
                    <span class="tab-kind mono">◎</span>
                    <span class="row-title">Search in Browser</span>
                    <span class="row-sub mono">{launcherQuery.trim()}</span>
                  </div>
                  <span class="row-hint mono">Enter</span>
                </button>
              </div>
            </div>
          {/if}

          {#if matchingFiles.length > 0}
            <div class="launcher-section">
              <div class="section-label">Matching Files</div>
              <div class="action-card">
                {#each matchingFiles as mf (mf.path)}
                  {@const p = splitFilePath(mf.path)}
                  {@const fb = getFileBadge(mf.path)}
                  <button
                    type="button"
                    class="launcher-row"
                    onclick={() => store.openFileTab(mf.path)}
                  >
                    <div class="row-left">
                      <span class="file-dot" style={`background: ${fb.color}`}></span>
                      <span class="row-title mono">{p.base}</span>
                      {#if p.dir}
                        <span class="row-sub mono">{p.dir}</span>
                      {/if}
                    </div>
                    <span class="row-hint mono">Open</span>
                  </button>
                {/each}
              </div>
            </div>
          {/if}

          <div class="launcher-section">
            <div class="section-label">Actions</div>
            <div class="action-card">
              {#if filteredActions.length === 0}
                <div class="empty-block">No matching actions.</div>
              {:else}
                {#each filteredActions as act (act.id)}
                  <button type="button" class="launcher-row" onclick={act.run}>
                    <div class="row-left-col">
                      <span class="row-title">{act.label}</span>
                      <span class="row-sub">{act.subtitle}</span>
                    </div>
                    <span class="row-hint mono">{act.hint}</span>
                  </button>
                {/each}
              {/if}
            </div>
          </div>

          {#if store.diagnostics.length > 0}
            <div class="launcher-section">
              <ProblemsList title="Problems" defaultExpanded={false} compact={true} />
            </div>
          {/if}

          <div class="launcher-section">
            <div class="section-head-row">
              <span class="section-label">Background Tasks</span>
              <span class="task-count mono">{filteredTasks.length}</span>
            </div>

            <div class="tasks-list">
              {#if filteredTasks.length === 0}
                <div class="empty-block">No active or recent background tasks.</div>
              {:else}
                {#each filteredTasks as task (task.id)}
                  <div class="task-row">
                    <span
                      class="task-dot"
                      class:running={task.status === "running"}
                      class:ok={task.status === "ok"}
                      class:err={task.status === "error"}
                    ></span>
                    <div class="task-body">
                      <div class="task-top">
                        {#if task.kind === "orchestrator" && task.runId}
                          <button
                            type="button"
                            class="task-link mono"
                            onclick={() => store.openMissionControl(task.runId)}
                          >
                            {task.title}
                          </button>
                        {:else}
                          <span class="task-name mono">{task.title}</span>
                        {/if}
                        {#if task.cancellableId}
                          <button
                            type="button"
                            class="task-cancel mono"
                            onclick={() => {
                              if (task.kind === "orchestrator") {
                                void store.cancelRun(task.cancellableId ?? "");
                              } else {
                                void store.cancelDownload(task.cancellableId ?? "");
                              }
                            }}
                          >
                            Cancel
                          </button>
                        {:else}
                          <span class="task-kind mono">{task.kind}</span>
                        {/if}
                      </div>
                      {#if task.detail}
                        <div class="task-detail">{task.detail}</div>
                      {/if}
                      {#if task.progressPct !== null && task.progressPct !== undefined}
                        <div class="task-bar">
                          <div class="task-fill" style={`width: ${task.progressPct}%`}></div>
                        </div>
                      {/if}
                    </div>
                  </div>
                {/each}
              {/if}
            </div>
          </div>
        </div>
      </div>
    {/if}
  </div>
</aside>

<style>
  .workbench {
    min-width: 380px;
    flex-shrink: 0;
    background: var(--bg-canvas);
    border: 1px solid var(--border-canvas);
    border-radius: var(--radius-lg);
    margin: 0 8px 8px 0;
    display: flex;
    flex-direction: column;
    min-height: 0;
    overflow: hidden;
  }

  .workbench.expanded {
    flex: 1;
    width: auto !important;
    min-width: 0;
    margin-left: 8px;
  }

  .wb-header {
    height: 38px;
    padding: 0 6px;
    background: var(--bg-chrome);
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-shrink: 0;
  }

  .tab-strip {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 3px;
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
  }

  .tab-strip::-webkit-scrollbar {
    display: none;
  }

  .wb-tab {
    height: 27px;
    max-width: 190px;
    padding: 0 8px 0 9px;
    border-radius: 6px;
    border: 1px solid transparent;
    background: transparent;
    color: var(--text-muted);
    font-size: 11.5px;
    font-weight: 500;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
    flex-shrink: 0;
    transition: background-color 110ms ease, color 110ms ease, border-color 110ms ease;
  }

  .wb-tab:hover {
    background: var(--bg-hover);
    color: var(--text-secondary);
  }

  .wb-tab.active {
    background: var(--bg-surface);
    border-color: var(--border-subtle);
    color: var(--text-primary);
  }

  .tab-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    flex-shrink: 0;
  }

  .tab-dot.browser-active {
    background: var(--text-primary);
  }

  .tab-kind {
    font-size: 11px;
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .wb-tab.active .tab-kind {
    color: var(--text-secondary);
  }

  .tab-title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tab-count {
    font-size: 10px;
    padding: 0 5px;
    border-radius: 999px;
    background: var(--bg-chrome);
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .tab-diag {
    font-size: 10px;
    padding: 0 5px;
    border-radius: 999px;
    background: var(--bg-chrome);
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .tab-diag.err {
    background: var(--status-err-bg);
    color: var(--status-err);
  }

  .tab-diag.warn {
    background: var(--status-warn-bg);
    color: var(--status-warn);
  }

  .tab-close {
    width: 16px;
    height: 16px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-muted);
    font-size: 13px;
    line-height: 1;
    display: grid;
    place-items: center;
    padding: 0;
    flex-shrink: 0;
  }

  .tab-close:hover {
    background: var(--bg-elevated);
    color: var(--text-primary);
  }

  .new-tab-btn {
    width: 24px;
    height: 24px;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--text-muted);
    font-size: 15px;
    line-height: 1;
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }

  .new-tab-btn:hover,
  .new-term-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .new-term-btn {
    height: 24px;
    padding: 0 6px;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--text-muted);
    font-size: 11px;
    line-height: 1;
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }

  .wb-controls {
    display: flex;
    align-items: center;
    gap: 3px;
    flex-shrink: 0;
  }

  .wb-ctrl-btn {
    width: 26px;
    height: 26px;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--text-muted);
    display: grid;
    place-items: center;
  }

  .wb-ctrl-btn:hover,
  .wb-ctrl-btn.active {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .wb-body {
    flex: 1;
    min-height: 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }

  /* Centered obsidian launcher */
  .launcher-scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 28px 20px;
    display: flex;
    justify-content: center;
    align-items: flex-start;
  }

  .launcher-center {
    width: 100%;
    max-width: 480px;
    display: flex;
    flex-direction: column;
    gap: 18px;
  }

  .launcher-head {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .launcher-title {
    font-size: 16px;
    font-weight: 600;
    letter-spacing: -0.015em;
    color: var(--text-primary);
  }

  .launcher-sub {
    font-size: 12.5px;
    color: var(--text-muted);
  }

  .launcher-search {
    height: 38px;
    padding: 0 12px;
    border-radius: var(--radius-md);
    background: var(--bg-surface);
    border: 1px solid var(--border-strong);
    display: flex;
    align-items: center;
    gap: 9px;
    color: var(--text-muted);
  }

  .launcher-search input {
    flex: 1;
    min-width: 0;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 13px;
    outline: none;
  }

  .launcher-search input::placeholder {
    color: var(--text-muted);
  }

  .launcher-section {
    display: flex;
    flex-direction: column;
    gap: 7px;
  }

  .section-head-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .section-label {
    padding: 0 2px;
    font-size: 11px;
    font-weight: 600;
    color: var(--text-muted);
  }

  .task-count {
    font-size: 11px;
    color: var(--text-muted);
  }

  .action-card {
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    padding: 4px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .launcher-row {
    padding: 8px 10px;
    border: none;
    border-radius: 7px;
    background: transparent;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    text-align: left;
    transition: background-color 110ms ease;
  }

  .launcher-row:hover {
    background: var(--bg-hover);
  }

  .row-left {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    flex: 1;
  }

  .row-left-col {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
    flex: 1;
  }

  .file-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    flex-shrink: 0;
  }

  .row-title {
    font-size: 12.5px;
    font-weight: 500;
    color: var(--text-primary);
  }

  .row-sub {
    font-size: 11px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .row-hint {
    font-size: 10.5px;
    padding: 2px 7px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .tasks-list {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .empty-block {
    padding: 12px 10px;
    font-size: 12px;
    color: var(--text-muted);
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
  }

  .action-card .empty-block {
    border: none;
    background: transparent;
  }

  .task-row {
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    display: flex;
    align-items: flex-start;
    gap: 9px;
  }

  .task-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    margin-top: 5px;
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

  .task-body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .task-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .task-name,
  .task-link {
    font-size: 12px;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .task-link {
    border: none;
    background: transparent;
    padding: 0;
    text-align: left;
  }

  .task-link:hover {
    text-decoration: underline;
  }

  .task-kind {
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .task-cancel {
    border: 1px solid var(--border-subtle);
    border-radius: 4px;
    background: var(--bg-chrome);
    color: var(--text-secondary);
    font-size: 10.5px;
    padding: 1px 6px;
  }

  .task-cancel:hover {
    color: var(--text-primary);
    border-color: var(--border-strong);
  }

  .task-detail {
    font-size: 11px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .task-bar {
    height: 3px;
    border-radius: 999px;
    background: var(--bg-chrome);
    overflow: hidden;
  }

  .task-fill {
    height: 100%;
    background: var(--cta-bg);
  }
</style>
