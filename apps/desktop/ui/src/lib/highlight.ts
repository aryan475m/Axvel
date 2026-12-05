function escapeHtml(raw: string): string {
  return raw
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

const KEYWORDS: Record<string, Set<string>> = {
  rust: new Set([
    "fn", "let", "mut", "const", "static", "pub", "use", "mod", "crate", "super", "self", "Self",
    "struct", "enum", "trait", "impl", "for", "in", "while", "loop", "if", "else", "match",
    "return", "break", "continue", "async", "await", "move", "ref", "type", "where", "as",
    "unsafe", "dyn", "extern", "true", "false", "Some", "None", "Ok", "Err",
  ]),
  typescript: new Set([
    "import", "export", "from", "default", "const", "let", "var", "function", "async", "await",
    "return", "if", "else", "switch", "case", "break", "continue", "for", "while", "do", "of",
    "in", "try", "catch", "finally", "throw", "new", "class", "extends", "implements",
    "interface", "type", "enum", "public", "private", "protected", "readonly", "as", "satisfies",
    "typeof", "keyof", "void", "null", "undefined", "true", "false", "this",
  ]),
  javascript: new Set([
    "import", "export", "from", "default", "const", "let", "var", "function", "async", "await",
    "return", "if", "else", "switch", "case", "break", "continue", "for", "while", "do", "of",
    "in", "try", "catch", "finally", "throw", "new", "class", "extends", "typeof", "void",
    "null", "undefined", "true", "false", "this",
  ]),
  svelte: new Set([
    "import", "export", "from", "const", "let", "function", "async", "await", "return", "if",
    "else", "for", "of", "in", "type", "interface", "true", "false", "null", "undefined",
    "$state", "$derived", "$effect", "$props", "$bindable",
  ]),
  python: new Set([
    "def", "class", "import", "from", "as", "return", "yield", "if", "elif", "else", "for",
    "while", "break", "continue", "in", "not", "and", "or", "is", "try", "except", "finally",
    "raise", "with", "pass", "lambda", "async", "await", "True", "False", "None", "self",
  ]),
  c: new Set([
    "if", "else", "for", "while", "do", "switch", "case", "default", "break", "continue",
    "return", "struct", "union", "enum", "typedef", "const", "static", "extern", "volatile",
    "sizeof", "void", "int", "char", "long", "short", "float", "double", "unsigned", "signed",
    "NULL", "true", "false",
  ]),
  cpp: new Set([
    "if", "else", "for", "while", "do", "switch", "case", "default", "break", "continue",
    "return", "struct", "class", "namespace", "using", "template", "typename", "public",
    "private", "protected", "virtual", "override", "const", "constexpr", "auto", "static",
    "void", "int", "char", "bool", "float", "double", "nullptr", "true", "false", "new", "delete",
  ]),
  sql: new Set([
    "SELECT", "FROM", "WHERE", "INSERT", "INTO", "VALUES", "UPDATE", "SET", "DELETE", "CREATE",
    "TABLE", "INDEX", "ALTER", "DROP", "JOIN", "LEFT", "RIGHT", "INNER", "ON", "AS", "AND",
    "OR", "NOT", "NULL", "ORDER", "BY", "GROUP", "HAVING", "LIMIT", "DISTINCT", "PRIMARY", "KEY",
    "select", "from", "where", "insert", "into", "values", "update", "set", "delete", "create",
    "table", "index", "alter", "drop", "join", "left", "right", "inner", "on", "as", "and", "or",
    "not", "null", "order", "by", "group", "having", "limit", "distinct", "primary", "key",
  ]),
  shell: new Set([
    "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "case", "esac",
    "function", "return", "export", "local", "echo", "exit", "true", "false",
  ]),
  toml: new Set(["true", "false"]),
  yaml: new Set(["true", "false", "null"]),
  json: new Set(["true", "false", "null"]),
};

const LINE_COMMENT_PREFIX: Record<string, string> = {
  rust: "//",
  typescript: "//",
  javascript: "//",
  svelte: "//",
  c: "//",
  cpp: "//",
  css: "//",
  python: "#",
  toml: "#",
  yaml: "#",
  shell: "#",
  sql: "--",
};

function normalizeLang(lang?: string | null): string {
  if (!lang) return "text";
  const l = lang.toLowerCase();
  if (l === "ts" || l === "tsx") return "typescript";
  if (l === "js" || l === "jsx" || l === "mjs") return "javascript";
  if (l === "rs") return "rust";
  if (l === "py") return "python";
  if (l === "yml") return "yaml";
  if (l === "sh" || l === "bash" || l === "ps1") return "shell";
  return l;
}

export function highlightLine(line: string, lang?: string | null): string {
  if (!line) return "";
  const norm = normalizeLang(lang);
  if (norm === "text") {
    return escapeHtml(line);
  }

  if (norm === "markdown") {
    const trimmed = line.trimStart();
    if (trimmed.startsWith("#")) {
      return `<span class="tok-kw">${escapeHtml(line)}</span>`;
    }
    if (trimmed.startsWith(">")) {
      return `<span class="tok-cmt">${escapeHtml(line)}</span>`;
    }
    return escapeHtml(line);
  }

  const kwSet = KEYWORDS[norm];
  const cmtPrefix = LINE_COMMENT_PREFIX[norm];

  let out = "";
  let i = 0;
  const n = line.length;

  while (i < n) {
    if (cmtPrefix && line.startsWith(cmtPrefix, i)) {
      out += `<span class="tok-cmt">${escapeHtml(line.slice(i))}</span>`;
      break;
    }

    const ch = line[i];

    // Block comment start /* ... */
    if (
      (norm === "rust" ||
        norm === "typescript" ||
        norm === "javascript" ||
        norm === "svelte" ||
        norm === "c" ||
        norm === "cpp" ||
        norm === "css") &&
      ch === "/" &&
      line[i + 1] === "*"
    ) {
      const end = line.indexOf("*/", i + 2);
      const stop = end >= 0 ? end + 2 : n;
      out += `<span class="tok-cmt">${escapeHtml(line.slice(i, stop))}</span>`;
      i = stop;
      continue;
    }

    // HTML / Svelte comment <!-- ... -->
    if ((norm === "html" || norm === "svelte") && line.startsWith("<!--", i)) {
      const end = line.indexOf("-->", i + 4);
      const stop = end >= 0 ? end + 3 : n;
      out += `<span class="tok-cmt">${escapeHtml(line.slice(i, stop))}</span>`;
      i = stop;
      continue;
    }

    // Strings ("..." or '...' or `...`)
    if (ch === '"' || ch === "'" || (ch === "`" && norm !== "markdown")) {
      // Rust lifetime like 'a or 'static
      if (ch === "'" && norm === "rust" && i + 1 < n && /[a-zA-Z_]/.test(line[i + 1]) && line[i + 2] !== "'") {
        let j = i + 1;
        while (j < n && /[a-zA-Z0-9_]/.test(line[j])) j += 1;
        out += `<span class="tok-type">${escapeHtml(line.slice(i, j))}</span>`;
        i = j;
        continue;
      }

      let j = i + 1;
      while (j < n) {
        if (line[j] === "\\" && j + 1 < n) {
          j += 2;
          continue;
        }
        if (line[j] === ch) {
          j += 1;
          break;
        }
        j += 1;
      }
      const raw = line.slice(i, j);
      // JSON key heuristic: "foo":
      const restTrimmed = line.slice(j).trimStart();
      if (norm === "json" && ch === '"' && restTrimmed.startsWith(":")) {
        out += `<span class="tok-key">${escapeHtml(raw)}</span>`;
      } else {
        out += `<span class="tok-str">${escapeHtml(raw)}</span>`;
      }
      i = j;
      continue;
    }

    // Rust attributes #[...] or decorators @foo
    if ((norm === "rust" && ch === "#" && line[i + 1] === "[") || (ch === "@" && /[a-zA-Z_]/.test(line[i + 1] ?? ""))) {
      let j = i + 1;
      while (j < n && /[a-zA-Z0-9_.\[\]:!]/.test(line[j])) j += 1;
      out += `<span class="tok-attr">${escapeHtml(line.slice(i, j))}</span>`;
      i = j;
      continue;
    }

    // Numbers
    if (/[0-9]/.test(ch) && (i === 0 || !/[a-zA-Z0-9_$]/.test(line[i - 1]))) {
      let j = i + 1;
      while (j < n && /[0-9a-fA-FxXoObB_.]/.test(line[j])) j += 1;
      out += `<span class="tok-num">${escapeHtml(line.slice(i, j))}</span>`;
      i = j;
      continue;
    }

    // Identifiers & keywords
    if (/[a-zA-Z_$]/.test(ch)) {
      let j = i + 1;
      while (j < n && /[a-zA-Z0-9_$]/.test(line[j])) j += 1;
      const word = line.slice(i, j);

      // TOML / YAML key heuristic: key = or key:
      const after = line.slice(j).trimStart();
      if ((norm === "toml" && after.startsWith("=")) || (norm === "yaml" && after.startsWith(":"))) {
        out += `<span class="tok-key">${escapeHtml(word)}</span>`;
      } else if (kwSet?.has(word)) {
        out += `<span class="tok-kw">${escapeHtml(word)}</span>`;
      } else if (line[j] === "(" || (line[j] === "!" && norm === "rust")) {
        out += `<span class="tok-fn">${escapeHtml(word)}</span>`;
      } else if (/^[A-Z][A-Za-z0-9_]*$/.test(word) && word.length > 1) {
        out += `<span class="tok-type">${escapeHtml(word)}</span>`;
      } else {
        out += escapeHtml(word);
      }
      i = j;
      continue;
    }

    out += escapeHtml(ch);
    i += 1;
  }

  return out;
}

export function highlightLines(content: string, lang?: string | null): string[] {
  if (!content) return [];
  return content.split(/\r?\n/).map((line) => highlightLine(line, lang));
}
