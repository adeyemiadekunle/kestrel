// Pure formatting, turn-grouping, file-link detection, and syntax tokenization helpers
// shared by the VS Code webview and Node unit tests.

export function formatDuration(ms) {
  if (!Number.isFinite(ms) || ms < 100) return "";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const secs = Math.round(ms / 1000);
  if (secs < 60) return `${secs}s`;
  const mins = Math.floor(secs / 60);
  const rem = secs % 60;
  return rem === 0 ? `${mins}m` : `${mins}m ${rem}s`;
}

/** Splits `(Recommended) Label` into `{ label, recommended }` without losing text. */
export function splitChoiceLabel(name) {
  const text = String(name ?? "");
  const match = /^\s*\(recommended\)\s+(.*)$/i.exec(text);
  if (match && match[1].trim()) {
    return { label: match[1].trim(), recommended: true };
  }
  return { label: text, recommended: false };
}

/** Extracts multi-question step progress (`[1/3] ...` or `Question 1/3: ...`) from a heading. */
export function splitQuestionProgress(raw, explicitStep = null) {
  const text = String(raw ?? "");
  let parsed = null;
  let body = text;
  const bracket = /^\s*\[(\d+)\/(\d+)\]\s+([\s\S]+)$/.exec(text);
  const named = !bracket ? /^\s*Question\s+(\d+)\/(\d+):\s+([\s\S]+)$/i.exec(text) : null;
  const match = bracket ?? named;
  if (match) {
    const current = Number(match[1]);
    const total = Number(match[2]);
    if (current >= 1 && total > 1 && current <= total) {
      parsed = { current, total };
      body = match[3];
    }
  }
  const step =
    explicitStep && explicitStep.total > 1
      ? { current: explicitStep.current, total: explicitStep.total }
      : parsed;
  return { step, text: body };
}

/**
 * Groups flat Chat items into turns with interleaved collapsed work batches and
 * per-turn aggregated file changes.
 */
export function groupTurns(items) {
  const turns = [];
  let current = null;

  const ensureTurn = (user = null) => {
    current = {
      user,
      blocks: [],
      changes: [],
      changeByPath: new Map(),
      durationMs: 0,
      replyChunks: [],
      hasRunningWork: false,
      lastWorkIndex: -1,
    };
    turns.push(current);
    return current;
  };

  for (let number = 0; number < items.length; number++) {
    const item = items[number];
    if (!item) continue;

    if (item.kind === "user") {
      ensureTurn({ item, number });
      continue;
    }

    if (!current) ensureTurn(null);

    if (item.kind === "thought" || item.kind === "tool") {
      let work = current.blocks.at(-1);
      if (!work || work.kind !== "work") {
        work = {
          kind: "work",
          key: `work-${number}`,
          entries: [],
          durationMs: 0,
          failed: 0,
          running: false,
          onlyThought: true,
          answered: [],
        };
        current.lastWorkIndex = current.blocks.length;
        current.blocks.push(work);
      }
      work.entries.push({ item, number });
      if (item.kind === "tool") {
        work.onlyThought = false;
        const ms = typeof item.durationMs === "number" ? item.durationMs : 0;
        work.durationMs += ms;
        current.durationMs += ms;
        if (item.status === "failed") work.failed += 1;
        if (item.status === "pending" || item.status === "in_progress") {
          work.running = true;
          current.hasRunningWork = true;
        }
        if (item.answered) {
          work.answered.push({ title: item.title, answer: item.answered, number });
        }
        if (item.lines && item.path) {
          const prev = current.changeByPath.get(item.path);
          if (prev) {
            prev.number = number;
            prev.added += item.lines.added ?? 0;
            prev.removed += item.lines.removed ?? 0;
            prev.name = item.name ?? prev.name;
          } else {
            const entry = {
              number,
              path: item.path,
              name: item.name ?? item.path,
              added: item.lines.added ?? 0,
              removed: item.lines.removed ?? 0,
            };
            current.changeByPath.set(item.path, entry);
            current.changes.push(entry);
          }
        }
      }
      continue;
    }

    if (item.kind === "agent") {
      current.replyChunks.push(item.text ?? "");
      current.blocks.push({ kind: "agent", item, number });
    } else if (item.kind === "error") {
      current.blocks.push({ kind: "error", item, number });
    } else {
      current.blocks.push({ kind: "note", item, number });
    }
  }

  return turns.map((turn, index) => ({
    index,
    key: turn.user ? `turn-${turn.user.number}` : `turn-pre-${index}`,
    user: turn.user,
    blocks: turn.blocks,
    changes: turn.changes,
    durationMs: turn.durationMs,
    replyText: turn.replyChunks.join("\n\n"),
    hasRunningWork: turn.hasRunningWork,
    lastWorkIndex: turn.lastWorkIndex,
  }));
}

const KNOWN_EXTS = new Set([
  "ts", "tsx", "js", "jsx", "mjs", "cjs", "rs", "py", "go", "java", "kt", "kts",
  "c", "h", "cc", "cpp", "hpp", "cs", "rb", "php", "swift", "scala", "dart",
  "sh", "bash", "zsh", "ps1", "sql", "json", "yaml", "yml", "toml", "ini", "xml",
  "html", "htm", "css", "scss", "sass", "less", "md", "mdx", "txt", "vue", "svelte",
  "astro", "prisma", "graphql", "gql", "proto", "tf", "hcl", "lua", "zig", "ex", "exs",
]);

