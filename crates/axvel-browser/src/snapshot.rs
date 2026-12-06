//! Compact DOM snapshot formatting and PNG header inspection helpers.

use axvel_protocol::methods::BrowserSnapshotResult;

/// JavaScript snippet evaluated inside the page to extract a compact, token-bounded
/// interactive DOM snapshot and visible text summary.
pub const DOM_SNAPSHOT_JS: &str = r##"(() => {
  const MAX_TEXT_CHARS = 8000;
  const MAX_ELEM_TEXT = 120;
  const MAX_ELEMENTS = 100;

  const clean = (s, maxLen) => {
    const collapsed = String(s || "").replace(/\s+/g, " ").trim();
    if (!maxLen || collapsed.length <= maxLen) return collapsed;
    return collapsed.slice(0, maxLen) + "…";
  };

  const cssEscape = (v) => {
    if (typeof CSS !== "undefined" && CSS.escape) return CSS.escape(v);
    return String(v).replace(/[^a-zA-Z0-9_-]/g, "\\$&");
  };

  const isUnique = (sel) => {
    try {
      return document.querySelectorAll(sel).length === 1;
    } catch (_) {
      return false;
    }
  };

  const buildSelector = (el) => {
    if (el.id) {
      const byId = "#" + cssEscape(el.id);
      if (isUnique(byId)) return byId;
    }
    const tag = el.tagName.toLowerCase();
    const testId = el.getAttribute("data-testid");
    if (testId) {
      const byTestId = `${tag}[data-testid="${testId.replace(/"/g, '\\"')}"]`;
      if (isUnique(byTestId)) return byTestId;
    }
    const name = el.getAttribute("name");
    if (name) {
      const byName = `${tag}[name="${name.replace(/"/g, '\\"')}"]`;
      if (isUnique(byName)) return byName;
    }
    const parts = [];
    let cur = el;
    while (cur && cur.nodeType === Node.ELEMENT_NODE && cur !== document.documentElement) {
      const curTag = cur.tagName.toLowerCase();
      if (cur.id) {
        const anchor = "#" + cssEscape(cur.id);
        if (isUnique(anchor)) {
          parts.unshift(anchor);
          break;
        }
      }
      let idx = 1;
      let sib = cur.previousElementSibling;
      while (sib) {
        if (sib.tagName === cur.tagName) idx += 1;
        sib = sib.previousElementSibling;
      }
      parts.unshift(`${curTag}:nth-of-type(${idx})`);
      const candidate = parts.join(" > ");
      if (isUnique(candidate)) return candidate;
      cur = cur.parentElement;
    }
    return parts.join(" > ");
  };

  const isVisible = (el) => {
    const style = window.getComputedStyle(el);
    if (style.display === "none" || style.visibility === "hidden" || style.opacity === "0") {
      return false;
    }
    const rect = el.getBoundingClientRect();
    return rect.width > 0 || rect.height > 0;
  };

  const interactiveSelector = [
    "a[href]",
    "button",
    "input",
    "textarea",
    "select",
    "[role='button']",
    "[role='link']",
    "[role='textbox']",
    "[role='checkbox']",
    "[role='radio']",
    "[role='tab']",
    "[role='menuitem']",
    "[onclick]",
    "summary"
  ].join(",");

  const elements = [];
  const nodes = document.querySelectorAll(interactiveSelector);
  for (const el of nodes) {
    if (elements.length >= MAX_ELEMENTS) break;
    if (!isVisible(el)) continue;

    const tag = el.tagName.toLowerCase();
    const role = el.getAttribute("role") || null;
    const inputType = tag === "input" ? (el.getAttribute("type") || "text").toLowerCase() : null;
    const aria = el.getAttribute("aria-label");
    const placeholder = el.getAttribute("placeholder");
    const rawLabel = aria || el.innerText || el.textContent || placeholder || el.getAttribute("title") || "";
    const text = clean(rawLabel, MAX_ELEM_TEXT);
    const href = tag === "a" ? el.getAttribute("href") : null;

    let value = null;
    if (tag === "input" || tag === "textarea" || tag === "select") {
      if (inputType === "password") {
        value = el.value ? "***" : "";
      } else {
        value = clean(el.value || "", MAX_ELEM_TEXT);
      }
    }

    elements.push({
      index: elements.length + 1,
      tag,
      role,
      selector: buildSelector(el),
      text,
      href,
      input_type: inputType,
      value,
      disabled: Boolean(el.disabled || el.getAttribute("aria-disabled") === "true")
    });
  }

  const bodyText = document.body ? (document.body.innerText || document.body.textContent || "") : "";
  return {
    url: window.location.href || "",
    title: document.title || "",
    text: clean(bodyText, MAX_TEXT_CHARS),
    elements
  };
})()"##;

/// Render a compact, token-efficient summary of a [`BrowserSnapshotResult`] for agent tools.
#[must_use]
pub fn format_snapshot_for_agent(
    snapshot: &BrowserSnapshotResult,
    console_errors: usize,
    network_errors: usize,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("URL: {}\n", snapshot.url));
    out.push_str(&format!("Title: {}\n", snapshot.title));
    out.push_str(&format!(
        "Errors: console={console_errors}, network={network_errors}\n"
    ));

    out.push_str(&format!(
        "\nInteractive elements ({}):\n",
        snapshot.elements.len()
    ));
    if snapshot.elements.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for el in &snapshot.elements {
            let mut meta = Vec::new();
            if let Some(ref it) = el.input_type {
                meta.push(format!("type={it}"));
            }
            if let Some(ref role) = el.role {
                meta.push(format!("role={role}"));
            }
            if let Some(ref href) = el.href {
                meta.push(format!("href={href}"));
            }
            if let Some(ref val) = el.value
                && !val.is_empty()
            {
                meta.push(format!("val=\"{val}\""));
            }
            if el.disabled {
                meta.push("disabled".to_owned());
            }
            let meta_str = if meta.is_empty() {
                String::new()
            } else {
                format!(" [{}]", meta.join(", "))
            };
            let label = if el.text.is_empty() {
                String::new()
            } else {
                format!(" \"{}\"", el.text)
            };
            out.push_str(&format!(
                "  [{}] <{}> selector=`{}`{}{}\n",
                el.index, el.tag, el.selector, label, meta_str
            ));
        }
    }

    out.push_str("\nVisible text:\n");
    if snapshot.text.is_empty() {
        out.push_str("(empty)\n");
    } else {
        out.push_str(&snapshot.text);
        out.push('\n');
    }

    out
}

/// Extract `(width, height)` from a PNG IHDR chunk if `bytes` has a valid PNG header.
#[must_use]
pub fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((width, height))
}
