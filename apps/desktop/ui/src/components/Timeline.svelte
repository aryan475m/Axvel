<script lang="ts">
  import { tick } from "svelte";
  import { store } from "../lib/store.svelte";
  import ApprovalBanner from "./ApprovalBanner.svelte";
  import MarkdownView from "./MarkdownView.svelte";
  import ToolCallCard from "./ToolCallCard.svelte";

  let scrollEl: HTMLDivElement | undefined = $state();

  function basename(path: string): string {
    const clean = path.replace(/\\/g, "/").replace(/\/+$/, "");
    const parts = clean.split("/");
    return parts[parts.length - 1] || path;
  }

  $effect(() => {
    const items = store.activeTimeline;
    const last = items[items.length - 1];
    const _signal =
      items.length +
      (last && last.kind === "assistant" ? last.text.length + last.reasoning.length : 0);
    void _signal;

    void tick().then(() => {
      if (scrollEl) {
        scrollEl.scrollTop = scrollEl.scrollHeight;
      }
    });
  });
</script>

<div class="timeline-wrap">
  {#if !store.connection.connected && !store.connecting}
    <div class="conn-banner">
      <div class="conn-msg">
        <span class="conn-dot"></span>
        <span>{store.connection.error ?? "Could not reach axveld daemon over IPC."}</span>
      </div>
      <button type="button" class="conn-retry" onclick={() => store.reconnect()}>
        Reconnect
      </button>
    </div>
  {/if}

  {#if store.globalError}
    <div class="err-banner mono">{store.globalError}</div>
  {/if}

  <div class="timeline-scroll" bind:this={scrollEl}>
    {#if store.activeTimeline.length === 0}
      <div class="empty-state">
        <div class="emblem" aria-hidden="true">
          <svg width="28" height="28" viewBox="0 0 16 16" fill="none">
            <path d="M2.5 2.5H13.5V5.2H5.2V13.5H2.5V2.5Z" fill="currentColor" />
            <path d="M8.2 8.2H13.5V13.5H8.2V8.2Z" fill="currentColor" fill-opacity="0.45" />
          </svg>
        </div>
        <h1>What are we building?</h1>
      </div>
    {:else}
      <div class="column">
        {#each store.activeTimeline as item (item.id)}
          {#if item.kind === "user"}
            <article class="msg-user">
              {#if item.files && item.files.length > 0}
                <div class="attached-files">
                  {#each item.files as file}
                    <span class="user-file-chip mono" title={file}>{basename(file)}</span>
                  {/each}
                </div>
              {/if}
              {#if item.text}
                <div class="msg-user-body">{item.text}</div>
              {/if}
            </article>
          {:else if item.kind === "assistant"}
            <article class="msg-assistant">
              {#if item.reasoning}
                <details class="reasoning-box" open={item.streaming && !item.text}>
                  <summary class="mono">Reasoning</summary>
                  <pre class="reasoning-text mono">{item.reasoning}</pre>
                </details>
              {/if}
              {#if item.text}
                <MarkdownView content={item.text} />
                {#if item.streaming}
                  <span class="stream-cursor" aria-hidden="true"></span>
                {/if}
              {:else if item.streaming && !item.reasoning}
                <div class="thinking mono">
                  <span class="thinking-dot"></span>
                  <span>Thinking…</span>
                </div>
              {/if}
            </article>
          {:else if item.kind === "tool"}
            <ToolCallCard
              name={item.name}
              callId={item.callId}
              args={item.args}
              status={item.status}
              summary={item.summary}
              blob={item.blob}
            />
          {:else if item.kind === "approval"}
            {#if store.activeSessionId}
              {@const sid = store.activeSessionId}
              <ApprovalBanner
                requestId={item.requestId}
                tool={item.tool}
                args={item.args}
                reason={item.reason}
                risk={item.risk}
                submitting={item.submitting}
                resolution={item.resolution}
                onRespond={(decision, scope) =>
                  store.resolveApproval(sid, item.requestId, decision, scope)}
              />
            {/if}
          {:else if item.kind === "notice"}
            <div class="notice mono" class:is-error={item.level === "error"}>
              {item.message}
            </div>
          {/if}
        {/each}
      </div>
    {/if}
  </div>
</div>

<style>
  .timeline-wrap {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }

  .conn-banner {
    margin: 12px auto 0;
    width: calc(100% - 48px);
    max-width: 780px;
    padding: 9px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-strong);
    background: var(--bg-surface);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    font-size: 12px;
    color: var(--text-secondary);
  }

  .conn-msg {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .conn-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--status-err);
    flex-shrink: 0;
  }

  .conn-retry {
    height: 24px;
    padding: 0 10px;
    border-radius: 5px;
    border: 1px solid var(--border-strong);
    background: var(--bg-elevated);
    color: var(--text-primary);
    font-size: 11.5px;
    font-weight: 500;
  }

  .conn-retry:hover {
    background: var(--bg-hover);
  }

  .err-banner {
    margin: 10px auto 0;
    width: calc(100% - 48px);
    max-width: 780px;
    padding: 8px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid rgba(248, 113, 113, 0.35);
    background: var(--status-err-bg);
    color: var(--status-err);
    font-size: 12px;
  }

  .timeline-scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 28px 24px 20px;
    display: flex;
    flex-direction: column;
  }

  .empty-state {
    margin: auto;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 14px;
    text-align: center;
    padding-bottom: 40px;
  }

  .emblem {
    width: 48px;
    height: 48px;
    border-radius: 12px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    color: var(--text-primary);
    display: grid;
    place-items: center;
  }

  .empty-state h1 {
    margin: 0;
    font-size: 20px;
    font-weight: 500;
    letter-spacing: -0.02em;
    color: var(--text-primary);
  }

  .column {
    width: 100%;
    max-width: 780px;
    margin: 0 auto;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .msg-user {
    align-self: flex-end;
    max-width: 80%;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: 12px;
    padding: 10px 14px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    user-select: text;
  }

  .attached-files {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
  }

  .user-file-chip {
    font-size: 11px;
    padding: 1px 7px;
    border-radius: 5px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .msg-user-body {
    white-space: pre-wrap;
    word-break: break-word;
    font-size: 13.5px;
    line-height: 1.55;
    color: var(--text-primary);
  }

  .msg-assistant {
    padding: 2px 0;
    user-select: text;
  }

  .stream-cursor {
    display: inline-block;
    width: 6px;
    height: 13px;
    margin-left: 3px;
    vertical-align: text-bottom;
    background: var(--text-primary);
    animation: blink 0.9s steps(1) infinite;
  }

  .reasoning-box {
    margin-bottom: 10px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    border-radius: var(--radius-sm);
    padding: 6px 10px;
  }

  .reasoning-box summary {
    cursor: pointer;
    font-size: 11px;
    color: var(--text-muted);
    user-select: none;
  }

  .reasoning-text {
    margin: 8px 0 2px;
    font-size: 11.5px;
    line-height: 1.5;
    color: var(--text-secondary);
    white-space: pre-wrap;
    word-break: break-word;
  }

  .thinking {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 12px;
    color: var(--text-muted);
  }

  .thinking-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--text-secondary);
    animation: pulse 1s ease-in-out infinite;
  }

  .notice {
    padding: 8px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    color: var(--text-secondary);
    font-size: 12px;
    user-select: text;
  }

  .notice.is-error {
    border-color: rgba(248, 113, 113, 0.35);
    background: var(--status-err-bg);
    color: var(--status-err);
  }

  @keyframes blink {
    0%,
    50% {
      opacity: 1;
    }
    51%,
    100% {
      opacity: 0;
    }
  }

  @keyframes pulse {
    0%,
    100% {
      opacity: 1;
    }
    50% {
      opacity: 0.25;
    }
  }
</style>