/** Returns true when an inline code span looks like a clickable workspace file reference. */
export function isFileRef(raw) {
  const text = String(raw ?? "").trim();
  if (!text || text.length > 260 || /\s/.test(text) || /^https?:\/\//i.test(text)) return false;
  if (text.startsWith("-") || text.startsWith("/")) return false;
  const stripped = text.replace(/(?::|#L)\d+(?:[-:]L?\d+)?$/, "");
  const dot = stripped.lastIndexOf(".");
  if (dot <= 0 || dot === stripped.length - 1) return false;
  const ext = stripped.slice(dot + 1).toLowerCase();
  if (!KNOWN_EXTS.has(ext)) return false;
  return /^[a-zA-Z0-9._@()[\]/\\-]+$/.test(stripped);
}

const KEYWORDS = new Set([
  "as", "async", "await", "break", "case", "catch", "class", "const", "continue",
  "crate", "def", "default", "defer", "delete", "do", "dyn", "elif", "else", "enum",
  "except", "export", "extends", "extern", "false", "finally", "fn", "for", "from",
  "func", "function", "go", "if", "impl", "import", "in", "interface", "is", "lambda",
  "let", "loop", "match", "mod", "move", "mut", "new", "nil", "none", "None", "not",
  "null", "of", "or", "package", "pass", "private", "protected", "pub", "public",
  "raise", "readonly", "ref", "return", "self", "Self", "select", "static", "struct",
  "super", "switch", "this", "throw", "trait", "true", "True", "False", "try", "type",
  "typeof", "undefined", "unsafe", "use", "var", "void", "where", "while", "with", "yield",
]);

const HASH_COMMENT_LANGS = new Set([
  "py", "python", "sh", "bash", "zsh", "shell", "rb", "ruby", "yaml", "yml", "toml",
  "dockerfile", "makefile", "r", "perl", "ps1", "powershell", "ini", "conf",
]);

const SQL_COMMENT_LANGS = new Set(["sql", "lua", "haskell", "hs", "elm"]);

/**
 * Lightweight, CSP-safe syntax tokenizer returning lines of `{ kind, text }` tokens.
 * Kinds: `plain`, `com`, `str`, `num`, `kw`, `type`, `attr`.
 */
export function highlightLines(code, language = "") {
  const lang = String(language ?? "").trim().toLowerCase();
  const usesHash = HASH_COMMENT_LANGS.has(lang);
  const usesDash = SQL_COMMENT_LANGS.has(lang);
  const rawLines = String(code ?? "").split("\n");
  let inBlockComment = false;

  return rawLines.map((line) => {
    const tokens = [];
    let i = 0;
    const push = (kind, text) => {
      if (!text) return;
      const last = tokens.at(-1);
      if (last && last.kind === kind) last.text += text;
      else tokens.push({ kind, text });
    };

    while (i < line.length) {
      if (inBlockComment) {
        const end = line.indexOf("*/", i);
        if (end === -1) {
          push("com", line.slice(i));
          i = line.length;
        } else {
          push("com", line.slice(i, end + 2));
          i = end + 2;
          inBlockComment = false;
        }
        continue;
      }

      const ch = line[i];
      const next = line[i + 1];

      // Comments
      if (!usesHash && ch === "/" && next === "/") {
        push("com", line.slice(i));
        break;
      }
      if (!usesHash && ch === "/" && next === "*") {
        const end = line.indexOf("*/", i + 2);
        if (end === -1) {
          push("com", line.slice(i));
          inBlockComment = true;
          break;
        }
        push("com", line.slice(i, end + 2));
        i = end + 2;
        continue;
      }
      if (usesHash && ch === "#") {
        push("com", line.slice(i));
        break;
      }
      if (usesDash && ch === "-" && next === "-") {
        push("com", line.slice(i));
        break;
      }

      // Strings
      if (ch === '"' || ch === "'" || ch === "`") {
        const quote = ch;
        let j = i + 1;
        while (j < line.length) {
          if (line[j] === "\\") {
            j += 2;
            continue;
          }
          if (line[j] === quote) {
            j += 1;
            break;
          }
          j += 1;
        }
        push("str", line.slice(i, j));
        i = j;
        continue;
      }

      // Decorators / attributes
      if (ch === "@" && /[A-Za-z_]/.test(next ?? "")) {
        let j = i + 1;
        while (j < line.length && /[A-Za-z0-9_.]/.test(line[j])) j++;
        push("attr", line.slice(i, j));
        i = j;
        continue;
      }

      // Numbers
      if (/[0-9]/.test(ch) && (i === 0 || !/[A-Za-z0-9_$]/.test(line[i - 1]))) {
        let j = i + 1;
        while (j < line.length && /[0-9a-fA-FxXoObB._]/.test(line[j])) j++;
        push("num", line.slice(i, j));
        i = j;
        continue;
      }

      // Identifiers / keywords / PascalCase types
      if (/[A-Za-z_$]/.test(ch)) {
        let j = i + 1;
        while (j < line.length && /[A-Za-z0-9_$]/.test(line[j])) j++;
        const word = line.slice(i, j);
        if (KEYWORDS.has(word)) push("kw", word);
        else if (/^[A-Z][A-Za-z0-9_]*$/.test(word) && word.length > 1) push("type", word);
        else push("plain", word);
        i = j;
        continue;
      }

      push("plain", ch);
      i += 1;
    }

    return tokens;
  });
}
