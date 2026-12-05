export interface FileBadgeInfo {
  label: string;
  color: string;
  lang: string;
}

export function splitFilePath(path: string): { base: string; dir: string; ext: string } {
  const norm = path.replace(/\\/g, "/");
  const idx = norm.lastIndexOf("/");
  const base = idx >= 0 ? norm.slice(idx + 1) : norm;
  const dir = idx >= 0 ? norm.slice(0, idx) : "";
  const dot = base.lastIndexOf(".");
  const ext = dot > 0 ? base.slice(dot + 1).toLowerCase() : "";
  return { base, dir, ext };
}

export function getFileBadge(path: string): FileBadgeInfo {
  const { base, ext } = splitFilePath(path);
  const lowerBase = base.toLowerCase();
  if (lowerBase === "cargo.toml" || lowerBase === "cargo.lock") {
    return { label: "RS", color: "#dea584", lang: "toml" };
  }
  if (lowerBase === "dockerfile" || lowerBase.startsWith("dockerfile.")) {
    return { label: "DK", color: "#38bdf8", lang: "shell" };
  }

  switch (ext) {
    case "rs":
      return { label: "RS", color: "#dea584", lang: "rust" };
    case "ts":
    case "mts":
    case "cts":
      return { label: "TS", color: "#60a5fa", lang: "typescript" };
    case "tsx":
      return { label: "TX", color: "#60a5fa", lang: "typescript" };
    case "js":
    case "mjs":
    case "cjs":
      return { label: "JS", color: "#facc15", lang: "javascript" };
    case "jsx":
      return { label: "JX", color: "#facc15", lang: "javascript" };
    case "svelte":
      return { label: "SV", color: "#fb7185", lang: "svelte" };
    case "py":
    case "pyi":
      return { label: "PY", color: "#4ade80", lang: "python" };
    case "toml":
      return { label: "TM", color: "#a78bfa", lang: "toml" };
    case "json":
    case "jsonc":
      return { label: "JS", color: "#a78bfa", lang: "json" };
    case "yaml":
    case "yml":
      return { label: "YM", color: "#a78bfa", lang: "yaml" };
    case "md":
    case "mdx":
      return { label: "MD", color: "#9ca3af", lang: "markdown" };
    case "css":
    case "scss":
      return { label: "CS", color: "#38bdf8", lang: "css" };
    case "html":
    case "htm":
    case "xml":
    case "svg":
      return { label: "HT", color: "#fb923c", lang: "html" };
    case "sql":
      return { label: "SQ", color: "#34d399", lang: "sql" };
    case "c":
    case "h":
      return { label: "C", color: "#93c5fd", lang: "c" };
    case "cpp":
    case "cc":
    case "cxx":
    case "hpp":
      return { label: "C+", color: "#60a5fa", lang: "cpp" };
    case "sh":
    case "bash":
    case "zsh":
    case "ps1":
      return { label: "SH", color: "#4ade80", lang: "shell" };
    default:
      return { label: "•", color: "#71717a", lang: "text" };
  }
}

export function formatFileSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(kb >= 100 ? 0 : 1)} KB`;
  return `${(kb / 1024).toFixed(1)} MB`;
}
