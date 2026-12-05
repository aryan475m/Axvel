<script lang="ts">
  import { store } from "../lib/store.svelte";
  import type { ProviderEndpointDto } from "../lib/types";

  let formId = $state("");
  let formKind = $state<"open_ai_compat" | "anthropic" | "gemini">("open_ai_compat");
  let formBaseUrl = $state("https://api.openai.com/v1");
  let formDefaultModel = $state("");
  let formModels = $state("");
  let formApiKey = $state("");
  let formIsLocal = $state(false);
  let saving = $state(false);
  let feedback = $state<string | null>(null);
  let testFeedback = $state<Record<string, { ok: boolean; msg: string }>>({});

  let routingPolicy = $state<"prefer_local" | "lowest_latency">("prefer_local");

  $effect(() => {
    if (store.routingPolicy === "lowest_latency") {
      routingPolicy = "lowest_latency";
    } else if (store.routingPolicy === "prefer_local") {
      routingPolicy = "prefer_local";
    }
  });

  function applyKindDefaults(kind: "open_ai_compat" | "anthropic" | "gemini"): void {
    formKind = kind;
    if (kind === "anthropic") {
      formBaseUrl = "https://api.anthropic.com";
      if (!formId) formId = "anthropic";
    } else if (kind === "gemini") {
      formBaseUrl = "https://generativelanguage.googleapis.com";
      if (!formId) formId = "gemini";
    } else {
      formBaseUrl = "https://api.openai.com/v1";
    }
  }

  function editProvider(prov: ProviderEndpointDto): void {
    formId = prov.id;
    formKind =
      prov.kind === "anthropic" || prov.kind === "gemini" ? prov.kind : "open_ai_compat";
    formBaseUrl = prov.base_url ?? "";
    formDefaultModel = prov.default_model ?? "";
    formModels = prov.models.join(", ");
    formIsLocal = prov.is_local;
    formApiKey = "";
    feedback = `Editing '${prov.id}'. Leave API key blank to keep existing keychain secret.`;
  }

  function resetForm(): void {
    formId = "";
    formKind = "open_ai_compat";
    formBaseUrl = "https://api.openai.com/v1";
    formDefaultModel = "";
    formModels = "";
    formApiKey = "";
    formIsLocal = false;
  }

  async function handleSave(): Promise<void> {
    if (!formId.trim() || saving) return;
    saving = true;
    feedback = null;
    try {
      const models = formModels
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
      await store.saveProvider({
        id: formId.trim(),
        kind: formKind,
        baseUrl: formBaseUrl.trim() || undefined,
        apiKey: formApiKey.trim() || undefined,
        isLocal: formIsLocal,
        defaultModel: formDefaultModel.trim() || undefined,
        models,
      });
      feedback = `Saved '${formId.trim()}' (API key stored in OS keychain).`;
      resetForm();
    } catch (err) {
      feedback = err instanceof Error ? err.message : String(err);
    } finally {
      saving = false;
    }
  }

  async function handleTest(id: string): Promise<void> {
    try {
      const res = await store.probeProvider(id);
      const lat = res.latency_ms ? ` · ${Math.round(res.latency_ms)} ms` : "";
      testFeedback = {
        ...testFeedback,
        [id]: { ok: res.ok, msg: `${res.message}${lat}` },
      };
    } catch (err) {
      testFeedback = {
        ...testFeedback,
        [id]: { ok: false, msg: err instanceof Error ? err.message : String(err) },
      };
    }
  }

  async function handleRemove(id: string): Promise<void> {
    await store.deleteProvider(id);
  }
</script>

