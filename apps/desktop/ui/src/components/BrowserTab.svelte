<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import {
    embeddedBrowserOpen,
    embeddedBrowserSetBounds,
    embeddedBrowserSetVisible,
    isTauriRuntime,
  } from "../lib/ipc";
  import { store } from "../lib/store.svelte";
  import {
    isLocalhostUrl,
    isSelfOriginUrl,
    normalizeBrowserUrl,
    urlsHaveSameTarget,
  } from "../lib/url";
  import type {
    BrowserConsoleEntryDto,
    BrowserNetworkEntryDto,
    BrowserViewMode,
  } from "../lib/types";

  type DevToolsTab = "console" | "network";

  const QUICK_LAUNCH_URLS = [
    "http://localhost:3000",
    "http://localhost:8080",
    "https://github.com",
    "https://google.com",
  ];

  let browser = $derived(store.activeBrowserState);
  let viewMode = $derived(store.browserViewMode);
  let canDriveBrowser = $derived(isTauriRuntime() || store.connection.connected);
  let totalErrors = $derived(browser.consoleErrorCount + browser.networkErrorCount);

  let urlInput = $state("");
  let lastSyncedUrl = $state("");
  let quickLaunchInput = $state("http://localhost:3000");

  let drawerOpen = $state(false);
  let activeDevToolsTab = $state<DevToolsTab>("console");
  let errorsOnly = $state(false);
  let drawerHeight = $state(210);
  let resizingDrawer = $state(false);

  let canvasEl: HTMLDivElement | undefined = $state();
  let liveHostEl: HTMLDivElement | undefined = $state();
  let resizeObserver: ResizeObserver | null = null;
  let syncRafId: number | null = null;
  let lastSentBounds = { x: -1, y: -1, width: -1, height: -1 };
  let lastVisibilitySent: boolean | null = null;

  $effect(() => {
    const nextUrl = browser.url || "";
    if (nextUrl !== lastSyncedUrl) {
      lastSyncedUrl = nextUrl;
      urlInput = nextUrl;
    }
  });

  $effect(() => {
    if (!browser.active) {
      lastSentBounds = { x: -1, y: -1, width: -1, height: -1 };
      lastVisibilitySent = null;
    }
  });

  let originKind = $derived.by<"localhost" | "external" | null>(() => {
    if (!browser.active || !browser.url) return null;
    try {
      const parsed = new URL(browser.url);
      if (parsed.protocol === "about:" || parsed.protocol === "data:") {
        return "localhost";
      }
      return isLocalhostUrl(browser.url) ? "localhost" : "external";
    } catch {
      return null;
    }
  });

  let isSelfOriginWarning = $derived(
    browser.active && viewMode === "live" && isSelfOriginUrl(browser.url),
  );

  let isExternalCdpPaused = $derived(
    browser.active &&
      originKind === "external" &&
      (!browser.cdpActive || !urlsHaveSameTarget(browser.url, browser.cdpSyncedUrl)),
  );

  let filteredConsole = $derived.by<BrowserConsoleEntryDto[]>(() => {
    if (!errorsOnly) return browser.consoleEntries;
    return browser.consoleEntries.filter((e) => e.is_error || e.level === "error");
  });

  let filteredNetwork = $derived.by<BrowserNetworkEntryDto[]>(() => {
    if (!errorsOnly) return browser.networkEntries;
    return browser.networkEntries.filter((e) => isNetworkError(e));
  });

  function isNetworkError(entry: BrowserNetworkEntryDto): boolean {
    return entry.failed || (entry.status != null && entry.status >= 400);
  }

  function formatTimestamp(ts: string): string {
    const d = new Date(ts);
    if (Number.isNaN(d.getTime())) return ts;
    const hh = String(d.getHours()).padStart(2, "0");
    const mm = String(d.getMinutes()).padStart(2, "0");
    const ss = String(d.getSeconds()).padStart(2, "0");
    const ms = String(d.getMilliseconds()).padStart(3, "0");
    return `${hh}:${mm}:${ss}.${ms}`;
  }

  function readHostBounds():
    | { x: number; y: number; width: number; height: number }
    | undefined {
    const el = liveHostEl ?? canvasEl;
    if (!el) return undefined;
    const rect = el.getBoundingClientRect();
    const x = Math.round(rect.left);
    const y = Math.round(rect.top);
    const width = Math.round(rect.width);
    const height = Math.round(rect.height);
    if (width < 10 || height < 10) return undefined;
    return { x, y, width, height };
  }

  function boundsChanged(
    a: { x: number; y: number; width: number; height: number },
    b: { x: number; y: number; width: number; height: number },
  ): boolean {
    return (
      a.x !== b.x ||
      a.y !== b.y ||
      a.width !== b.width ||
      a.height !== b.height
    );
  }

  async function syncLiveWebviewNow(): Promise<void> {
    if (!isTauriRuntime()) return;

    const shouldShow = store.shouldShowEmbeddedBrowser;
    if (!shouldShow || !liveHostEl) {
      if (lastVisibilitySent !== false) {
        lastVisibilitySent = false;
        await embeddedBrowserSetVisible(false).catch(() => {});
      }
      return;
    }

    const bounds = readHostBounds();
    if (!bounds) {
      if (lastVisibilitySent !== false) {
        lastVisibilitySent = false;
        await embeddedBrowserSetVisible(false).catch(() => {});
      }
      return;
    }

    if (store.pendingLiveNav) {
      const pending = store.consumePendingLiveNav();
      if (pending) {
        lastSentBounds = bounds;
        lastVisibilitySent = true;
        const ev = await embeddedBrowserOpen({ url: pending.url, ...bounds }).catch(() => null);
        if (ev) {
          store.applyEmbeddedBrowserSnapshot(ev);
        }
        return;
      }
    }

    if (boundsChanged(bounds, lastSentBounds)) {
      lastSentBounds = bounds;
      await embeddedBrowserSetBounds(bounds).catch(() => {});
    }

    if (lastVisibilitySent !== true) {
      lastVisibilitySent = true;
      await embeddedBrowserSetVisible(true).catch(() => {});
    }
  }

  function scheduleLiveWebviewSync(): void {
    if (!isTauriRuntime()) return;
    if (syncRafId !== null) {
      cancelAnimationFrame(syncRafId);
    }
    syncRafId = requestAnimationFrame(() => {
      syncRafId = null;
      void syncLiveWebviewNow();
    });
  }

  $effect(() => {
    // Re-sync bounds & visibility whenever layout, drawer, overlays, mode, or pending launch change.
    void store.shouldShowEmbeddedBrowser;
    void store.pendingLiveNav;
    void store.sidebarOpen;
    void store.workbenchExpanded;
    void store.workbenchWidthPct;
    void drawerOpen;
    void drawerHeight;
    void browser.error;
    void isSelfOriginWarning;
    void browser.active;
    void viewMode;
    void liveHostEl;
    scheduleLiveWebviewSync();
  });

  $effect(() => {
    if (!liveHostEl || typeof ResizeObserver === "undefined") {
      return;
    }
    resizeObserver?.disconnect();
    resizeObserver = new ResizeObserver(() => {
      scheduleLiveWebviewSync();
    });
    resizeObserver.observe(liveHostEl);
    return () => {
      resizeObserver?.disconnect();
      resizeObserver = null;
    };
  });

  onMount(() => {
    const onResize = () => scheduleLiveWebviewSync();
    window.addEventListener("resize", onResize);
    scheduleLiveWebviewSync();
    return () => {
      window.removeEventListener("resize", onResize);
    };
  });

  onDestroy(() => {
    if (syncRafId !== null) {
      cancelAnimationFrame(syncRafId);
      syncRafId = null;
    }
    resizeObserver?.disconnect();
    resizeObserver = null;
    if (isTauriRuntime()) {
      void embeddedBrowserSetVisible(false).catch(() => {});
    }
  });

  async function handleAddressSubmit(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    const target = urlInput.trim();
    if (!target || !canDriveBrowser) return;
    if (viewMode !== "live") {
      await store.setBrowserViewMode("live");
    }
    const normalized = normalizeBrowserUrl(target);
    urlInput = normalized;
    lastSyncedUrl = normalized;
    await store.openOrNavigateBrowser(normalized, readHostBounds());
    scheduleLiveWebviewSync();
  }

  async function handleQuickLaunchSubmit(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    const target = quickLaunchInput.trim() || "http://localhost:3000";
    if (!canDriveBrowser) return;
    if (viewMode !== "live") {
      await store.setBrowserViewMode("live");
    }
    await store.openOrNavigateBrowser(target, readHostBounds());
    scheduleLiveWebviewSync();
  }

  async function launchPreset(url: string): Promise<void> {
    quickLaunchInput = url;
    if (!canDriveBrowser) return;
    if (viewMode !== "live") {
      await store.setBrowserViewMode("live");
    }
    await store.openOrNavigateBrowser(url, readHostBounds());
    scheduleLiveWebviewSync();
  }

  async function toggleSecondaryMode(mode: Exclude<BrowserViewMode, "live">): Promise<void> {
    const nextMode: BrowserViewMode = viewMode === mode ? "live" : mode;
    await store.setBrowserViewMode(nextMode);
  }

  function toggleDevToolsDrawer(): void {
    drawerOpen = !drawerOpen;
  }

  function selectDevToolsTab(tab: DevToolsTab): void {
    if (activeDevToolsTab === tab && drawerOpen) {
      return;
    }
    activeDevToolsTab = tab;
    drawerOpen = true;
  }

  function startDrawerResize(e: PointerEvent): void {
    e.preventDefault();
    resizingDrawer = true;
    const startY = e.clientY;
    const startHeight = drawerHeight;

    const onMove = (ev: PointerEvent) => {
      const delta = startY - ev.clientY;
      drawerHeight = Math.max(120, Math.min(440, startHeight + delta));
    };

    const onUp = () => {
      resizingDrawer = false;
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      scheduleLiveWebviewSync();
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  }

  function handleResizeKeydown(e: KeyboardEvent): void {
    if (e.key === "ArrowUp") {
      e.preventDefault();
      drawerHeight = Math.min(440, drawerHeight + 20);
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      drawerHeight = Math.max(120, drawerHeight - 20);
    }
  }
</script>

<div class="browser-root" class:resizing={resizingDrawer}>
  <!-- Clean Single-Row Omnibar Toolbar -->
  <header class="nav-bar">
    <div class="nav-actions">
      <button
        type="button"
        class="icon-btn"
        title="Back"
        aria-label="Back"
        disabled={!browser.active || !browser.canGoBack || browser.loading || !canDriveBrowser}
        onclick={() => void store.runBrowserNav("back")}
      >
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <path
            d="M10 3.5L5.5 8L10 12.5"
            stroke="currentColor"
            stroke-width="1.45"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </svg>
      </button>

      <button
        type="button"
        class="icon-btn"
        title="Forward"
        aria-label="Forward"
        disabled={!browser.active || !browser.canGoForward || browser.loading || !canDriveBrowser}
        onclick={() => void store.runBrowserNav("forward")}
      >
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <path
            d="M6 3.5L10.5 8L6 12.5"
            stroke="currentColor"
            stroke-width="1.45"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </svg>
      </button>

      <button
        type="button"
        class="icon-btn"
        title="Reload"
        aria-label="Reload page"
        disabled={!browser.active || browser.loading || !canDriveBrowser}
        onclick={() => void store.runBrowserNav("reload")}
      >
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <path
            d="M13 8a5 5 0 1 1-1.35-3.42M13 2.75V5.5H10.25"
            stroke="currentColor"
            stroke-width="1.35"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </svg>
      </button>
    </div>

    <form class="url-form" onsubmit={handleAddressSubmit}>
      {#if browser.loading}
        <span class="nav-spinner" aria-label="Loading"></span>
      {:else if originKind}
        <span
          class="origin-dot"
          class:local={originKind === "localhost"}
          title={originKind === "localhost" ? "Local development origin" : "External origin"}
          aria-hidden="true"
        ></span>
      {/if}

      <input
        type="text"
        class="url-input mono"
        bind:value={urlInput}
        placeholder="Search or enter URL (e.g. localhost:3000 or google.com)"
        aria-label="Browser URL"
        disabled={!canDriveBrowser}
        onfocus={(e) => e.currentTarget.select()}
      />
    </form>

    <div class="nav-right">
      <button
        type="button"
        class="icon-btn"
        class:active={viewMode === "dom"}
        title={viewMode === "dom" ? "Back to Live Browser" : "DOM Snapshot"}
        aria-label="Toggle DOM Snapshot"
        aria-pressed={viewMode === "dom"}
        disabled={!browser.active}
        onclick={() => void toggleSecondaryMode("dom")}
      >
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <path
            d="M5.5 4.5L2 8l3.5 3.5M10.5 4.5L14 8l-3.5 3.5M9 3.2L7 12.8"
            stroke="currentColor"
            stroke-width="1.35"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </svg>
      </button>

      <button
        type="button"
        class="icon-btn"
        class:active={viewMode === "agent"}
        title={viewMode === "agent" ? "Back to Live Browser" : "Agent CDP View"}
        aria-label="Toggle Agent View"
        aria-pressed={viewMode === "agent"}
        disabled={!browser.active}
        onclick={() => void toggleSecondaryMode("agent")}
      >
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <rect
            x="2.2"
            y="3.2"
            width="11.6"
            height="9.6"
            rx="1.8"
            stroke="currentColor"
            stroke-width="1.3"
          />
          <circle cx="8" cy="8" r="2" stroke="currentColor" stroke-width="1.3" />
        </svg>
      </button>

      <button
        type="button"
        class="icon-btn devtools-btn"
        class:active={drawerOpen}
        title={drawerOpen ? "Hide Console & Network" : "Show Console & Network"}
        aria-label="Toggle DevTools Drawer"
        aria-pressed={drawerOpen}
        onclick={toggleDevToolsDrawer}
      >
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <rect
            x="2"
            y="2.5"
            width="12"
            height="11"
            rx="1.8"
            stroke="currentColor"
            stroke-width="1.3"
          />
          <path
            d="M2.5 9.8H13.5M5 5.6L6.8 7L5 8.4"
            stroke="currentColor"
            stroke-width="1.3"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </svg>
        {#if totalErrors > 0}
          <span class="dt-btn-dot" aria-hidden="true"></span>
        {/if}
      </button>

      {#if browser.active}
        <button
          type="button"
          class="icon-btn close-icon"
          title="Close browser session"
          aria-label="Close browser session"
          disabled={!canDriveBrowser}
          onclick={() => void store.closeBrowserSession()}
        >
          <svg width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
            <path
              d="M4 4L12 12M12 4L4 12"
              stroke="currentColor"
              stroke-width="1.45"
              stroke-linecap="round"
            />
          </svg>
        </button>
      {/if}
    </div>
  </header>

  {#if browser.error}
    <div class="error-strip" role="alert">
      <span class="error-text mono">{browser.error}</span>
      <button
        type="button"
        class="error-dismiss"
        aria-label="Dismiss browser error"
        onclick={() => store.dismissBrowserError()}
      >
        ×
      </button>
    </div>
  {/if}

  {#if isSelfOriginWarning}
    <div class="info-strip" role="status">
      <span class="info-text">
        This URL is Axvel's own UI server; preview another local port or switch to Agent view
      </span>
      <button
        type="button"
        class="mini-btn mono"
        onclick={() => void store.setBrowserViewMode("agent")}
      >
        Agent View
      </button>
    </div>
  {/if}

  <!-- Main Viewport Area -->
  <div class="canvas-area" bind:this={canvasEl}>
    {#if !browser.active}
      <div class="idle-wrap">
        <div class="idle-card">
          <div class="idle-emblem mono" aria-hidden="true">◎</div>
          <div class="idle-title">Browser</div>
          <p class="idle-sub">
            Open local dev servers or external sites right inside Axvel. Agents can also inspect
            DOM state, console logs, and network traffic automatically.
          </p>

          <form class="idle-form" onsubmit={handleQuickLaunchSubmit}>
            <input
              type="text"
              class="idle-input mono"
              bind:value={quickLaunchInput}
              placeholder="http://localhost:3000 or google.com"
              aria-label="Quick launch URL"
              disabled={!canDriveBrowser || browser.loading}
            />
            <button
              type="submit"
              class="primary-cta"
              disabled={!canDriveBrowser || browser.loading}
            >
              {browser.loading ? "Opening…" : "Open"}
            </button>
          </form>

          <div class="preset-row">
            {#each QUICK_LAUNCH_URLS as preset (preset)}
              <button
                type="button"
                class="preset-chip mono"
                disabled={!canDriveBrowser || browser.loading}
                onclick={() => void launchPreset(preset)}
              >
                {preset}
              </button>
            {/each}
          </div>
        </div>
      </div>
    {:else if viewMode === "live"}
      <!-- Full-bleed native child Webview container -->
      <div class="live-viewport-host" bind:this={liveHostEl}>
        {#if !isTauriRuntime()}
          <div class="stage-empty">
            <span>Native embedded webview is available in the Axvel desktop app.</span>
            <button
              type="button"
              class="ghost-btn mono"
              onclick={() => void toggleSecondaryMode("agent")}
            >
              Switch to Agent View
            </button>
          </div>
        {:else if store.hasBlockingOverlay}
          <div class="stage-empty">
            <span>Live browser paused while modal overlay is open.</span>
          </div>
        {/if}
      </div>
    {:else if viewMode === "agent"}
      <div class="page-meta-bar">
        <span class="page-title" title={browser.title || browser.url}>
          {browser.title || browser.url || "Agent View"}
        </span>
        <div class="meta-actions">
          <span class="page-dims mono">
            {browser.viewport.width}×{browser.viewport.height}
          </span>
          <button
            type="button"
            class="mini-btn mono"
            disabled={!browser.cdpActive || !store.connection.connected}
            onclick={() => void store.refreshBrowserScreenshot()}
          >
            ↻ Shot
          </button>
          <button
            type="button"
            class="mini-btn mono"
            onclick={() => void store.setBrowserViewMode("live")}
          >
            Live
          </button>
        </div>
      </div>

      <div class="screenshot-stage">
        {#if browser.screenshotDataUrl}
          <img
            src={browser.screenshotDataUrl}
            alt={browser.title || browser.url || "Browser page preview"}
            class="screenshot-img"
          />
        {:else if browser.cdpError}
          <div class="stage-empty">
            <span class="stage-msg">{browser.cdpError}</span>
            <button
              type="button"
              class="ghost-btn mono"
              onclick={() => void store.setBrowserViewMode("live")}
            >
              Back to Live Browser
            </button>
          </div>
        {:else}
          <div class="stage-empty">
            {#if browser.loading}
              <span class="stage-spinner"></span>
              <span>Capturing CDP screenshot…</span>
            {:else}
              <span>No CDP screenshot captured yet.</span>
              <button
                type="button"
                class="ghost-btn mono"
                disabled={!store.connection.connected}
                onclick={() => void store.refreshBrowserScreenshot()}
              >
                Capture Screenshot
              </button>
            {/if}
          </div>
        {/if}
      </div>
    {:else}
      <div class="page-meta-bar">
        <span class="page-title" title={browser.snapshot?.title || browser.url}>
          {browser.snapshot?.title || browser.title || browser.url || "DOM Snapshot"}
        </span>
        <div class="meta-actions">
          <span class="page-dims mono">
            {browser.snapshot ? `${browser.snapshot.elements.length} elements` : "DOM"}
          </span>
          <button
            type="button"
            class="mini-btn mono"
            disabled={!browser.cdpActive || !store.connection.connected}
            onclick={() => void store.refreshBrowserSnapshot()}
          >
            ↻ DOM
          </button>
          <button
            type="button"
            class="mini-btn mono"
            onclick={() => void store.setBrowserViewMode("live")}
          >
            Live
          </button>
        </div>
      </div>

      <div class="snapshot-scroll">
        {#if browser.snapshot}
          <section class="snap-section">
            <div class="snap-label mono">
              Interactive Elements ({browser.snapshot.elements.length})
            </div>
            {#if browser.snapshot.elements.length === 0}
              <div class="snap-empty">No interactive elements detected on this page.</div>
            {:else}
              <div class="elem-list">
                {#each browser.snapshot.elements as el (el.index)}
                  <div class="elem-row" class:disabled={el.disabled}>
                    <span class="elem-idx mono">[{el.index}]</span>
                    <span class="elem-tag mono">&lt;{el.tag}&gt;</span>
                    {#if el.role}
                      <span class="elem-pill mono">{el.role}</span>
                    {/if}
                    {#if el.input_type}
                      <span class="elem-pill mono">{el.input_type}</span>
                    {/if}
                    <span class="elem-text" title={el.text}>{el.text || "(no label)"}</span>
                    <span class="elem-selector mono" title={el.selector}>{el.selector}</span>
                    {#if el.href}
                      <span class="elem-href mono" title={el.href}>{el.href}</span>
                    {/if}
                    {#if el.disabled}
                      <span class="elem-disabled mono">disabled</span>
                    {/if}
                  </div>
                {/each}
              </div>
            {/if}
          </section>

          <section class="snap-section">
            <div class="snap-label mono">Visible Page Text</div>
            <pre class="snap-text mono">{browser.snapshot.text || "(empty body text)"}</pre>
          </section>
        {:else if browser.cdpError}
          <div class="stage-empty">
            <span class="stage-msg">{browser.cdpError}</span>
            <button
              type="button"
              class="ghost-btn mono"
              onclick={() => void store.setBrowserViewMode("live")}
            >
              Back to Live Browser
            </button>
          </div>
        {:else}
          <div class="stage-empty">
            <span class="stage-spinner"></span>
            <span>Extracting DOM snapshot…</span>
          </div>
        {/if}
      </div>
    {/if}
  </div>

  <!-- Collapsible / Resizable Single-Line DevTools Drawer -->
  <section class="devtools-drawer" aria-label="Browser DevTools">
    {#if drawerOpen}
      <button
        type="button"
        class="drawer-resizer"
        aria-label="Resize DevTools drawer"
        title="Drag to resize DevTools drawer"
        onpointerdown={startDrawerResize}
        onkeydown={handleResizeKeydown}
      ></button>
    {/if}

    <div class="devtools-bar">
      <div class="devtools-tabs" role="tablist" aria-label="DevTools panels">
        <button
          type="button"
          role="tab"
          aria-selected={drawerOpen && activeDevToolsTab === "console"}
          class="dt-tab"
          class:active={drawerOpen && activeDevToolsTab === "console"}
          onclick={() => selectDevToolsTab("console")}
        >
          <span>Console</span>
          <span class="dt-count mono">{browser.consoleEntries.length}</span>
          {#if browser.consoleErrorCount > 0}
            <span class="dt-err mono">{browser.consoleErrorCount}</span>
          {/if}
        </button>

        <button
          type="button"
          role="tab"
          aria-selected={drawerOpen && activeDevToolsTab === "network"}
          class="dt-tab"
          class:active={drawerOpen && activeDevToolsTab === "network"}
          onclick={() => selectDevToolsTab("network")}
        >
          <span>Network</span>
          <span class="dt-count mono">{browser.networkEntries.length}</span>
          {#if browser.networkErrorCount > 0}
            <span class="dt-err mono">{browser.networkErrorCount}</span>
          {/if}
        </button>
      </div>

      <div class="devtools-controls">
        <label class="errors-toggle" title="Show errors only">
          <input type="checkbox" bind:checked={errorsOnly} />
          <span>Errors</span>
        </label>

        <button
          type="button"
          class="mini-btn mono"
          onclick={() => store.clearBrowserLogs(activeDevToolsTab)}
        >
          Clear
        </button>

        <button
          type="button"
          class="icon-btn small"
          title={drawerOpen ? "Collapse DevTools" : "Expand DevTools"}
          aria-label={drawerOpen ? "Collapse DevTools" : "Expand DevTools"}
          aria-expanded={drawerOpen}
          onclick={toggleDevToolsDrawer}
        >
          <svg
            width="12"
            height="12"
            viewBox="0 0 16 16"
            fill="none"
            aria-hidden="true"
            class:flipped={drawerOpen}
          >
            <path
              d="M4 10L8 6L12 10"
              stroke="currentColor"
              stroke-width="1.4"
              stroke-linecap="round"
              stroke-linejoin="round"
            />
          </svg>
        </button>
      </div>
    </div>

    {#if drawerOpen}
      <div class="devtools-body" style={`height: ${drawerHeight}px`}>
        {#if browser.cdpError}
          <div class="dt-cdp-notice mono" role="status">
            CDP telemetry unavailable: {browser.cdpError}
          </div>
        {:else if viewMode === "live" && isExternalCdpPaused}
          <div class="dt-cdp-notice" role="status">
            Live mode — click DOM or Agent View to attach CDP inspection
          </div>
        {/if}
        {#if activeDevToolsTab === "console"}
          {#if filteredConsole.length === 0}
            <div class="dt-empty">
              {errorsOnly ? "No console errors captured." : "No console entries captured."}
            </div>
          {:else}
            <div class="dt-list">
              {#each filteredConsole as entry, i (`${entry.ts}_${i}`)}
                <div
                  class="console-row mono"
                  class:is-err={entry.is_error || entry.level === "error"}
                  class:is-warn={entry.level === "warn"}
                >
                  <span class="dt-ts">{formatTimestamp(entry.ts)}</span>
                  <span
                    class="level-pill"
                    class:err={entry.is_error || entry.level === "error"}
                    class:warn={entry.level === "warn"}
                  >
                    {entry.level}
                  </span>
                  <span class="console-msg">{entry.text}</span>
                  {#if entry.source}
                    <span class="console-src" title={entry.source}>{entry.source}</span>
                  {/if}
                </div>
              {/each}
            </div>
          {/if}
        {:else if filteredNetwork.length === 0}
          <div class="dt-empty">
            {errorsOnly ? "No failed network requests." : "No network requests captured."}
          </div>
        {:else}
          <div class="dt-list">
            {#each filteredNetwork as entry, i (`${entry.request_id}_${i}`)}
              {@const err = isNetworkError(entry)}
              <div class="net-row mono" class:is-err={err}>
                <span class="net-method">{entry.method}</span>
                <span class="status-pill" class:err>
                  {entry.status ?? (entry.failed ? "ERR" : "—")}
                </span>
                {#if entry.resource_type}
                  <span class="net-type">{entry.resource_type}</span>
                {/if}
                <span class="net-url" title={entry.url}>{entry.url}</span>
                <span class="net-info">
                  {#if entry.error_text}
                    <span class="net-err-text" title={entry.error_text}>{entry.error_text}</span>
                  {:else if entry.status_text}
                    <span>{entry.status_text}</span>
                  {/if}
                  <span class="dt-ts">{formatTimestamp(entry.ts)}</span>
                </span>
              </div>
            {/each}
          </div>
        {/if}
      </div>
    {/if}
  </section>
</div>

<style>
  .browser-root {
    flex: 1;
    min-height: 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-canvas);
  }

  .browser-root.resizing {
    user-select: none;
  }

  .nav-bar {
    height: 38px;
    padding: 0 8px;
    background: var(--bg-chrome);
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
    min-width: 0;
  }

  .nav-actions,
  .nav-right {
    display: flex;
    align-items: center;
    gap: 2px;
    flex-shrink: 0;
  }

  .icon-btn {
    position: relative;
    width: 24px;
    height: 24px;
    border: 1px solid transparent;
    border-radius: var(--radius-xs);
    background: transparent;
    color: var(--text-secondary);
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }

  .icon-btn.small {
    width: 22px;
    height: 22px;
  }

  .icon-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .icon-btn.active {
    background: var(--bg-surface);
    border-color: var(--border-subtle);
    color: var(--text-primary);
  }

  .icon-btn.close-icon:hover:not(:disabled) {
    background: var(--status-err-bg);
    color: var(--status-err);
  }

  .icon-btn:disabled {
    opacity: 0.35;
    cursor: default;
  }

  .icon-btn svg.flipped {
    transform: rotate(180deg);
  }

  .dt-btn-dot {
    position: absolute;
    top: 3px;
    right: 3px;
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--status-err);
  }

  .url-form {
    flex: 1;
    min-width: 0;
    height: 27px;
    padding: 0 9px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    display: flex;
    align-items: center;
    gap: 7px;
  }

  .url-form:focus-within {
    border-color: var(--border-focus);
  }

  .url-input {
    flex: 1;
    min-width: 0;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 11.5px;
    outline: none;
  }

  .url-input::placeholder {
    color: var(--text-muted);
  }

  .origin-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--text-muted);
    flex-shrink: 0;
  }

  .origin-dot.local {
    background: var(--text-primary);
  }

  .nav-spinner,
  .stage-spinner {
    width: 12px;
    height: 12px;
    border-radius: 50%;
    border: 1.5px solid var(--border-strong);
    border-top-color: var(--text-primary);
    animation: spin 0.75s linear infinite;
    flex-shrink: 0;
  }

  .ghost-btn,
  .mini-btn {
    height: 24px;
    padding: 0 8px;
    border-radius: var(--radius-xs);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11px;
    flex-shrink: 0;
    white-space: nowrap;
  }

  .mini-btn {
    height: 22px;
    padding: 0 7px;
  }

  .ghost-btn:hover:not(:disabled),
  .mini-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .ghost-btn:disabled,
  .mini-btn:disabled {
    opacity: 0.4;
    cursor: default;
  }

  .error-strip {
    padding: 6px 12px;
    background: var(--status-err-bg);
    border-bottom: 1px solid rgba(248, 113, 113, 0.3);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-shrink: 0;
  }

  .error-text {
    font-size: 11.5px;
    color: var(--status-err);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .error-dismiss {
    width: 18px;
    height: 18px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--status-err);
    font-size: 14px;
    line-height: 1;
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }

  .error-dismiss:hover {
    background: rgba(248, 113, 113, 0.16);
  }

  .info-strip {
    padding: 6px 12px;
    background: var(--bg-surface);
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-shrink: 0;
  }

  .info-text {
    font-size: 11.5px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .canvas-area {
    flex: 1;
    min-height: 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-canvas);
  }

  .live-viewport-host {
    flex: 1;
    min-height: 0;
    min-width: 0;
    width: 100%;
    height: 100%;
    display: flex;
    background: var(--bg-canvas);
  }

  /* Idle Quick-Launch State */
  .idle-wrap {
    flex: 1;
    min-height: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    overflow-y: auto;
  }

  .idle-card {
    width: 100%;
    max-width: 440px;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    padding: 20px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .idle-emblem {
    width: 34px;
    height: 34px;
    border-radius: var(--radius-sm);
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    color: var(--text-primary);
    display: grid;
    place-items: center;
    font-size: 15px;
  }

  .idle-title {
    font-size: 15px;
    font-weight: 600;
    color: var(--text-primary);
    letter-spacing: -0.015em;
  }

  .idle-sub {
    margin: 0;
    font-size: 12.5px;
    line-height: 1.5;
    color: var(--text-secondary);
  }

  .idle-form {
    display: flex;
    gap: 8px;
    align-items: center;
  }

  .idle-input {
    flex: 1;
    min-width: 0;
    height: 34px;
    padding: 0 10px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-strong);
    background: var(--bg-canvas);
    color: var(--text-primary);
    font-size: 12px;
    outline: none;
  }

  .idle-input:focus {
    border-color: var(--border-focus);
  }

  .primary-cta {
    height: 34px;
    padding: 0 14px;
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
    cursor: default;
  }

  .preset-row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .preset-chip {
    height: 24px;
    padding: 0 8px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-chrome);
    color: var(--text-secondary);
    font-size: 11px;
  }

  .preset-chip:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  /* Secondary Agent & DOM Views */
  .page-meta-bar {
    height: 30px;
    padding: 0 10px;
    background: var(--bg-context-bar);
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-shrink: 0;
  }

  .page-title {
    font-size: 11.5px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }

  .meta-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .page-dims {
    font-size: 10.5px;
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .screenshot-stage {
    flex: 1;
    min-height: 0;
    padding: 12px;
    display: flex;
    align-items: center;
    justify-content: center;
    overflow: auto;
    background: var(--bg-canvas);
  }

  .screenshot-img {
    max-width: 100%;
    max-height: 100%;
    width: auto;
    height: auto;
    object-fit: contain;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
  }

  .stage-empty {
    margin: auto;
    max-width: 360px;
    padding: 16px;
    text-align: center;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    color: var(--text-muted);
    font-size: 12px;
  }

  .stage-msg {
    line-height: 1.45;
  }

  .snapshot-scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .snap-section {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .snap-label {
    font-size: 11px;
    font-weight: 600;
    color: var(--text-muted);
  }

  .snap-empty {
    font-size: 12px;
    color: var(--text-muted);
    padding: 8px 10px;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
  }

  .elem-list {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    overflow: hidden;
  }

  .elem-row {
    padding: 6px 10px;
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 11.5px;
    min-width: 0;
  }

  .elem-row:last-child {
    border-bottom: none;
  }

  .elem-row.disabled {
    opacity: 0.5;
  }

  .elem-idx {
    font-size: 10.5px;
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .elem-tag {
    font-size: 11px;
    color: var(--text-primary);
    flex-shrink: 0;
  }

  .elem-pill {
    font-size: 10px;
    padding: 1px 5px;
    border-radius: var(--radius-xs);
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .elem-text {
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 240px;
  }

  .elem-selector {
    color: var(--text-muted);
    font-size: 10.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex: 1;
    min-width: 0;
  }

  .elem-href {
    color: var(--text-secondary);
    font-size: 10.5px;
    max-width: 180px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .elem-disabled {
    font-size: 10px;
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .snap-text {
    margin: 0;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: 11.5px;
    line-height: 1.55;
    white-space: pre-wrap;
    word-break: break-word;
    user-select: text;
  }

  /* DevTools Drawer */
  .devtools-drawer {
    flex-shrink: 0;
    background: var(--bg-chrome);
    border-top: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
  }

  .drawer-resizer {
    width: 100%;
    height: 4px;
    padding: 0;
    border: none;
    cursor: row-resize;
    background: transparent;
    display: block;
    transition: background-color 110ms ease;
  }

  .drawer-resizer:hover,
  .drawer-resizer:focus-visible {
    background: var(--border-strong);
    outline: none;
  }

  .devtools-bar {
    height: 32px;
    padding: 0 8px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    white-space: nowrap;
    overflow: hidden;
  }

  .devtools-tabs {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
    white-space: nowrap;
  }

  .dt-tab {
    height: 24px;
    padding: 0 7px;
    border: 1px solid transparent;
    border-radius: var(--radius-xs);
    background: transparent;
    color: var(--text-muted);
    font-size: 11px;
    font-weight: 500;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    white-space: nowrap;
    flex-shrink: 0;
  }

  .dt-tab:hover {
    background: var(--bg-hover);
    color: var(--text-secondary);
  }

  .dt-tab.active {
    background: var(--bg-surface);
    border-color: var(--border-subtle);
    color: var(--text-primary);
  }

  .dt-count {
    font-size: 10px;
    padding: 0 5px;
    border-radius: 999px;
    background: var(--bg-canvas);
    color: var(--text-secondary);
  }

  .dt-err {
    font-size: 10px;
    padding: 0 5px;
    border-radius: 999px;
    background: var(--status-err-bg);
    color: var(--status-err);
  }

  .devtools-controls {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
    white-space: nowrap;
  }

  .errors-toggle {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 11px;
    color: var(--text-secondary);
    cursor: pointer;
    user-select: none;
    white-space: nowrap;
    flex-shrink: 0;
  }

  .devtools-body {
    border-top: 1px solid var(--border-subtle);
    background: var(--bg-canvas);
    overflow-y: auto;
    user-select: text;
  }

  .dt-cdp-notice {
    padding: 6px 10px;
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-muted);
    font-size: 11px;
    line-height: 1.4;
    word-break: break-word;
  }

  .dt-empty {
    padding: 18px 14px;
    font-size: 12px;
    color: var(--text-muted);
    text-align: center;
  }

  .dt-list {
    display: flex;
    flex-direction: column;
  }

  .console-row,
  .net-row {
    padding: 5px 10px;
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: flex-start;
    gap: 8px;
    font-size: 11px;
    line-height: 1.45;
  }

  .console-row.is-err,
  .net-row.is-err {
    background: var(--status-err-bg);
  }

  .console-row.is-warn {
    background: var(--bg-surface);
  }

  .dt-ts {
    color: var(--text-muted);
    flex-shrink: 0;
    font-size: 10.5px;
  }

  .level-pill,
  .status-pill {
    font-size: 10px;
    padding: 0 5px;
    border-radius: var(--radius-xs);
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    flex-shrink: 0;
    text-transform: lowercase;
  }

  .level-pill.err,
  .status-pill.err {
    background: var(--status-err-bg);
    border-color: rgba(248, 113, 113, 0.35);
    color: var(--status-err);
  }

  .level-pill.warn {
    color: var(--text-primary);
    border-color: var(--border-strong);
  }

  .console-msg {
    flex: 1;
    min-width: 0;
    color: var(--text-primary);
    white-space: pre-wrap;
    word-break: break-word;
  }

  .console-row.is-err .console-msg {
    color: var(--status-err);
  }

  .console-src {
    color: var(--text-muted);
    font-size: 10.5px;
    max-width: 220px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex-shrink: 0;
  }

  .net-method {
    width: 44px;
    color: var(--text-primary);
    font-weight: 600;
    flex-shrink: 0;
  }

  .net-type {
    color: var(--text-muted);
    font-size: 10.5px;
    flex-shrink: 0;
  }

  .net-url {
    flex: 1;
    min-width: 0;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .net-row.is-err .net-url {
    color: var(--status-err);
  }

  .net-info {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .net-err-text {
    color: var(--status-err);
    max-width: 180px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
</style>
