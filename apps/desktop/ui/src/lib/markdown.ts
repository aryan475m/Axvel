import DOMPurify from "dompurify";
import { Marked, type Tokens } from "marked";

const FILE_EXT_PATTERN =
  /^[a-zA-Z0-9._\\/-]+\.(rs|ts|tsx|js|jsx|mjs|svelte|py|toml|json|md|css|scss|html|sql|yaml|yml|sh|ps1)$/;

function escapeHtml(raw: string): string {
  return raw
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function formatDiffLines(code: string): string {
  return code
    .split("\n")
    .map((line) => {
      const escaped = escapeHtml(line);
      if (line.startsWith("+") && !line.startsWith("+++")) {
        return `<span class="diff-add">${escaped}</span>`;
      }
      if (line.startsWith("-") && !line.startsWith("---")) {
        return `<span class="diff-del">${escaped}</span>`;
      }
      return escaped;
    })
    .join("\n");
}

const markedInstance = new Marked({
  gfm: true,
  breaks: true,
  renderer: {
    code({ text, lang }: Tokens.Code): string {
      const cleanLang = (lang ?? "").trim().split(/\s+/)[0] || "text";
      const isDiff = cleanLang === "diff" || cleanLang === "patch";
      const body = isDiff ? formatDiffLines(text) : escapeHtml(text);
      return `<div class="code-frame"><div class="code-frame-head"><span class="code-lang mono">${escapeHtml(
        cleanLang,
      )}</span><button type="button" class="copy-code-btn" data-copy-code>Copy</button></div><pre><code>${body}</code></pre></div>`;
    },
    codespan({ text }: Tokens.Codespan): string {
      const trimmed = text.trim();
      const match = FILE_EXT_PATTERN.exec(trimmed);
      if (match && !trimmed.includes(" ") && !trimmed.includes("://")) {
        const ext = match[1].toLowerCase();
        return `<span class="file-chip mono"><span class="file-dot" data-ext="${escapeHtml(
          ext,
        )}"></span>${escapeHtml(trimmed)}</span>`;
      }
      return `<code>${escapeHtml(text)}</code>`;
    },
  },
});

export function renderMarkdown(source: string): string {
  if (!source) return "";
  const raw = markedInstance.parse(source, { async: false });
  return DOMPurify.sanitize(raw, {
    ADD_ATTR: ["data-copy-code", "data-ext"],
  });
}