<div class="prov-panel">
  <div class="group">
    <div class="group-title">Default Routing Strategy</div>
    <div class="setting-row">
      <div class="setting-info">
        <div class="setting-name">Endpoint Selection</div>
        <div class="setting-desc">Controls preference between local runtimes and cloud APIs.</div>
      </div>
      <select
        class="select-ctrl"
        value={routingPolicy}
        onchange={(e) => {
          const val = (e.currentTarget as HTMLSelectElement).value as
            | "prefer_local"
            | "lowest_latency";
          routingPolicy = val;
          void store.updateRoutingPolicy(val);
        }}
      >
        <option value="prefer_local">Prefer Local</option>
        <option value="lowest_latency">Lowest Latency</option>
      </select>
    </div>
  </div>

  <div class="group">
    <div class="group-title">Configured Endpoints ({store.providers.length})</div>
    {#if store.providers.length === 0}
      <div class="placeholder-row">No endpoints configured yet. Add an OpenAI-compatible, Anthropic, or Gemini endpoint below.</div>
    {:else}
      {#each store.providers as prov (prov.id)}
        <div class="prov-row">
          <div class="prov-top">
            <div class="setting-info">
              <div class="setting-name mono">
                {prov.id}
                {#if prov.has_api_key}
                  <span class="key-badge mono">keychain</span>
                {/if}
              </div>
              <div class="setting-desc mono">
                {prov.kind} · {prov.base_url ?? "in-process"}
                {#if prov.ewma_latency_ms}
                  · {Math.round(prov.ewma_latency_ms)} ms
                {/if}
              </div>
            </div>

            <div class="btn-row">
              <span class="status-tag mono" class:ok={prov.healthy} class:err={!prov.healthy}>
                {prov.healthy ? "READY" : "UNHEALTHY"}
              </span>
              <button
                type="button"
                class="action-btn"
                disabled={!store.connection.connected}
                onclick={() => handleTest(prov.id)}
              >
                Test
              </button>
              <button type="button" class="action-btn" onclick={() => editProvider(prov)}>
                Edit
              </button>
              <button
                type="button"
                class="action-btn danger"
                disabled={!store.connection.connected}
                onclick={() => handleRemove(prov.id)}
              >
                Remove
              </button>
            </div>
          </div>

          {#if testFeedback[prov.id]}
            <div
              class="test-msg mono"
              class:ok={testFeedback[prov.id].ok}
              class:err={!testFeedback[prov.id].ok}
            >
              {testFeedback[prov.id].msg}
            </div>
          {/if}
        </div>
      {/each}
    {/if}
  </div>

  <div class="group">
    <div class="group-title">Add / Edit Provider Endpoint</div>
    <div class="form-grid">
      <label class="field">
        <span>Endpoint ID</span>
        <input
          type="text"
          class="input-ctrl mono"
          bind:value={formId}
          placeholder="openai-prod or local-ollama"
        />
      </label>

      <label class="field">
        <span>Protocol</span>
        <select
          class="input-ctrl"
          value={formKind}
          onchange={(e) =>
            applyKindDefaults(
              (e.currentTarget as HTMLSelectElement).value as
                | "open_ai_compat"
                | "anthropic"
                | "gemini",
            )}
        >
          <option value="open_ai_compat">OpenAI-compatible</option>
          <option value="anthropic">Anthropic</option>
          <option value="gemini">Gemini</option>
        </select>
      </label>

      <label class="field wide">
        <span>Base URL</span>
        <input
          type="text"
          class="input-ctrl mono"
          bind:value={formBaseUrl}
          placeholder="https://api.openai.com/v1"
        />
      </label>

      <label class="field">
        <span>Default Model</span>
        <input
          type="text"
          class="input-ctrl mono"
          bind:value={formDefaultModel}
          placeholder="gpt-4o / claude-sonnet-4-5 / gemini-2.5-pro"
        />
      </label>

      <label class="field">
        <span>Models (comma-separated)</span>
        <input
          type="text"
          class="input-ctrl mono"
          bind:value={formModels}
          placeholder="model-a, model-b"
        />
      </label>

      <label class="field wide">
        <span>API Key (stored exclusively in OS keychain)</span>
        <input
          type="password"
          class="input-ctrl mono"
          bind:value={formApiKey}
          autocomplete="off"
          placeholder="sk-..."
        />
      </label>
    </div>

    {#if feedback}
      <div class="inline-note mono">{feedback}</div>
    {/if}

    <div class="setting-row">
      <label class="check-label">
        <input type="checkbox" bind:checked={formIsLocal} />
        <span>Local endpoint (prefer for Prefer Local routing)</span>
      </label>

      <div class="btn-row">
        <button type="button" class="action-btn" onclick={() => resetForm()}>Clear</button>
        <button
          type="button"
          class="cta-btn"
          disabled={!store.connection.connected || saving || !formId.trim()}
          onclick={() => handleSave()}
        >
          {saving ? "Saving…" : "Save Endpoint"}
        </button>
      </div>
    </div>
  </div>
</div>

<style>
  .prov-panel {
    display: flex;
    flex-direction: column;
    gap: 18px;
  }

  .group {
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    border-radius: var(--radius-md);
    overflow: hidden;
  }

  .group-title {
    padding: 9px 14px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.04em;
    color: var(--text-muted);
    border-bottom: 1px solid var(--border-subtle);
  }

  .setting-row,
  .prov-row {
    padding: 10px 14px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .setting-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
  }

  .prov-row {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .prov-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }

  .setting-row:last-child,
  .prov-row:last-child {
    border-bottom: none;
  }

  .setting-info {
    min-width: 0;
  }

  .setting-name {
    font-size: 12.5px;
    font-weight: 500;
    color: var(--text-primary);
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .key-badge {
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 4px;
    background: var(--bg-elevated);
    color: var(--text-secondary);
  }

  .setting-desc {
    font-size: 11px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .form-grid {
    padding: 12px 14px;
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 10px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 11px;
    color: var(--text-muted);
  }

  .field.wide {
    grid-column: 1 / -1;
  }

  .input-ctrl,
  .select-ctrl {
    height: 30px;
    padding: 0 9px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 12px;
  }

  .btn-row {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .action-btn {
    height: 27px;
    padding: 0 10px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 11.5px;
  }

  .action-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .action-btn.danger:hover:not(:disabled) {
    color: var(--status-err);
  }

  .cta-btn {
    height: 28px;
    padding: 0 12px;
    border-radius: 6px;
    border: none;
    background: var(--cta-bg);
    color: var(--cta-text);
    font-size: 11.5px;
    font-weight: 500;
  }

  .cta-btn:hover:not(:disabled) {
    background: var(--cta-hover);
  }

  .cta-btn:disabled,
  .action-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .status-tag {
    font-size: 10.5px;
    padding: 2px 8px;
    border-radius: 5px;
  }

  .status-tag.ok {
    background: var(--status-ok-bg);
    color: var(--status-ok);
  }

  .status-tag.err {
    background: var(--status-err-bg);
    color: var(--status-err);
  }

  .test-msg {
    font-size: 11px;
  }

  .test-msg.ok {
    color: var(--status-ok);
  }

  .test-msg.err {
    color: var(--status-err);
  }

  .inline-note,
  .placeholder-row {
    padding: 10px 14px;
    font-size: 11.5px;
    color: var(--text-muted);
    border-bottom: 1px solid var(--border-subtle);
  }

  .check-label {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    font-size: 11.5px;
    color: var(--text-secondary);
  }
</style>
