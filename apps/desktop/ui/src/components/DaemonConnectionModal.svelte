<script lang="ts">
  import { onMount } from "svelte";
  import { store } from "../lib/store.svelte";
  import type { DaemonTestResult, RemoteDaemonProfileDto } from "../lib/types";

  const SSH_HINT = "ssh -N -L 7744:127.0.0.1:7744 user@host";

  let showAddForm = $state(false);
  let showSshHint = $state(false);
  let copiedHint = $state(false);

  let formName = $state("");
  let formUrl = $state("ws://127.0.0.1:7744");
  let formToken = $state("");
  let formBusy = $state(false);
  let formError = $state<string | null>(null);
  let formTestResult = $state<DaemonTestResult | null>(null);

  let busyProfileId = $state<string | null>(null);
  let profileTestResults = $state<Record<string, DaemonTestResult>>({});
  let actionError = $state<string | null>(null);
  let nameInputEl: HTMLInputElement | undefined = $state();

  onMount(() => {
    const release = store.registerBlockingOverlay();
    void store.refreshRemoteProfiles();
    return release;
  });

  function close(): void {
    store.closeDaemonModal();
  }

  function handleBackdropClick(e: MouseEvent): void {
    if (e.target === e.currentTarget) {
      close();
    }
  }

  function handleKeydown(e: KeyboardEvent): void {
    if (e.key === "Escape") {
      e.preventDefault();
      close();
    }
  }

  let activeTitle = $derived.by(() => {
    const c = store.connection;
    if (c.target_kind === "remote") {
      return `Remote · ${c.profile_name ?? "daemon"}`;
    }
    if (c.mode === "embedded") return "Local · embedded";
    if (c.mode === "attached" || c.mode === "spawned") return "Local · axveld";
    return "Local · offline";
  });

  let dotTone = $derived.by(() => {
    const c = store.connection;
    if (c.connected) return "ok";
    if (c.connection_state === "reconnecting") return "warn";
    return "err";
  });

  let stateBadge = $derived.by(() => {
    const c = store.connection;
    if (c.connected) return "Connected";
    if (c.connection_state === "reconnecting") return "Reconnecting";
    if (c.connection_state === "auth_failed") return "Auth Failed";
    return "Disconnected";
  });

  function toggleAddForm(): void {
    showAddForm = !showAddForm;
    formError = null;
    formTestResult = null;
    if (showAddForm) {
      setTimeout(() => nameInputEl?.focus(), 0);
    }
  }

  async function copySshHint(): Promise<void> {
    try {
      await navigator.clipboard.writeText(SSH_HINT);
      copiedHint = true;
      setTimeout(() => {
        copiedHint = false;
      }, 1800);
    } catch {
      // Ignore clipboard failures in restricted environments
    }
  }

  async function handleTestForm(): Promise<void> {
    formError = null;
    formTestResult = null;
    if (!formUrl.trim() || !formToken.trim()) {
      formError = "Enter both WebSocket URL and bearer token to test.";
      return;
    }
    formBusy = true;
    try {
      formTestResult = await store.testRemoteDaemon({
        url: formUrl.trim(),
        token: formToken.trim(),
      });
    } catch (err) {
      formError = err instanceof Error ? err.message : String(err);
    } finally {
      formBusy = false;
    }
  }

  async function handleSaveProfile(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    formError = null;
    if (!formName.trim() || !formUrl.trim() || !formToken.trim()) {
      formError = "Profile name, WebSocket URL, and bearer token are required.";
      return;
    }
    formBusy = true;
    try {
      await store.saveRemoteProfile({
        name: formName.trim(),
        url: formUrl.trim(),
        token: formToken.trim(),
      });
      formName = "";
      formUrl = "ws://127.0.0.1:7744";
      formToken = "";
      formTestResult = null;
      showAddForm = false;
    } catch (err) {
      formError = err instanceof Error ? err.message : String(err);
    } finally {
      formBusy = false;
    }
  }

  async function handleConnectProfile(profile: RemoteDaemonProfileDto): Promise<void> {
    actionError = null;
    busyProfileId = profile.id;
    try {
      await store.connectRemoteProfile(profile.id);
    } catch (err) {
      actionError = err instanceof Error ? err.message : String(err);
    } finally {
      busyProfileId = null;
    }
  }

  async function handleTestProfile(profile: RemoteDaemonProfileDto): Promise<void> {
    actionError = null;
    busyProfileId = profile.id;
    try {
      const res = await store.testRemoteDaemon({ profileId: profile.id });
      profileTestResults = { ...profileTestResults, [profile.id]: res };
    } catch (err) {
      actionError = err instanceof Error ? err.message : String(err);
    } finally {
      busyProfileId = null;
    }
  }

  async function handleDeleteProfile(profile: RemoteDaemonProfileDto): Promise<void> {
    actionError = null;
    busyProfileId = profile.id;
    try {
      await store.removeRemoteProfile(profile.id);
      const next = { ...profileTestResults };
      delete next[profile.id];
      profileTestResults = next;
    } catch (err) {
      actionError = err instanceof Error ? err.message : String(err);
    } finally {
      busyProfileId = null;
    }
  }

  async function handleSwitchLocal(): Promise<void> {
    actionError = null;
    try {
      await store.switchToLocalDaemon();
    } catch (err) {
      actionError = err instanceof Error ? err.message : String(err);
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="dm-backdrop" onclick={handleBackdropClick} onkeydown={handleKeydown}>
  <div class="dm-modal" role="dialog" aria-modal="true" aria-label="Daemon Connection">
    <header class="dm-header">
      <div class="dm-title-row">
        <span
          class="dm-dot"
          class:ok={dotTone === "ok"}
          class:warn={dotTone === "warn"}
          class:err={dotTone === "err"}
        ></span>
        <div class="dm-title-stack">
          <div class="dm-title-main">
            <span class="dm-title">{activeTitle}</span>
            <span class="dm-badge mono" class:ok={dotTone === "ok"} class:warn={dotTone === "warn"} class:err={dotTone === "err"}>
              {stateBadge}
            </span>
          </div>
          <div class="dm-meta mono">
            {#if store.connection.host_os}
              <span>{store.connection.host_os}</span>
              <span>·</span>
            {/if}
            {#if store.connection.daemon_version}
              <span>v{store.connection.daemon_version}</span>
            {/if}
            {#if store.connection.latency_ms != null}
              <span>·</span>
              <span>{store.connection.latency_ms}ms RTT</span>
            {/if}
            {#if store.connection.target_kind === "remote" && store.connection.url}
              <span>·</span>
              <span class="dm-url-truncate">{store.connection.url}</span>
            {/if}
          </div>
        </div>
      </div>

      <button
        type="button"
        class="dm-close"
        aria-label="Close Daemon Connection modal"
        onclick={close}
      >
        ×
      </button>
    </header>

    {#if store.connection.error && !store.connection.connected}
      <div class="dm-alert err mono">{store.connection.error}</div>
    {/if}
    {#if actionError}
      <div class="dm-alert err mono">{actionError}</div>
    {/if}

    {#if store.connection.target_kind === "remote"}
      <div class="dm-local-bar">
        <span class="dm-local-copy">Return to the on-device workstation daemon</span>
        <button
          type="button"
          class="dm-btn secondary"
          disabled={store.daemonSwitching}
          onclick={() => void handleSwitchLocal()}
        >
          {store.daemonSwitching ? "Switching…" : "Switch to Local (Embedded)"}
        </button>
      </div>
    {/if}

    <section class="dm-section">
      <div class="dm-section-head">
        <span class="dm-section-title">Remote Profiles</span>
        <button
          type="button"
          class="dm-btn ghost"
          onclick={toggleAddForm}
        >
          {showAddForm ? "Cancel" : "+ Add Remote Daemon"}
        </button>
      </div>

      {#if showAddForm}
        <form class="dm-form" onsubmit={(e) => void handleSaveProfile(e)}>
          <div class="dm-form-grid">
            <label class="dm-field">
              <span>Profile Name</span>
              <input
                bind:this={nameInputEl}
                type="text"
                placeholder="GPU Box"
                bind:value={formName}
                autocomplete="off"
              />
            </label>
            <label class="dm-field">
              <span>WebSocket URL</span>
              <input
                type="text"
                class="mono"
                placeholder="ws://127.0.0.1:7744"
                bind:value={formUrl}
                autocomplete="off"
              />
            </label>
          </div>

          <label class="dm-field">
            <span>Bearer Token <small>(stored in OS keyring)</small></span>
            <input
              type="password"
              class="mono"
              placeholder="Paste token from axveld --listen"
              bind:value={formToken}
              autocomplete="off"
            />
          </label>

          {#if formError}
            <div class="dm-inline-msg err mono">{formError}</div>
          {/if}
          {#if formTestResult}
            <div class="dm-inline-msg mono" class:ok={formTestResult.ok} class:err={!formTestResult.ok}>
              {#if formTestResult.ok}
                Reachable · {formTestResult.host_os} ({formTestResult.host_arch}) · v{formTestResult.daemon_version} · {formTestResult.latency_ms}ms
              {:else}
                {formTestResult.error ?? "Connection test failed"}
              {/if}
            </div>
          {/if}

          <div class="dm-form-actions">
            <button
              type="button"
              class="dm-btn secondary"
              disabled={formBusy}
              onclick={() => void handleTestForm()}
            >
              {formBusy ? "Testing…" : "Test"}
            </button>
            <button
              type="submit"
              class="dm-btn primary"
              disabled={formBusy}
            >
              Save Profile
            </button>
          </div>
        </form>
      {/if}

      {#if store.remoteProfilesLoading && store.remoteProfiles.length === 0}
        <div class="dm-empty">Loading saved profiles…</div>
      {:else if store.remoteProfiles.length === 0}
        <div class="dm-empty">
          No remote daemons saved. Add one to connect to an <span class="mono">axveld --listen</span> host.
        </div>
      {:else}
        <div class="dm-profiles">
          {#each store.remoteProfiles as profile (profile.id)}
            {@const isActive =
              store.connection.target_kind === "remote" &&
              store.connection.profile_id === profile.id}
            {@const testRes = profileTestResults[profile.id]}
            {@const isBusy = busyProfileId === profile.id || store.daemonSwitching}
            <div class="dm-profile-row" class:active={isActive}>
              <div class="dm-profile-info">
                <div class="dm-profile-name-row">
                  <span class="dm-profile-name">{profile.name}</span>
                  {#if isActive}
                    <span class="dm-active-tag mono">Active</span>
                  {/if}
                  {#if !profile.has_token}
                    <span class="dm-missing-tok mono">No token</span>
                  {/if}
                </div>
                <div class="dm-profile-url mono">{profile.url}</div>
                {#if testRes}
                  <div class="dm-profile-test mono" class:ok={testRes.ok} class:err={!testRes.ok}>
                    {#if testRes.ok}
                      OK · {testRes.host_os} · v{testRes.daemon_version} · {testRes.latency_ms}ms
                    {:else}
                      {testRes.error ?? "Test failed"}
                    {/if}
                  </div>
                {/if}
              </div>

              <div class="dm-profile-actions">
                <button
                  type="button"
                  class="dm-btn primary sm"
                  disabled={isBusy}
                  onclick={() => void handleConnectProfile(profile)}
                >
                  {isActive && store.connection.connected ? "Reconnect" : "Connect"}
                </button>
                <button
                  type="button"
                  class="dm-btn secondary sm"
                  disabled={isBusy}
                  onclick={() => void handleTestProfile(profile)}
                >
                  Test
                </button>
                <button
                  type="button"
                  class="dm-btn danger sm"
                  disabled={isBusy}
                  onclick={() => void handleDeleteProfile(profile)}
                >
                  Delete
                </button>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </section>

    <footer class="dm-footer">
      <button
        type="button"
        class="dm-hint-toggle"
        onclick={() => (showSshHint = !showSshHint)}
      >
        <span>{showSshHint ? "▾" : "▸"} SSH Tunnel Hint</span>
        <span class="dm-hint-note">Keep remote axveld bound to 127.0.0.1</span>
      </button>

      {#if showSshHint}
        <div class="dm-hint-box">
          <code class="mono">{SSH_HINT}</code>
          <button
            type="button"
            class="dm-btn secondary sm"
            onclick={() => void copySshHint()}
          >
            {copiedHint ? "Copied" : "Copy"}
          </button>
        </div>
      {/if}
    </footer>
  </div>
</div>

<style>
  .dm-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.7);
    backdrop-filter: blur(4px);
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding-top: 8vh;
    z-index: 65;
  }

  .dm-modal {
    width: min(560px, calc(100vw - 32px));
    max-height: 82vh;
    background: var(--bg-surface);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.75);
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .dm-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 13px 16px;
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
  }

  .dm-title-row {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
    flex: 1;
  }

  .dm-dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    flex-shrink: 0;
    background: var(--status-err);
  }

  .dm-dot.ok {
    background: var(--status-ok);
  }

  .dm-dot.warn {
    background: var(--status-warn);
    animation: dm-pulse 1.3s ease-in-out infinite;
  }

  .dm-title-stack {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .dm-title-main {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .dm-title {
    font-size: 13.5px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .dm-badge {
    font-size: 10.5px;
    padding: 1px 6px;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
    color: var(--text-secondary);
  }

  .dm-badge.ok {
    color: var(--status-ok);
    border-color: rgba(74, 222, 128, 0.35);
    background: var(--status-ok-bg);
  }

  .dm-badge.warn {
    color: var(--status-warn);
    border-color: rgba(251, 191, 36, 0.35);
    background: var(--status-warn-bg);
  }

  .dm-badge.err {
    color: var(--status-err);
    border-color: rgba(248, 113, 113, 0.35);
    background: var(--status-err-bg);
  }

  .dm-meta {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    color: var(--text-muted);
    min-width: 0;
  }

  .dm-url-truncate {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .dm-close {
    width: 26px;
    height: 26px;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--text-muted);
    font-size: 17px;
    line-height: 1;
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }

  .dm-close:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .dm-alert {
    margin: 10px 16px 0;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    font-size: 11.5px;
    overflow-wrap: anywhere;
  }

  .dm-alert.err {
    border: 1px solid rgba(248, 113, 113, 0.35);
    background: var(--status-err-bg);
    color: var(--status-err);
  }

  .dm-local-bar {
    margin: 12px 16px 0;
    padding: 9px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-elevated);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }

  .dm-local-copy {
    font-size: 12px;
    color: var(--text-secondary);
  }

  .dm-section {
    padding: 14px 16px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .dm-section-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .dm-section-title {
    font-size: 11.5px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--text-muted);
  }

  .dm-form {
    padding: 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-strong);
    background: var(--bg-chrome);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .dm-form-grid {
    display: grid;
    grid-template-columns: 1fr 1.4fr;
    gap: 10px;
  }

  .dm-field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 11.5px;
    color: var(--text-secondary);
  }

  .dm-field small {
    color: var(--text-muted);
    font-size: 10.5px;
  }

  .dm-field input {
    height: 30px;
    padding: 0 9px;
    border-radius: var(--radius-xs);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 12px;
    outline: none;
  }

  .dm-field input:focus {
    border-color: var(--border-focus);
  }

  .dm-inline-msg {
    font-size: 11px;
    padding: 6px 8px;
    border-radius: var(--radius-xs);
    overflow-wrap: anywhere;
  }

  .dm-inline-msg.ok {
    color: var(--status-ok);
    background: var(--status-ok-bg);
  }

  .dm-inline-msg.err {
    color: var(--status-err);
    background: var(--status-err-bg);
  }

  .dm-form-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }

  .dm-empty {
    padding: 18px 12px;
    text-align: center;
    font-size: 12px;
    color: var(--text-muted);
    border: 1px dashed var(--border-subtle);
    border-radius: var(--radius-sm);
  }

  .dm-profiles {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .dm-profile-row {
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }

  .dm-profile-row.active {
    border-color: var(--border-strong);
    background: var(--bg-elevated);
  }

  .dm-profile-info {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .dm-profile-name-row {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .dm-profile-name {
    font-size: 12.5px;
    font-weight: 500;
    color: var(--text-primary);
  }

  .dm-active-tag {
    font-size: 10px;
    padding: 1px 5px;
    border-radius: 4px;
    color: var(--status-ok);
    background: var(--status-ok-bg);
  }

  .dm-missing-tok {
    font-size: 10px;
    padding: 1px 5px;
    border-radius: 4px;
    color: var(--status-warn);
    background: var(--status-warn-bg);
  }

  .dm-profile-url {
    font-size: 11px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .dm-profile-test {
    font-size: 10.5px;
  }

  .dm-profile-test.ok {
    color: var(--status-ok);
  }

  .dm-profile-test.err {
    color: var(--status-err);
  }

  .dm-profile-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .dm-btn {
    height: 28px;
    padding: 0 11px;
    border-radius: 6px;
    font-size: 11.5px;
    font-weight: 500;
    border: 1px solid transparent;
    transition: background-color 120ms ease, border-color 120ms ease, color 120ms ease;
  }

  .dm-btn.sm {
    height: 24px;
    padding: 0 9px;
    font-size: 11px;
  }

  .dm-btn.primary {
    background: var(--cta-bg);
    color: var(--cta-text);
  }

  .dm-btn.primary:hover:not(:disabled) {
    background: var(--cta-hover);
  }

  .dm-btn.secondary {
    background: var(--bg-elevated);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .dm-btn.secondary:hover:not(:disabled) {
    background: var(--bg-hover);
  }

  .dm-btn.ghost {
    background: transparent;
    color: var(--text-secondary);
    border-color: var(--border-subtle);
  }

  .dm-btn.ghost:hover:not(:disabled) {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .dm-btn.danger {
    background: transparent;
    border-color: rgba(248, 113, 113, 0.25);
    color: var(--status-err);
  }

  .dm-btn.danger:hover:not(:disabled) {
    background: var(--status-err-bg);
  }

  .dm-btn:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .dm-footer {
    padding: 10px 16px 12px;
    border-top: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .dm-hint-toggle {
    border: none;
    background: transparent;
    padding: 0;
    display: flex;
    align-items: center;
    justify-content: space-between;
    color: var(--text-secondary);
    font-size: 11.5px;
  }

  .dm-hint-toggle:hover {
    color: var(--text-primary);
  }

  .dm-hint-note {
    font-size: 11px;
    color: var(--text-muted);
  }

  .dm-hint-box {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 9px;
    border-radius: var(--radius-xs);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    font-size: 11px;
    color: var(--text-secondary);
  }

  .dm-hint-box code {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    user-select: all;
  }

  @keyframes dm-pulse {
    0%, 100% {
      opacity: 1;
    }
    50% {
      opacity: 0.35;
    }
  }
</style>
