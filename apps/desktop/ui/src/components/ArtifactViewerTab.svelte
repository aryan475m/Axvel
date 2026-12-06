<script lang="ts">
  import { store } from "../lib/store.svelte";
  import type { ArtifactStatus } from "../lib/types";
  import MarkdownView from "./MarkdownView.svelte";

  interface Props {
    artifactId?: string;
  }

  let { artifactId }: Props = $props();

  let selectedArtifactId = $state<string | null>(null);
  let selectedVersion = $state<number | null>(null);
  let commentsOpen = $state(true);
  let commentBody = $state("");
  let commentLineStart = $state("");
  let commentLineEnd = $state("");
  let commentSection = $state("");
  let changeFeedback = $state("");
  let requestChangesOpen = $state(false);

  let effectiveArtifactId = $derived(
    artifactId ?? selectedArtifactId ?? store.artifacts[0]?.artifact_id ?? null,
  );

  let doc = $derived(
    effectiveArtifactId ? (store.artifactDocs[effectiveArtifactId] ?? null) : null,
  );

  let linkedRun = $derived.by(() => {
    if (!doc?.run_id) return null;
    return store.orchestrationRuns.find((r) => r.id === doc.run_id) ?? null;
  });

  let isWaitingPlanArtifact = $derived(
    Boolean(
      doc &&
        linkedRun &&
        linkedRun.status === "waiting_approval" &&
        linkedRun.plan_artifact_id === doc.artifact_id,
    ),
  );

  $effect(() => {
    if (effectiveArtifactId && store.connection.connected) {
      const current = store.artifactDocs[effectiveArtifactId];
      const wantVer = selectedVersion;
      if (!current || (wantVer !== null && current.version !== wantVer)) {
        void store.loadArtifact(effectiveArtifactId, wantVer);
      }
    }
  });

  function formatStatus(s: ArtifactStatus): string {
    return s.replace(/_/g, " ");
  }

  function handleVersionChange(e: Event): void {
    const val = Number((e.target as HTMLSelectElement).value);
    if (!Number.isFinite(val) || !effectiveArtifactId) return;
    selectedVersion = val;
    void store.loadArtifact(effectiveArtifactId, val);
  }

  async function handleApprove(): Promise<void> {
    if (!doc) return;
    if (isWaitingPlanArtifact && linkedRun) {
      await store.approvePlan(linkedRun.id);
      await store.loadArtifact(doc.artifact_id, doc.version);
    } else {
      await store.updateArtifactStatus(doc.artifact_id, "approved");
    }
  }

  async function handleRequestChangesSubmit(): Promise<void> {
    if (!doc) return;
    if (isWaitingPlanArtifact && linkedRun) {
      const fb = changeFeedback.trim();
      if (!fb) return;
      changeFeedback = "";
      requestChangesOpen = false;
      await store.requestPlanChanges(linkedRun.id, fb);
      await store.loadArtifact(doc.artifact_id);
    } else {
      await store.updateArtifactStatus(doc.artifact_id, "changes_requested");
      requestChangesOpen = false;
    }
  }

  async function handleAddComment(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!doc || !commentBody.trim()) return;
    const ls = commentLineStart.trim() ? Number(commentLineStart.trim()) : null;
    const le = commentLineEnd.trim() ? Number(commentLineEnd.trim()) : null;
    const body = commentBody.trim();
    const sec = commentSection.trim() || null;

    commentBody = "";
    commentLineStart = "";
    commentLineEnd = "";
    commentSection = "";

    await store.addArtifactComment({
      artifactId: doc.artifact_id,
      version: doc.version,
      lineStart: ls !== null && Number.isFinite(ls) && ls > 0 ? ls : null,
      lineEnd: le !== null && Number.isFinite(le) && le > 0 ? le : null,
      section: sec,
      body,
    });
  }
</script>

