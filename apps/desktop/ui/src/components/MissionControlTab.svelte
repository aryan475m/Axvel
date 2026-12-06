<script lang="ts">
  import { store } from "../lib/store.svelte";
  import type {
    OrchestrationRunStatus,
    OrchestratorRole,
    TaskNodeDto,
    TaskNodeStatus,
  } from "../lib/types";

  interface Props {
    runId?: string;
  }

  let { runId }: Props = $props();

  let goalInput = $state("");
  let requireApproval = $state(true);
  let feedbackOpen = $state(false);
  let feedbackText = $state("");

  let activeRunId = $derived(
    store.selectedRunId ?? runId ?? store.orchestrationRuns[0]?.id ?? null,
  );

  let activeDetail = $derived(
    activeRunId ? (store.orchestrationDetails[activeRunId] ?? null) : null,
  );

  let activeRun = $derived(
    activeDetail?.run ??
      store.orchestrationRuns.find((r) => r.id === activeRunId) ??
      null,
  );

  $effect(() => {
    if (activeRunId && !store.orchestrationDetails[activeRunId] && store.connection.connected) {
      void store.refreshOrchestrationDetail(activeRunId);
    }
  });

  interface StageGroup {
    stage: number;
    nodes: TaskNodeDto[];
  }

  let stages = $derived.by<StageGroup[]>(() => {
    const nodes = activeDetail?.nodes ?? [];
    if (nodes.length === 0) return [];
    const byId = new Map<string, TaskNodeDto>();
    for (const n of nodes) byId.set(n.id, n);

    const memo = new Map<string, number>();
    const visiting = new Set<string>();
    const depthOf = (id: string): number => {
      const cached = memo.get(id);
      if (cached !== undefined) return cached;
      if (visiting.has(id)) return 0;
      visiting.add(id);
      const node = byId.get(id);
      if (!node || node.deps.length === 0) {
        visiting.delete(id);
        memo.set(id, 0);
        return 0;
      }
      let maxDep = 0;
      for (const dep of node.deps) {
        if (byId.has(dep)) {
          maxDep = Math.max(maxDep, depthOf(dep) + 1);
        }
      }
      visiting.delete(id);
      memo.set(id, maxDep);
      return maxDep;
    };

    const grouped = new Map<number, TaskNodeDto[]>();
    for (const n of nodes) {
      const d = depthOf(n.id);
      const bucket = grouped.get(d);
      if (bucket) {
        bucket.push(n);
      } else {
        grouped.set(d, [n]);
      }
    }

    return Array.from(grouped.entries())
      .sort((a, b) => a[0] - b[0])
      .map(([stage, stageNodes]) => ({ stage, nodes: stageNodes }));
  });

  function roleLabel(role: OrchestratorRole): string {
    switch (role) {
      case "planner":
        return "Planner";
      case "coder":
        return "Coder";
      case "reviewer":
        return "Reviewer";
      case "debugger":
        return "Debugger";
    }
  }

  function statusLabel(status: OrchestrationRunStatus | TaskNodeStatus): string {
    return status.replace(/_/g, " ");
  }

  function isActiveStatus(status: OrchestrationRunStatus): boolean {
    return status === "planning" || status === "running" || status === "waiting_approval";
  }

  function isRetryableNode(status: TaskNodeStatus): boolean {
    return status === "failed" || status === "interrupted" || status === "canceled";
  }

  async function handleLaunch(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    const clean = goalInput.trim();
    if (!clean) return;
    goalInput = "";
    await store.startOrchestrationRun(clean, !requireApproval);
  }

  async function handleRequestChanges(): Promise<void> {
    if (!activeRun || !feedbackText.trim()) return;
    const fb = feedbackText.trim();
    feedbackText = "";
    feedbackOpen = false;
    await store.requestPlanChanges(activeRun.id, fb);
  }
</script>

