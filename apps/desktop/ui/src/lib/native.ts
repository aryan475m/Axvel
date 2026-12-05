import { invoke } from "@tauri-apps/api/core";

let guardsInstalled = false;

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) {
    return false;
  }
  return Boolean(
    target.closest('input, textarea, [contenteditable=""], [contenteditable="true"]'),
  );
}

function isInsideTerminal(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) {
    return false;
  }
  return Boolean(target.closest(".terminal-surface, .xterm"));
}

function hasActiveTextSelection(): boolean {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed) {
    return false;
  }
  return selection.toString().trim().length > 0;
}

export function installNativeShellGuards(): void {
  if (guardsInstalled || typeof window === "undefined") {
    return;
  }
  guardsInstalled = true;

  // Suppress WebView2 browser context menu everywhere except editable inputs or active text selections.
  // Never show browser context menu inside xterm's hidden textarea.
  window.addEventListener(
    "contextmenu",
    (event) => {
      if (isInsideTerminal(event.target)) {
        event.preventDefault();
        return;
      }
      if (isEditableElement(event.target) || hasActiveTextSelection()) {
        return;
      }
      event.preventDefault();
    },
    { capture: true },
  );

  // Block browser-only shortcuts (print, save, reload, history navigation, view-source, and release DevTools).
  window.addEventListener(
    "keydown",
    (event) => {
      const mod = event.ctrlKey || event.metaKey;
      const key = event.key.toLowerCase();

      if (mod && (key === "p" || key === "s" || key === "r" || key === "u")) {
        event.preventDefault();
        return;
      }

      if (event.key === "F5") {
        event.preventDefault();
        return;
      }

      if (event.altKey && (event.key === "ArrowLeft" || event.key === "ArrowRight")) {
        event.preventDefault();
        return;
      }

      if (isInsideTerminal(event.target) && mod && event.shiftKey && key === "c") {
        // Let TerminalView handle Ctrl+Shift+C copy without opening DevTools.
        return;
      }

      const isDevToolsCombo =
        event.key === "F12" ||
        (mod && event.shiftKey && (key === "i" || key === "j" || key === "c"));
      if (isDevToolsCombo) {
        event.preventDefault();
        if (import.meta.env.DEV && "__TAURI_INTERNALS__" in window) {
          void invoke("toggle_devtools").catch(() => {});
        }
      }
    },
    { capture: true },
  );

  // Prevent browser ghost-dragging of chrome icons, links, and titlebar controls.
  window.addEventListener(
    "dragstart",
    (event) => {
      if (isEditableElement(event.target)) {
        return;
      }
      if (
        event.target instanceof Element &&
        event.target.closest('img, svg, a, button, [data-tauri-drag-region]')
      ) {
        event.preventDefault();
      }
    },
    { capture: true },
  );
}
