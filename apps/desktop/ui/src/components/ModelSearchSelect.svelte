<script lang="ts">
  import { tick } from "svelte";
  import { store } from "../lib/store.svelte";
  import type { ModelOption } from "../lib/types";

  interface PinnedOption {
    value: string;
    label: string;
    sublabel?: string;
    searchTerms?: string;
  }

  interface FlatEntry {
    key: string;
    value: string;
    label: string;
    sublabel: string;
    mono: boolean;
  }

  interface GroupSection {
    title: string;
    items: Array<FlatEntry & { flatIndex: number }>;
  }

  let {
    options,
    value,
    displayValue,
    pinnedOption,
    recentSpecs = [],
    placement = "top",
    align = "left",
    variant = "field",
    placeholder = "Search models or providers...",
    footerAction,
    open: controlledOpen,
    onOpenChange,
    onSelect,
    title,
    ariaLabel,
    disabled = false,
  }: {
    options: ModelOption[];
    value: string;
    displayValue?: string;
    pinnedOption?: PinnedOption;
    recentSpecs?: string[];
    placement?: "top" | "bottom";
    align?: "left" | "right";
    variant?: "pill" | "field";
    placeholder?: string;
    footerAction?: { label: string; onclick: () => void };
    open?: boolean;
    onOpenChange?: (next: boolean) => void;
    onSelect: (value: string) => void;
    title?: string;
    ariaLabel?: string;
    disabled?: boolean;
  } = $props();

  let internalOpen = $state(false);
  let query = $state("");
  let highlightIndex = $state(0);
  let rootEl: HTMLDivElement | undefined = $state();
  let triggerEl: HTMLButtonElement | undefined = $state();
  let searchEl: HTMLInputElement | undefined = $state();
  let listEl: HTMLDivElement | undefined = $state();

  let isOpen = $derived(controlledOpen !== undefined ? controlledOpen : internalOpen);

  function setOpen(next: boolean): void {
    if (disabled && next) return;
    if (controlledOpen === undefined) {
      internalOpen = next;
    }
    onOpenChange?.(next);
    if (next) {
      query = "";
      highlightIndex = 0;
      void tick().then(() => {
        searchEl?.focus();
      });
    } else {
      query = "";
    }
  }

  $effect(() => {
    if (isOpen) {
      void tick().then(() => {
        searchEl?.focus();
      });
      return store.registerBlockingOverlay();
    }
  });

  function providerGroupName(opt: ModelOption): string {
    if (opt.isLocal) return "Local";
    const hay = `${opt.providerId} ${opt.providerKind}`.toLowerCase();
    if (hay.includes("openrouter")) return "OpenRouter";
    if (hay.includes("openai")) return "OpenAI";
    if (hay.includes("anthropic")) return "Anthropic";
    if (hay.includes("gemini") || hay.includes("google")) return "Gemini";
    if (hay.includes("deepseek")) return "DeepSeek";
    if (hay.includes("groq")) return "Groq";
    if (hay.includes("mistral")) return "Mistral";
    if (hay.includes("together")) return "Together";
    if (hay.includes("xai") || hay.includes("grok")) return "xAI";
    return opt.providerId;
  }

  function matchesTokens(haystack: string, tokens: string[]): boolean {
    if (tokens.length === 0) return true;
    const lower = haystack.toLowerCase();
    return tokens.every((tok) => lower.includes(tok));
  }

  const MAX_UNFILTERED_ITEMS = 200;
  const MAX_FILTERED_ITEMS = 250;

  let viewModel = $derived.by(() => {
    const tokens = query
      .trim()
      .toLowerCase()
      .split(/\s+/)
      .filter((t) => t.length > 0);
    const hasQuery = tokens.length > 0;

    const flat: FlatEntry[] = [];
    const sections: GroupSection[] = [];
    let pinnedEntry: (FlatEntry & { flatIndex: number }) | null = null;

    if (pinnedOption) {
      const pinnedHay = `${pinnedOption.label} ${pinnedOption.sublabel ?? ""} ${pinnedOption.searchTerms ?? ""} ${pinnedOption.value}`;
      if (!hasQuery || matchesTokens(pinnedHay, tokens)) {
        const entry: FlatEntry = {
          key: `pinned::${pinnedOption.value}`,
          value: pinnedOption.value,
          label: pinnedOption.label,
          sublabel: pinnedOption.sublabel ?? "",
          mono: false,
        };
        const flatIndex = flat.length;
        flat.push(entry);
        pinnedEntry = { ...entry, flatIndex };
      }
    }

    const optionBySpec = new Map<string, ModelOption>();
    for (const opt of options) {
      optionBySpec.set(opt.spec, opt);
    }

    if (!hasQuery && recentSpecs.length > 0) {
      const recentItems: Array<FlatEntry & { flatIndex: number }> = [];
      for (const spec of recentSpecs.slice(0, 5)) {
        const opt = optionBySpec.get(spec);
        if (!opt) continue;
        const entry: FlatEntry = {
          key: `recent::${opt.spec}`,
          value: opt.spec,
          label: opt.label,
          sublabel: opt.providerId,
          mono: true,
        };
        const flatIndex = flat.length;
        flat.push(entry);
        recentItems.push({ ...entry, flatIndex });
      }
      if (recentItems.length > 0) {
        sections.push({ title: "Recent", items: recentItems });
      }
    }

    const grouped = new Map<string, ModelOption[]>();
    let totalMatches = 0;

    for (const opt of options) {
      const grp = providerGroupName(opt);
      if (hasQuery) {
        const hay = `${opt.spec} ${opt.label} ${opt.providerId} ${opt.providerKind} ${grp}`;
        if (!matchesTokens(hay, tokens)) continue;
      }
      totalMatches += 1;
      const bucket = grouped.get(grp);
      if (bucket) {
        bucket.push(opt);
      } else {
        grouped.set(grp, [opt]);
      }
    }

    const groupNames = Array.from(grouped.keys()).sort((a, b) => {
      if (a === "Local" && b !== "Local") return -1;
      if (b === "Local" && a !== "Local") return 1;
      return a.localeCompare(b);
    });

    const cap = hasQuery ? MAX_FILTERED_ITEMS : MAX_UNFILTERED_ITEMS;
    let renderedCount = 0;
    let truncated = false;

    for (const grp of groupNames) {
      if (renderedCount >= cap) {
        truncated = true;
        break;
      }
      const grpOpts = grouped.get(grp) ?? [];
      const items: Array<FlatEntry & { flatIndex: number }> = [];
      for (const opt of grpOpts) {
        if (renderedCount >= cap) {
          truncated = true;
          break;
        }
        const entry: FlatEntry = {
          key: `grp::${grp}::${opt.spec}`,
          value: opt.spec,
          label: opt.label,
          sublabel: opt.providerId,
          mono: true,
        };
        const flatIndex = flat.length;
        flat.push(entry);
        items.push({ ...entry, flatIndex });
        renderedCount += 1;
      }
      if (items.length > 0) {
        sections.push({ title: grp, items });
      }
    }

    return {
      pinnedEntry,
      sections,
      flat,
      totalMatches,
      truncated,
      hasQuery,
    };
  });

  $effect(() => {
    const len = viewModel.flat.length;
    if (len === 0) {
      highlightIndex = -1;
    } else if (highlightIndex < 0 || highlightIndex >= len) {
      highlightIndex = 0;
    }
  });

  let resolvedTriggerLabel = $derived.by(() => {
    if (displayValue !== undefined) return displayValue;
    if (pinnedOption && value === pinnedOption.value) {
      return pinnedOption.label;
    }
    const found = options.find((o) => o.spec === value);
    if (found) return `${found.label} (${found.providerId})`;
    if (value) {
      const idx = value.indexOf("::");
      return idx >= 0 ? `${value.slice(idx + 2)} (${value.slice(0, idx)})` : value;
    }
    return pinnedOption?.label ?? "Select model";
  });

  function choose(val: string): void {
    onSelect(val);
    setOpen(false);
    void tick().then(() => {
      triggerEl?.focus();
    });
  }

  function scrollHighlightedIntoView(idx: number): void {
    void tick().then(() => {
      const target = listEl?.querySelector<HTMLElement>(`[data-flat-idx="${idx}"]`);
      target?.scrollIntoView({ block: "nearest" });
    });
  }

  function handleSearchKeydown(e: KeyboardEvent): void {
    const len = viewModel.flat.length;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      if (len === 0) return;
      const next = highlightIndex < 0 ? 0 : (highlightIndex + 1) % len;
      highlightIndex = next;
      scrollHighlightedIntoView(next);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      if (len === 0) return;
      const next = highlightIndex <= 0 ? len - 1 : highlightIndex - 1;
      highlightIndex = next;
      scrollHighlightedIntoView(next);
    } else if (e.key === "Enter") {
      e.preventDefault();
      if (highlightIndex >= 0 && highlightIndex < len) {
        choose(viewModel.flat[highlightIndex].value);
      }
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      setOpen(false);
      void tick().then(() => {
        triggerEl?.focus();
      });
    }
  }

  function handleWindowClick(e: MouseEvent): void {
    if (!isOpen) return;
    const target = e.target as Node | null;
    if (target && rootEl?.contains(target)) return;
    setOpen(false);
  }
