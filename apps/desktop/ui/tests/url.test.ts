import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  isExplicitUrl,
  looksLikeUrlOrDomain,
  normalizeBrowserUrl,
} from "../src/lib/url.ts";

describe("normalizeBrowserUrl", () => {
  it("routes single words and multi-word phrases to Google search", () => {
    assert.equal(normalizeBrowserUrl("a"), "https://www.google.com/search?q=a");
    assert.equal(
      normalizeBrowserUrl("rust tauri"),
      "https://www.google.com/search?q=rust%20tauri",
    );
    assert.equal(
      normalizeBrowserUrl("  how does svelte 5 work?  "),
      "https://www.google.com/search?q=how%20does%20svelte%205%20work%3F",
    );
    assert.equal(
      normalizeBrowserUrl("localhost is down"),
      "https://www.google.com/search?q=localhost%20is%20down",
    );
  });

  it("treats invalid host syntax as a search query", () => {
    assert.equal(
      normalizeBrowserUrl(".com"),
      "https://www.google.com/search?q=.com",
    );
    assert.equal(
      normalizeBrowserUrl("foo."),
      "https://www.google.com/search?q=foo.",
    );
    assert.equal(
      normalizeBrowserUrl("foo..bar"),
      "https://www.google.com/search?q=foo..bar",
    );
    assert.equal(
      normalizeBrowserUrl("a.b"),
      "https://www.google.com/search?q=a.b",
    );
    assert.equal(
      normalizeBrowserUrl("999.999.999.999"),
      "https://www.google.com/search?q=999.999.999.999",
    );
    assert.equal(
      normalizeBrowserUrl("google.com:99999"),
      "https://www.google.com/search?q=google.com%3A99999",
    );
  });

  it("preserves explicit schemes and blank input", () => {
    assert.equal(normalizeBrowserUrl(""), "about:blank");
    assert.equal(normalizeBrowserUrl("   "), "about:blank");
    assert.equal(normalizeBrowserUrl("http://example.com"), "http://example.com");
    assert.equal(
      normalizeBrowserUrl("https://example.com/path?q=1"),
      "https://example.com/path?q=1",
    );
    assert.equal(normalizeBrowserUrl("about:blank"), "about:blank");
  });

  it("prepends http:// for loopback targets", () => {
    assert.equal(normalizeBrowserUrl("localhost"), "http://localhost");
    assert.equal(normalizeBrowserUrl("localhost:3000"), "http://localhost:3000");
    assert.equal(
      normalizeBrowserUrl("localhost:3000/api?x=1"),
      "http://localhost:3000/api?x=1",
    );
    assert.equal(
      normalizeBrowserUrl("127.0.0.1:8080/health"),
      "http://127.0.0.1:8080/health",
    );
    assert.equal(
      normalizeBrowserUrl("[::1]:5173/app"),
      "http://[::1]:5173/app",
    );
    assert.equal(
      normalizeBrowserUrl("app.localhost:4000"),
      "http://app.localhost:4000",
    );
  });

  it("prepends https:// for dotted domains and IPv4 hosts", () => {
    assert.equal(normalizeBrowserUrl("google.com"), "https://google.com");
    assert.equal(
      normalizeBrowserUrl("github.com/aryan475m"),
      "https://github.com/aryan475m",
    );
    assert.equal(
      normalizeBrowserUrl("docs.rs/tokio"),
      "https://docs.rs/tokio",
    );
    assert.equal(normalizeBrowserUrl("192.168.1.1"), "https://192.168.1.1");
    assert.equal(
      normalizeBrowserUrl("192.168.1.1:8080/status"),
      "https://192.168.1.1:8080/status",
    );
  });
});

describe("isExplicitUrl and looksLikeUrlOrDomain", () => {
  it("recognizes explicit URLs and loopback targets", () => {
    assert.equal(isExplicitUrl("https://google.com"), true);
    assert.equal(isExplicitUrl("about:blank"), true);
    assert.equal(isExplicitUrl("localhost:3000"), true);
    assert.equal(isExplicitUrl("127.0.0.1:8080"), true);
    assert.equal(isExplicitUrl("[::1]:5173"), true);
    assert.equal(isExplicitUrl("google.com"), false);
    assert.equal(isExplicitUrl("rust tauri"), false);
    assert.equal(isExplicitUrl("a"), false);
  });

  it("distinguishes domains and IPv4 hosts from file names and queries", () => {
    assert.equal(looksLikeUrlOrDomain("google.com"), true);
    assert.equal(looksLikeUrlOrDomain("192.168.1.1"), true);
    assert.equal(looksLikeUrlOrDomain("localhost:3000"), true);
    assert.equal(looksLikeUrlOrDomain("BrowserTab.svelte"), false);
    assert.equal(looksLikeUrlOrDomain("Cargo.toml"), false);
    assert.equal(looksLikeUrlOrDomain("rust tauri"), false);
    assert.equal(looksLikeUrlOrDomain("a"), false);
  });
});
