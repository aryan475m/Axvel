<script lang="ts">
  import { renderMarkdown } from "../lib/markdown";

  interface Props {
    content: string;
  }

  let { content }: Props = $props();
  let html = $derived(renderMarkdown(content));

  function handleClick(e: MouseEvent): void {
    const target = e.target as HTMLElement | null;
    const btn = target?.closest("[data-copy-code]") as HTMLButtonElement | null;
    if (!btn) return;

    const frame = btn.closest(".code-frame");
    const code = frame?.querySelector("pre code")?.textContent ?? "";
    if (!code) return;

    void navigator.clipboard.writeText(code).then(() => {
      const prev = btn.textContent;
      btn.textContent = "Copied";
      setTimeout(() => {
        btn.textContent = prev || "Copy";
      }, 1400);
    });
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="md-prose" onclick={handleClick}>
  {@html html}
</div>