</script>

<svelte:window onclick={handleWindowClick} />

<div class="mss-root" bind:this={rootEl}>
  <button
    type="button"
    bind:this={triggerEl}
    class:mss-pill={variant === "pill"}
    class:mss-field={variant === "field"}
    {disabled}
    {title}
    aria-label={ariaLabel}
    aria-haspopup="listbox"
    aria-expanded={isOpen}
    onclick={() => setOpen(!isOpen)}
  >
    <span class="mss-trigger-label" class:mono={variant === "field"}>
      {resolvedTriggerLabel}
    </span>
    <span class="mss-chevron" aria-hidden="true">▾</span>
  </button>

  {#if isOpen}
    <div
      class="mss-popover"
      class:top={placement === "top"}
      class:bottom={placement === "bottom"}
      class:align-right={align === "right"}
      role="listbox"
      aria-label={ariaLabel ?? "Model selector"}
    >
      <div class="mss-search-wrap">
        <svg class="mss-search-icon" width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <circle cx="7" cy="7" r="4.8" stroke="currentColor" stroke-width="1.35" />
          <path d="M10.8 10.8L14 14" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" />
        </svg>
        <input
          bind:this={searchEl}
          type="text"
          class="mss-search"
          bind:value={query}
          {placeholder}
          oninput={() => {
            highlightIndex = 0;
          }}
          onkeydown={handleSearchKeydown}
        />
        {#if query}
          <button
            type="button"
            class="mss-clear"
            aria-label="Clear search"
            onclick={() => {
              query = "";
              highlightIndex = 0;
              searchEl?.focus();
            }}
          >
            ×
          </button>
        {/if}
      </div>

      <div class="mss-list" bind:this={listEl}>
        {#if viewModel.pinnedEntry}
          {@const entry = viewModel.pinnedEntry}
          <button
            type="button"
            role="option"
            aria-selected={value === entry.value || (!value && entry.value === "")}
            data-flat-idx={entry.flatIndex}
            class="mss-item"
            class:active={value === entry.value || (!value && entry.value === "")}
            class:highlighted={highlightIndex === entry.flatIndex}
            onmouseenter={() => (highlightIndex = entry.flatIndex)}
            onclick={() => choose(entry.value)}
          >
            <span class="mss-item-label">{entry.label}</span>
            {#if entry.sublabel}
              <span class="mss-item-sub mono">{entry.sublabel}</span>
            {/if}
          </button>
        {/if}

        {#if viewModel.sections.length > 0 && viewModel.pinnedEntry}
          <div class="mss-divider"></div>
        {/if}

        {#each viewModel.sections as section (section.title)}
          <div class="mss-group-head">{section.title}</div>
          {#each section.items as entry (entry.key)}
            <button
              type="button"
              role="option"
              aria-selected={value === entry.value}
              data-flat-idx={entry.flatIndex}
              class="mss-item"
              class:mono={entry.mono}
              class:active={value === entry.value}
              class:highlighted={highlightIndex === entry.flatIndex}
              onmouseenter={() => (highlightIndex = entry.flatIndex)}
              onclick={() => choose(entry.value)}
            >
              <span class="mss-item-label" title={entry.label}>{entry.label}</span>
              <span class="mss-item-sub">{entry.sublabel}</span>
            </button>
          {/each}
        {/each}

        {#if viewModel.flat.length === 0}
          <div class="mss-empty">No models match “{query.trim()}”.</div>
        {:else if viewModel.truncated}
          <div class="mss-cap-note mono">
            Showing {MAX_UNFILTERED_ITEMS} of {viewModel.totalMatches} models — type to filter all
          </div>
        {/if}
      </div>

      {#if footerAction}
        <div class="mss-divider"></div>
        <button
          type="button"
          class="mss-item mss-footer-btn"
          onclick={() => {
            setOpen(false);
            footerAction.onclick();
          }}
        >
          <span class="mss-item-label">{footerAction.label}</span>
        </button>
      {/if}
    </div>
  {/if}
</div>

<style>
  .mss-root {
    position: relative;
    display: inline-flex;
    align-items: center;
  }

  .mss-pill {
    height: 28px;
    padding: 0 10px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-context-bar);
    color: var(--text-secondary);
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    transition: background-color 110ms ease, color 110ms ease, border-color 110ms ease;
  }

  .mss-pill:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .mss-field {
    height: 30px;
    min-width: 240px;
    max-width: 300px;
    padding: 0 9px;
    border-radius: 6px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: 12px;
    display: inline-flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    transition: background-color 110ms ease, border-color 110ms ease;
  }

  .mss-field:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .mss-pill:disabled,
  .mss-field:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .mss-trigger-label {
    max-width: 220px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    text-align: left;
  }

  .mss-pill .mss-trigger-label {
    max-width: 190px;
  }

  .mss-chevron {
    font-size: 10px;
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .mss-popover {
    position: absolute;
    left: 0;
    z-index: 70;
    width: 340px;
    max-width: min(360px, calc(100vw - 32px));
    padding: 6px;
    border-radius: var(--radius-md);
    background: var(--bg-surface);
    border: 1px solid var(--border-strong);
    box-shadow: 0 18px 44px rgba(0, 0, 0, 0.78);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .mss-popover.top {
    bottom: calc(100% + 6px);
  }

  .mss-popover.bottom {
    top: calc(100% + 6px);
  }

  .mss-popover.align-right {
    left: auto;
    right: 0;
  }

  .mss-search-wrap {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 8px;
    height: 30px;
    border-radius: 7px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
  }

  .mss-search-wrap:focus-within {
    border-color: var(--border-strong);
  }

  .mss-search-icon {
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .mss-search {
    flex: 1;
    min-width: 0;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 12px;
    outline: none;
  }

  .mss-search::placeholder {
    color: var(--text-muted);
  }

  .mss-clear {
    border: none;
    background: transparent;
    color: var(--text-muted);
    padding: 0 2px;
    font-size: 14px;
    line-height: 1;
  }

  .mss-clear:hover {
    color: var(--text-primary);
  }

  .mss-list {
    max-height: 270px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 1px;
    padding-right: 2px;
  }

  .mss-group-head {
    padding: 6px 8px 3px;
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--text-muted);
  }

  .mss-item {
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
    width: 100%;
  }

  .mss-item:hover,
  .mss-item.highlighted,
  .mss-item.active {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .mss-item.active {
    box-shadow: inset 2px 0 0 var(--cta-bg);
  }

  .mss-item-label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }

  .mss-item-sub {
    font-size: 10.5px;
    color: var(--text-muted);
    max-width: 115px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex-shrink: 0;
  }

  .mss-divider {
    height: 1px;
    background: var(--border-subtle);
    margin: 2px 2px;
  }

  .mss-empty,
  .mss-cap-note {
    padding: 10px 8px;
    font-size: 11px;
    color: var(--text-muted);
    text-align: center;
  }

  .mss-footer-btn {
    color: var(--text-secondary);
  }
</style>
