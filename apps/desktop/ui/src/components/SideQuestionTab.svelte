<script lang="ts">
  import { store } from "../lib/store.svelte";
  import MarkdownView from "./MarkdownView.svelte";

  interface Props {
    tabId: string;
  }

  let { tabId }: Props = $props();

  let draft = $state("");
  let textareaEl: HTMLTextAreaElement | undefined = $state();
  let scrollEl: HTMLDivElement | undefined = $state();

  let sqState = $derived(
    store.sideQuestions[tabId] ?? { messages: [], profile: null, busy: false },
  );

  function resizeTextarea(): void {
    if (!textareaEl) return;
    textareaEl.style.height = "auto";
    textareaEl.style.height = `${Math.min(textareaEl.scrollHeight, 140)}px`;
  }

  async function handleAsk(): Promise<void> {
    const prompt = draft.trim();
    if (!prompt || sqState.busy) return;
    draft = "";
    if (textareaEl) {
      textareaEl.style.height = "auto";
    }
    await store.sendSideQuestion(tabId, prompt);
  }

  function handleKeydown(e: KeyboardEvent): void {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void handleAsk();
    }
  }

  $effect(() => {
    const _count = sqState.messages.length;
    if (scrollEl && _count > 0) {
      queueMicrotask(() => {
        if (scrollEl) {
          scrollEl.scrollTop = scrollEl.scrollHeight;
        }
      });
    }
  });
</script>

<div class="side-question">
  <div class="sq-head">
    <div class="sq-title-group">
      <span class="sq-title">Side Question</span>
      <span class="sq-badge mono">Isolated · KV prefix preserved</span>
    </div>
    {#if sqState.messages.length > 0}
      <button
        type="button"
        class="sq-clear"
        disabled={sqState.busy}
        onclick={() => store.clearSideQuestion(tabId)}
      >
        Clear
      </button>
    {/if}
  </div>

  <div class="sq-thread" bind:this={scrollEl}>
    {#if sqState.messages.length === 0}
      <div class="sq-empty">
        <div class="sq-empty-title">Context-Isolated Quick Ask</div>
        <p class="sq-empty-sub">
          Ask a side question without interrupting the main conversation or invalidating the session's frozen KV prefix.
        </p>
      </div>
    {:else}
      {#each sqState.messages as msg (msg.id)}
        {#if msg.role === "user"}
          <div class="sq-msg user">
            <div class="sq-bubble">{msg.content}</div>
          </div>
        {:else if msg.role === "error"}
          <div class="sq-msg error mono">{msg.content}</div>
        {:else}
          <div class="sq-msg assistant">
            <div class="sq-meta mono">
              <span>Assistant</span>
              {#if msg.model}
                <span>·</span>
                <span>{msg.model}</span>
              {/if}
            </div>
            {#if msg.reasoning}
              <details class="sq-reasoning">
                <summary class="mono">Reasoning</summary>
                <div class="sq-reasoning-body mono">{msg.reasoning}</div>
              </details>
            {/if}
            <MarkdownView content={msg.content} />
          </div>
        {/if}
      {/each}

      {#if sqState.busy}
        <div class="sq-thinking mono">Thinking…</div>
      {/if}
    {/if}
  </div>

  <div class="sq-composer-wrap">
    <div class="sq-composer">
      <textarea
        bind:this={textareaEl}
        bind:value={draft}
        rows={2}
        placeholder="Ask a side question without interrupting the main conversation…"
        oninput={resizeTextarea}
        onkeydown={handleKeydown}
      ></textarea>

      <div class="sq-composer-bar">
        <label class="sq-model-wrap">
          <span class="sq-model-label">Model</span>
          <select
            class="sq-model-select mono"
            value={sqState.profile ?? ""}
            onchange={(e) =>
              store.setSideQuestionProfile(tabId, e.currentTarget.value || null)}
          >
            <option value="">Default ({store.activeModelLabel})</option>
            {#each store.modelOptions as opt (opt.spec)}
              <option value={opt.spec}>{opt.label}</option>
            {/each}
          </select>
        </label>

        <button
          type="button"
          class="sq-send-btn"
          disabled={!draft.trim() || sqState.busy}
          onclick={() => void handleAsk()}
        >
          {sqState.busy ? "Asking…" : "Ask"}
        </button>
      </div>
    </div>
  </div>
</div>

<style>
  .side-question {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-canvas);
  }

  .sq-head {
    height: 38px;
    padding: 0 14px;
    background: var(--bg-context-bar);
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-shrink: 0;
  }

  .sq-title-group {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .sq-title {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .sq-badge {
    font-size: 10.5px;
    padding: 1px 7px;
    border-radius: 999px;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-muted);
    white-space: nowrap;
  }

  .sq-clear {
    height: 24px;
    padding: 0 9px;
    border-radius: 5px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11px;
  }

  .sq-clear:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .sq-thread {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 18px 18px 12px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .sq-empty {
    margin: auto;
    max-width: 360px;
    text-align: center;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .sq-empty-title {
    font-size: 14px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .sq-empty-sub {
    margin: 0;
    font-size: 12.5px;
    line-height: 1.55;
    color: var(--text-muted);
  }

  .sq-msg.user {
    display: flex;
    justify-content: flex-end;
  }

  .sq-bubble {
    max-width: 85%;
    padding: 9px 13px;
    border-radius: var(--radius-md);
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-primary);
    font-size: 13px;
    white-space: pre-wrap;
    user-select: text;
    -webkit-user-select: text;
  }

  .sq-msg.assistant {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .sq-meta {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .sq-reasoning {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    background: var(--bg-chrome);
    padding: 6px 10px;
    font-size: 11px;
    color: var(--text-muted);
  }

  .sq-reasoning summary {
    cursor: pointer;
  }

  .sq-reasoning-body {
    margin-top: 6px;
    white-space: pre-wrap;
    color: var(--text-secondary);
    line-height: 1.45;
  }

  .sq-msg.error {
    padding: 9px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid rgba(248, 113, 113, 0.35);
    background: var(--status-err-bg);
    color: var(--status-err);
    font-size: 11.5px;
  }

  .sq-thinking {
    font-size: 11.5px;
    color: var(--text-muted);
  }

  .sq-composer-wrap {
    padding: 10px 14px 14px;
    border-top: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    flex-shrink: 0;
  }

  .sq-composer {
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    background: var(--bg-surface);
    padding: 10px 12px 8px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .sq-composer textarea {
    width: 100%;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 13px;
    line-height: 1.5;
    resize: none;
    outline: none;
  }

  .sq-composer textarea::placeholder {
    color: var(--text-muted);
  }

  .sq-composer-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }

  .sq-model-wrap {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }

  .sq-model-label {
    font-size: 11px;
    color: var(--text-muted);
  }

  .sq-model-select {
    max-width: 240px;
    height: 26px;
    padding: 0 8px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    color: var(--text-secondary);
    font-size: 11px;
    outline: none;
  }

  .sq-model-select:hover {
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .sq-send-btn {
    height: 28px;
    padding: 0 14px;
    border: none;
    border-radius: 7px;
    background: var(--cta-bg);
    color: var(--cta-text);
    font-size: 12px;
    font-weight: 600;
    flex-shrink: 0;
  }

  .sq-send-btn:hover:not(:disabled) {
    background: var(--cta-hover);
  }

  .sq-send-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }
</style>
