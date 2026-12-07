const GOOGLE_SEARCH_BASE = "https://www.google.com/search?q=";

const FILE_LIKE_TLDS = new Set([
  "svelte",
  "ts",
  "tsx",
  "js",
  "jsx",
  "mjs",
  "cjs",
  "rs",
  "toml",
  "json",
  "jsonc",
  "yaml",
  "yml",
  "lock",
  "md",
  "txt",
  "css",
  "scss",
  "html",
  "xml",
  "svg",
  "png",
  "jpg",
  "jpeg",
  "gif",
  "webp",
  "ico",
  "sql",
  "env",
  "log",
  "sh",
  "ps1",
  "bat",
  "cmd",
  "py",
  "go",
  "java",
  "c",
  "h",
  "cpp",
  "hpp",
  "wasm",
  "gguf",
]);

function buildSearchUrl(query: string): string {
  return `${GOOGLE_SEARCH_BASE}${encodeURIComponent(query)}`;
}

function isValidPort(port: string): boolean {
  if (!/^\d{1,5}$/.test(port)) return false;
  const num = Number(port);
  return num >= 1 && num <= 65535;
}

function splitHostAndPort(authority: string): { host: string; port?: string } | null {
  if (!authority) return null;
  const colonIdx = authority.indexOf(":");
  if (colonIdx === -1) {
    return { host: authority };
  }
  if (authority.indexOf(":", colonIdx + 1) !== -1) {
    return null;
  }
  const host = authority.slice(0, colonIdx);
  const port = authority.slice(colonIdx + 1);
  if (!host || !isValidPort(port)) return null;
  return { host, port };
}

function isValidIpv4(host: string): boolean {
  const parts = host.split(".");
  if (parts.length !== 4) return false;
  return parts.every((part) => /^\d{1,3}$/.test(part) && Number(part) <= 255);
}

function isLoopbackTarget(input: string): boolean {
  if (/\s/.test(input)) return false;
  const authority = input.split(/[/?#]/, 1)[0] ?? "";
  const ipv6Match = /^\[::1\](?::(\d+))?$/.exec(authority);
  if (ipv6Match) {
    return ipv6Match[1] === undefined || isValidPort(ipv6Match[1]);
  }
  const split = splitHostAndPort(authority);
  if (!split) return false;
  const host = split.host.toLowerCase();
  if (host === "localhost" || host === "127.0.0.1" || host === "0.0.0.0") {
    return true;
  }
  return /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)*\.localhost$/.test(
    host,
  );
}

function isValidDomainHost(host: string): boolean {
  if (!host.includes(".")) return false;
  const labels = host.split(".");
  if (labels.length < 2) return false;
  if (
    labels.some(
      (label) =>
        label.length < 1 ||
        label.length > 63 ||
        !/^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/i.test(label),
    )
  ) {
    return false;
  }
  const tld = labels[labels.length - 1] ?? "";
  return /^(?:[a-z]{2,24}|xn--[a-z0-9]{2,59})$/i.test(tld);
}

/**
 * Normalize omnibar input into a navigable URL or a Google search query URL:
 * - Explicit scheme (`http://`, `https://`, `about:`, `data:`, `file://`) -> preserved
 * - Loopback (`localhost`, `127.0.0.1`, `[::1]`, `0.0.0.0`, `*.localhost`) -> `http://...`
 * - Valid dotted domain or IPv4 host without whitespace -> `https://...`
 * - Everything else (plain words, phrases, invalid hosts) -> Google search URL
 */
export function normalizeBrowserUrl(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "about:blank";
  if (/^(https?:\/\/|about:|data:|file:\/\/)/i.test(trimmed)) {
    return trimmed;
  }
  if (!/\s/.test(trimmed)) {
    if (isLoopbackTarget(trimmed)) {
      return `http://${trimmed}`;
    }
    const authority = trimmed.split(/[/?#]/, 1)[0] ?? "";
    const split = splitHostAndPort(authority);
    if (split && (isValidIpv4(split.host) || isValidDomainHost(split.host))) {
      return `https://${trimmed}`;
    }
  }
  return buildSearchUrl(trimmed);
}

/**
 * True when `raw` has an explicit HTTP(S)/`about:` scheme or targets a loopback host.
 */
export function isExplicitUrl(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed || /\s/.test(trimmed)) return false;
  if (/^(https?:\/\/|about:)/i.test(trimmed)) return true;
  return isLoopbackTarget(trimmed);
}

/**
 * True when `raw` looks like a URL or bare domain (e.g. `google.com` or `localhost:5173`)
 * rather than a workspace search query or filename.
 */
export function looksLikeUrlOrDomain(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed || /\s/.test(trimmed)) return false;
  if (isExplicitUrl(trimmed)) return true;

  const authority = trimmed.split(/[/?#]/, 1)[0] ?? "";
  const split = splitHostAndPort(authority);
  if (!split) return false;
  if (isValidIpv4(split.host)) return true;
  if (!isValidDomainHost(split.host)) return false;

  const labels = split.host.split(".");
  const tld = (labels[labels.length - 1] ?? "").toLowerCase();
  return !FILE_LIKE_TLDS.has(tld);
}

/**
 * True when `rawUrl` matches the Axvel UI's own `window.location.origin`.
 */
export function isSelfOriginUrl(rawUrl: string): boolean {
  if (typeof window === "undefined") return false;
  const selfOrigin = window.location?.origin;
  if (!selfOrigin || selfOrigin === "null") return false;
  try {
    const parsed = new URL(normalizeBrowserUrl(rawUrl));
    return parsed.origin === selfOrigin;
  } catch {
    return false;
  }
}

/**
 * True when `rawUrl` parses as an `http:` or `https:` URL pointing at a local loopback host.
 */
export function isLocalhostUrl(rawUrl: string): boolean {
  const trimmed = rawUrl.trim();
  if (!trimmed) return false;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return false;
    }
    const host = parsed.hostname.toLowerCase();
    return (
      host === "localhost" ||
      host === "127.0.0.1" ||
      host === "::1" ||
      host === "[::1]" ||
      host === "0.0.0.0" ||
      host.endsWith(".localhost")
    );
  } catch {
    return false;
  }
}

/**
 * True ONLY for local loopback dev server URLs (`localhost`, `127.0.0.1`, `[::1]`)
 * excluding Axvel's own UI origin.
 */
export function isAutoSyncLocalDevUrl(rawUrl: string): boolean {
  return isLocalhostUrl(rawUrl) && !isSelfOriginUrl(rawUrl);
}

/**
 * True when two URL strings refer to the same normalized URL target.
 */
export function urlsHaveSameTarget(a: string, b: string | null | undefined): boolean {
  if (!a || !b) return false;
  if (a === b) return true;
  try {
    return new URL(a).href === new URL(b).href;
  } catch {
    return false;
  }
}