<div class="av-root">
  {#if !artifactId}
    <div class="av-picker">
      <span class="picker-label mono">Artifacts</span>
      {#if store.artifacts.length === 0}
        <span class="picker-empty">No artifacts recorded yet.</span>
      {:else}
        <div class="picker-strip">
          {#each store.artifacts as art (art.artifact_id)}
            <button
              type="button"
              class="picker-chip"
              class:selected={art.artifact_id === effectiveArtifactId}
              onclick={() => {
                selectedArtifactId = art.artifact_id;
                selectedVersion = null;
                void store.loadArtifact(art.artifact_id);
              }}
            >
              <span class="mono">{art.kind}</span>
              <span class="picker-title">{art.title}</span>
              <span class="mono">v{art.version}</span>
            </button>
          {/each}
        </div>
      {/if}
    </div>
  {/if}

  {#if doc}
    <header class="av-header">
      <div class="av-head-left">
        <span class="kind-badge mono">{doc.kind}</span>
        <span class="av-title" title={doc.title}>{doc.title}</span>
        <select
          class="version-select mono"
          aria-label="Artifact version"
          value={doc.version}
          onchange={handleVersionChange}
        >
          {#each doc.versions as v (v.version)}
            <option value={v.version}>v{v.version}</option>
          {/each}
        </select>
        <span
          class="status-pill mono"
          class:ok={doc.status === "approved"}
          class:warn={doc.status === "pending_review"}
          class:err={doc.status === "changes_requested"}
        >
          {formatStatus(doc.status)}
        </span>
      </div>

      <div class="av-actions">
        <button type="button" class="primary-cta" onclick={() => void handleApprove()}>
          Approve
        </button>
        <button
          type="button"
          class="ghost-btn"
          onclick={() => {
            if (isWaitingPlanArtifact) {
              requestChangesOpen = !requestChangesOpen;
            } else {
              void handleRequestChangesSubmit();
            }
          }}
        >
          Request Changes
        </button>
      </div>
    </header>

    {#if requestChangesOpen && isWaitingPlanArtifact}
      <div class="revise-bar">
        <input
          type="text"
          bind:value={changeFeedback}
          placeholder="Revision instructions for Planner v{doc.latest_version + 1}…"
          onkeydown={(e) => {
            if (e.key === "Enter") void handleRequestChangesSubmit();
          }}
        />
        <button
          type="button"
          class="primary-cta"
          disabled={!changeFeedback.trim()}
          onclick={() => void handleRequestChangesSubmit()}
        >
          Revise
        </button>
      </div>
    {/if}

    <div class="av-scroll">
      <div class="av-markdown">
        <MarkdownView content={doc.content} />
      </div>

      <section class="comments-panel">
        <button
          type="button"
          class="comments-toggle"
          onclick={() => {
            commentsOpen = !commentsOpen;
          }}
        >
          <span class="comments-title">
            Inline Comments ({doc.comments.length})
          </span>
          <span class="mono">{commentsOpen ? "▾" : "▸"}</span>
        </button>

        {#if commentsOpen}
          <form class="comment-form" onsubmit={handleAddComment}>
            <div class="anchor-row">
              <input
                type="number"
                min="1"
                class="anchor-num mono"
                bind:value={commentLineStart}
                placeholder="Line start"
              />
              <input
                type="number"
                min="1"
                class="anchor-num mono"
                bind:value={commentLineEnd}
                placeholder="Line end"
              />
              <input
                type="text"
                class="anchor-sec"
                bind:value={commentSection}
                placeholder="Section (optional)"
              />
            </div>
            <div class="comment-input-row">
              <textarea
                rows="2"
                bind:value={commentBody}
                placeholder="Add inline review feedback…"
              ></textarea>
              <button type="submit" class="primary-cta" disabled={!commentBody.trim()}>
                Comment
              </button>
            </div>
          </form>

          {#if doc.comments.length === 0}
            <div class="comments-empty">No comments on v{doc.version}.</div>
          {:else}
            <div class="comments-list">
              {#each doc.comments as c (c.comment_id)}
                <div class="comment-item" class:resolved={c.resolved}>
                  <div class="comment-meta">
                    <div class="comment-anchor mono">
                      <span>{c.author}</span>
                      {#if c.line_start}
                        <span>
                          · L{c.line_start}{c.line_end && c.line_end !== c.line_start
                            ? `-${c.line_end}`
                            : ""}
                        </span>
                      {/if}
                      {#if c.section}
                        <span>· {c.section}</span>
                      {/if}
                    </div>
                    <button
                      type="button"
                      class="mini-btn"
                      onclick={() =>
                        void store.toggleArtifactCommentResolved(
                          doc.artifact_id,
                          c.comment_id,
                          !c.resolved,
                          doc.version,
                        )}
                    >
                      {c.resolved ? "Reopen" : "Resolve"}
                    </button>
                  </div>
                  <div class="comment-body">{c.body}</div>
                </div>
              {/each}
            </div>
          {/if}
        {/if}
      </section>
    </div>
  {:else}
    <div class="av-empty">Select or generate an artifact to review its content and comments.</div>
  {/if}
</div>

<style>
  .av-root {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-canvas);
  }

  .av-picker {
    padding: 8px 12px;
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .picker-label {
    font-size: 11px;
    color: var(--text-muted);
  }

  .picker-empty {
    font-size: 12px;
    color: var(--text-muted);
  }

  .picker-strip {
    display: flex;
    align-items: center;
    gap: 6px;
    overflow-x: auto;
    flex: 1;
  }

  .picker-chip {
    height: 26px;
    padding: 0 8px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11px;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .picker-chip.selected {
    background: var(--bg-elevated);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .picker-title {
    max-width: 150px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .av-header {
    min-height: 44px;
    padding: 6px 12px;
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
    flex-shrink: 0;
  }

  .av-head-left {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
    flex-wrap: wrap;
  }

  .kind-badge {
    font-size: 10.5px;
    padding: 1px 6px;
    border-radius: var(--radius-xs);
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .av-title {
    font-size: 13px;
    font-weight: 600;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 240px;
  }

  .version-select {
    height: 24px;
    padding: 0 6px;
    border-radius: var(--radius-xs);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 11px;
  }

  .status-pill {
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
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

  .av-actions {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .primary-cta {
    height: 28px;
    padding: 0 11px;
    border: none;
    border-radius: var(--radius-sm);
    background: var(--cta-bg);
    color: var(--cta-text);
    font-size: 11.5px;
    font-weight: 600;
  }

  .primary-cta:hover:not(:disabled) {
    background: var(--cta-hover);
  }

  .primary-cta:disabled {
    opacity: 0.45;
  }

  .ghost-btn,
  .mini-btn {
    height: 28px;
    padding: 0 10px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11.5px;
  }

  .mini-btn {
    height: 22px;
    padding: 0 8px;
    font-size: 11px;
  }

  .ghost-btn:hover,
  .mini-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .revise-bar {
    padding: 8px 12px;
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    display: flex;
    gap: 8px;
  }

  .revise-bar input {
    flex: 1;
    height: 28px;
    padding: 0 9px;
    border-radius: var(--radius-xs);
    border: 1px solid var(--border-strong);
    background: var(--bg-canvas);
    color: var(--text-primary);
    font-size: 12px;
    outline: none;
  }

  .av-scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 18px;
  }

  .av-markdown {
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    padding: 14px 16px;
    user-select: text;
  }

  .comments-panel {
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .comments-toggle {
    border: none;
    background: transparent;
    color: var(--text-primary);
    padding: 0;
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 12.5px;
    font-weight: 600;
  }

  .comment-form {
    display: flex;
    flex-direction: column;
    gap: 7px;
  }

  .anchor-row {
    display: flex;
    gap: 6px;
  }

  .anchor-num {
    width: 88px;
    height: 26px;
    padding: 0 7px;
    border-radius: var(--radius-xs);
    border: 1px solid var(--border-subtle);
    background: var(--bg-canvas);
    color: var(--text-primary);
    font-size: 11px;
    outline: none;
  }

  .anchor-sec {
    flex: 1;
    min-width: 0;
    height: 26px;
    padding: 0 8px;
    border-radius: var(--radius-xs);
    border: 1px solid var(--border-subtle);
    background: var(--bg-canvas);
    color: var(--text-primary);
    font-size: 11.5px;
    outline: none;
  }

  .comment-input-row {
    display: flex;
    gap: 8px;
    align-items: flex-end;
  }

  .comment-input-row textarea {
    flex: 1;
    min-width: 0;
    resize: vertical;
    padding: 6px 8px;
    border-radius: var(--radius-xs);
    border: 1px solid var(--border-strong);
    background: var(--bg-canvas);
    color: var(--text-primary);
    font-size: 12px;
    outline: none;
  }

  .comments-empty,
  .av-empty {
    padding: 18px 12px;
    text-align: center;
    color: var(--text-muted);
    font-size: 12px;
  }

  .comments-list {
    display: flex;
    flex-direction: column;
    gap: 7px;
  }

  .comment-item {
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .comment-item.resolved {
    opacity: 0.6;
  }

  .comment-meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .comment-anchor {
    font-size: 11px;
    color: var(--text-muted);
    display: flex;
    gap: 4px;
    flex-wrap: wrap;
  }

  .comment-body {
    font-size: 12.5px;
    color: var(--text-primary);
    line-height: 1.45;
    white-space: pre-wrap;
    user-select: text;
  }
</style>