<div class="mc-root">
  <header class="mc-header">
    <div class="mc-title-wrap">
      <span class="mc-title">Mission Control</span>
      <span
        class="slots-pill mono"
        class:active={store.slotUtilization.local_in_use > 0 || store.slotUtilization.cloud_in_use > 0}
        title="Active inference semaphore utilization across local and cloud pools"
      >
        Slots: {store.slotUtilization.local_in_use}/{store.slotUtilization.local_max} local ·
        {store.slotUtilization.cloud_in_use}/{store.slotUtilization.cloud_max} cloud
      </span>
    </div>

    <button
      type="button"
      class="ghost-btn mono"
      disabled={!store.connection.connected}
      onclick={() => void store.refreshOrchestrations()}
    >
      ↻ Refresh
    </button>
  </header>

  <div class="mc-scroll">
    <form class="launcher-card" onsubmit={handleLaunch}>
      <div class="launcher-row">
        <input
          type="text"
          class="goal-input"
          bind:value={goalInput}
          placeholder="Describe a multi-step engineering goal to orchestrate…"
          disabled={!store.connection.connected || !store.activeWorkspace || store.orchestrationBusy}
        />
        <button
          type="submit"
          class="primary-cta"
          disabled={
            !store.connection.connected ||
            !store.activeWorkspace ||
            !goalInput.trim() ||
            store.orchestrationBusy
          }
        >
          {store.orchestrationBusy ? "Starting…" : "Launch"}
        </button>
      </div>
      <label class="approval-toggle">
        <input type="checkbox" bind:checked={requireApproval} />
        <span>Require plan approval before executing DAG</span>
      </label>
    </form>

    {#if store.orchestrationRuns.length > 0}
      <div class="run-strip" role="list" aria-label="Orchestration runs">
        {#each store.orchestrationRuns as r (r.id)}
          <button
            type="button"
            class="run-chip"
            class:selected={r.id === activeRunId}
            onclick={() => {
              store.selectedRunId = r.id;
              void store.refreshOrchestrationDetail(r.id);
            }}
          >
            <span
              class="dot"
              class:running={r.status === "planning" || r.status === "running"}
              class:warn={r.status === "waiting_approval"}
              class:ok={r.status === "completed"}
              class:err={r.status === "failed" || r.status === "interrupted"}
            ></span>
            <span class="run-chip-title">{r.goal}</span>
          </button>
        {/each}
      </div>
    {/if}

    {#if activeRun}
      <section class="run-card">
        <div class="run-top">
          <div class="run-meta">
            <span class="run-id mono">{activeRun.id}</span>
            <span
              class="status-pill mono"
              class:ok={activeRun.status === "completed"}
              class:warn={activeRun.status === "waiting_approval"}
              class:err={activeRun.status === "failed" || activeRun.status === "interrupted"}
            >
              {statusLabel(activeRun.status)}
            </span>
          </div>

          <div class="run-actions">
            {#if activeRun.plan_artifact_id}
              <button
                type="button"
                class="ghost-btn"
                onclick={() => store.openArtifactTab(activeRun.plan_artifact_id ?? undefined, "Plan")}
              >
                View Plan
              </button>
            {/if}

            {#if activeRun.status === "waiting_approval"}
              <button
                type="button"
                class="primary-cta"
                onclick={() => void store.approvePlan(activeRun.id)}
              >
                Approve Plan
              </button>
              <button
                type="button"
                class="ghost-btn"
                onclick={() => {
                  feedbackOpen = !feedbackOpen;
                }}
              >
                Request Changes
              </button>
            {/if}

            {#if isActiveStatus(activeRun.status)}
              <button
                type="button"
                class="danger-btn"
                onclick={() => void store.cancelRun(activeRun.id)}
              >
                Cancel
              </button>
            {/if}
          </div>
        </div>

        <div class="run-goal">{activeRun.goal}</div>

        {#if activeRun.error}
          <div class="run-error mono">{activeRun.error}</div>
        {/if}

        {#if feedbackOpen && activeRun.status === "waiting_approval"}
          <div class="feedback-box">
            <textarea
              rows="2"
              bind:value={feedbackText}
              placeholder="Explain what should change in the plan (unresolved artifact comments are also included)…"
            ></textarea>
            <div class="feedback-actions">
              <button
                type="button"
                class="ghost-btn"
                onclick={() => {
                  feedbackOpen = false;
                }}
              >
                Dismiss
              </button>
              <button
                type="button"
                class="primary-cta"
                disabled={!feedbackText.trim()}
                onclick={() => void handleRequestChanges()}
              >
                Revise Plan
              </button>
            </div>
          </div>
        {/if}

        {#if stages.length > 0}
          <div class="dag-stages">
            {#each stages as group (group.stage)}
              <div class="stage-block">
                <div class="stage-label mono">Stage {group.stage + 1}</div>
                <div class="stage-nodes">
                  {#each group.nodes as node (node.id)}
                    <article class="node-card">
                      <div class="node-head">
                        <div class="node-title-row">
                          <span
                            class="dot"
                            class:running={node.status === "running"}
                            class:warn={node.status === "waiting_approval" || node.status === "ready"}
                            class:ok={node.status === "completed"}
                            class:err={node.status === "failed" || node.status === "interrupted"}
                          ></span>
                          <span class="role-badge mono">{roleLabel(node.role)}</span>
                          <span class="node-title">{node.title}</span>
                        </div>

                        <div class="node-right">
                          {#if node.retry_count > 0}
                            <span class="meta-chip mono">
                              retry {node.retry_count}/{node.max_retries}
                            </span>
                          {/if}
                          {#if node.worktree_branch}
                            <span class="meta-chip mono" title={node.worktree_branch}>
                              ⎇ {node.worktree_branch}
                            </span>
                          {/if}
                          <span class="node-status mono">{statusLabel(node.status)}</span>
                          {#if isRetryableNode(node.status)}
                            <button
                              type="button"
                              class="mini-btn"
                              onclick={() => void store.retryNode(activeRun.id, node.id)}
                            >
                              Retry
                            </button>
                          {/if}
                        </div>
                      </div>

                      {#if node.description && node.description !== activeRun.goal}
                        <div class="node-desc">{node.description}</div>
                      {/if}

                      <div class="node-foot">
                        {#if node.deps.length > 0}
                          <span class="deps-text mono">deps: {node.deps.join(", ")}</span>
                        {:else}
                          <span class="deps-text mono">root</span>
                        {/if}

                        {#if node.artifact_ids.length > 0}
                          <div class="art-links">
                            {#each node.artifact_ids as aid (aid)}
                              <button
                                type="button"
                                class="art-chip mono"
                                onclick={() => store.openArtifactTab(aid)}
                              >
                                Artifact {aid.slice(0, 10)}…
                              </button>
                            {/each}
                          </div>
                        {/if}
                      </div>

                      {#if node.output_summary}
                        <div class="node-summary">{node.output_summary}</div>
                      {/if}

                      {#if node.error}
                        <div class="node-error mono">{node.error}</div>
                      {/if}
                    </article>
                  {/each}
                </div>
              </div>
            {/each}
          </div>
        {/if}

        {#if (activeDetail?.artifacts.length ?? 0) > 0}
          <div class="run-artifacts">
            <div class="stage-label mono">Artifacts</div>
            <div class="art-links">
              {#each activeDetail?.artifacts ?? [] as art (art.artifact_id)}
                <button
                  type="button"
                  class="art-chip"
                  onclick={() => store.openArtifactTab(art.artifact_id, art.title)}
                >
                  <span class="mono">{art.kind}</span>
                  <span>{art.title}</span>
                  <span class="mono">v{art.version}</span>
                </button>
              {/each}
            </div>
          </div>
        {/if}
      </section>
    {:else}
      <div class="empty-state">
        No orchestration runs yet. Launch a goal above to generate a Task DAG and reviewable plan.
      </div>
    {/if}
  </div>
</div>

<style>
  .mc-root {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-canvas);
  }

  .mc-header {
    height: 42px;
    padding: 0 14px;
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-shrink: 0;
  }

  .mc-title-wrap {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  .mc-title {
    font-size: 13px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .slots-pill {
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 999px;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    white-space: nowrap;
  }

  .slots-pill.active {
    border-color: var(--border-strong);
    background: var(--bg-elevated);
    color: var(--text-primary);
  }

  .mc-scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .launcher-card {
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    padding: 10px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .launcher-row {
    display: flex;
    gap: 8px;
    align-items: center;
  }

  .goal-input {
    flex: 1;
    min-width: 0;
    height: 32px;
    padding: 0 10px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-strong);
    background: var(--bg-canvas);
    color: var(--text-primary);
    font-size: 12.5px;
    outline: none;
  }

  .goal-input:focus {
    border-color: var(--border-focus);
  }

  .approval-toggle {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 11.5px;
    color: var(--text-secondary);
    cursor: pointer;
    user-select: none;
  }

  .primary-cta {
    height: 30px;
    padding: 0 12px;
    border: none;
    border-radius: var(--radius-sm);
    background: var(--cta-bg);
    color: var(--cta-text);
    font-size: 12px;
    font-weight: 600;
    flex-shrink: 0;
  }

  .primary-cta:hover:not(:disabled) {
    background: var(--cta-hover);
  }

  .primary-cta:disabled {
    opacity: 0.45;
  }

  .ghost-btn,
  .mini-btn,
  .danger-btn {
    height: 28px;
    padding: 0 10px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11.5px;
    flex-shrink: 0;
  }

  .mini-btn {
    height: 22px;
    padding: 0 8px;
    font-size: 11px;
  }

  .ghost-btn:hover:not(:disabled),
  .mini-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .danger-btn {
    border-color: rgba(248, 113, 113, 0.35);
    color: var(--status-err);
  }

  .danger-btn:hover:not(:disabled) {
    background: var(--status-err-bg);
  }

  .run-strip {
    display: flex;
    gap: 6px;
    overflow-x: auto;
    padding-bottom: 2px;
  }

  .run-chip {
    max-width: 240px;
    height: 28px;
    padding: 0 10px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11.5px;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .run-chip.selected {
    border-color: var(--border-strong);
    background: var(--bg-elevated);
    color: var(--text-primary);
  }

  .run-chip-title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .run-card {
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .run-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }

  .run-meta {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .run-id {
    font-size: 11px;
    color: var(--text-muted);
  }

  .status-pill {
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    color: var(--text-secondary);
    text-transform: lowercase;
  }

  .status-pill.ok {
    color: var(--status-ok);
    background: var(--status-ok-bg);
  }

  .status-pill.warn {
    color: var(--status-warn);
    background: var(--status-warn-bg);
  }

  .status-pill.err {
    color: var(--status-err);
    background: var(--status-err-bg);
  }

  .run-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .run-goal {
    font-size: 13px;
    font-weight: 500;
    color: var(--text-primary);
    line-height: 1.45;
  }

  .run-error,
  .node-error {
    padding: 7px 9px;
    border-radius: var(--radius-xs);
    background: var(--status-err-bg);
    border: 1px solid rgba(248, 113, 113, 0.3);
    color: var(--status-err);
    font-size: 11.5px;
    white-space: pre-wrap;
    word-break: break-word;
  }

  .feedback-box {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
  }

  .feedback-box textarea {
    width: 100%;
    resize: vertical;
    padding: 7px 9px;
    border-radius: var(--radius-xs);
    border: 1px solid var(--border-strong);
    background: var(--bg-canvas);
    color: var(--text-primary);
    font-size: 12px;
    outline: none;
  }

  .feedback-actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
  }

  .dag-stages {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .stage-block {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .stage-label {
    font-size: 10.5px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--text-muted);
  }

  .stage-nodes {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .node-card {
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    padding: 9px 10px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .node-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }

  .node-title-row {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
  }

  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--text-muted);
    flex-shrink: 0;
  }

  .dot.running {
    background: var(--text-primary);
    animation: pulse 1.1s ease-in-out infinite;
  }

  .dot.ok {
    background: var(--status-ok);
  }

  .dot.warn {
    background: var(--status-warn);
  }

  .dot.err {
    background: var(--status-err);
  }

  .role-badge {
    font-size: 10.5px;
    padding: 1px 6px;
    border-radius: var(--radius-xs);
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .node-title {
    font-size: 12.5px;
    font-weight: 500;
    color: var(--text-primary);
  }

  .node-right {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .meta-chip {
    font-size: 10.5px;
    padding: 1px 6px;
    border-radius: var(--radius-xs);
    background: var(--bg-surface);
    color: var(--text-muted);
    max-width: 180px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .node-status {
    font-size: 11px;
    color: var(--text-secondary);
  }

  .node-desc {
    font-size: 12px;
    color: var(--text-secondary);
    line-height: 1.45;
  }

  .node-foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }

  .deps-text {
    font-size: 11px;
    color: var(--text-muted);
  }

  .art-links {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .art-chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 3px 8px;
    border-radius: var(--radius-xs);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11px;
  }

  .art-chip:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .node-summary {
    font-size: 11.5px;
    color: var(--text-muted);
    line-height: 1.4;
  }

  .run-artifacts {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding-top: 4px;
    border-top: 1px solid var(--border-subtle);
  }

  .empty-state {
    padding: 28px 16px;
    text-align: center;
    color: var(--text-muted);
    font-size: 12.5px;
    border: 1px dashed var(--border-subtle);
    border-radius: var(--radius-md);
  }

  @keyframes pulse {
    0%,
    100% {
      opacity: 1;
    }
    50% {
      opacity: 0.35;
    }
  }
</style>
