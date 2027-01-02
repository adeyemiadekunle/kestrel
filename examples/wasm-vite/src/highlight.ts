/** Lightweight, DOM-safe syntax highlighter that preserves exact textContent for copy buttons. */

type TokenKind = "tok-c" | "tok-k" | "tok-s" | "tok-t" | "tok-n" | "tok-f" | "tok-flag";

const SHELL_KEYWORDS = new Set([
  "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "case", "esac",
  "exit", "return", "export", "local", "echo", "curl", "sh", "brew", "cargo", "winget",
  "kestrel", "gh", "git", "npm", "npx", "pip", "irm", "Expand-Archive", "sed", "tr",
]);

const CODE_KEYWORDS = new Set([
  "import", "from", "export", "const", "let", "var", "async", "await", "using", "return",
  "function", "if", "else", "for", "of", "in", "new", "true", "false", "null", "with", "as",
  "def", "print", "use", "fn", "mut", "pub", "struct", "impl", "match", "Ok", "Err",
]);

function span(kind: TokenKind, text: string): HTMLSpanElement {
  const el = document.createElement("span");
  el.className = kind;
  el.textContent = text;
  return el;
}

function appendNodes(parent: HTMLElement, text: string, pattern: RegExp, classify: (m: RegExpExecArray) => TokenKind | null) {
  let last = 0;
  for (const match of text.matchAll(pattern)) {
    const idx = match.index ?? 0;
    if (idx > last) parent.append(document.createTextNode(text.slice(last, idx)));
    const kind = classify(match as RegExpExecArray);
    parent.append(kind ? span(kind, match[0]) : document.createTextNode(match[0]));
    last = idx + match[0].length;
  }
  if (last < text.length) parent.append(document.createTextNode(text.slice(last)));
}

/** Renders a single line of shell, markdown, or general code into colored DOM nodes. */
export function highlightLine(target: HTMLElement, line: string, lang: string): void {
  target.textContent = "";
  if (!line) {
    target.textContent = " ";
    return;
  }

  if (lang === "md" || lang === "markdown") {
    if (/^\s*#{1,6}\s/.test(line)) {
      target.append(span("tok-t", line));
      return;
    }
    if (/^\s{4,}/.test(line)) {
      highlightLine(target, line, "sh");
      return;
    }
    appendNodes(target, line, /(`[^`]+`|TODO\b|https?:\/\/\S+|^\s*-\s)/g, (m) => {
      const tok = m[0];
      if (tok.startsWith("`")) return "tok-s";
      if (tok === "TODO") return "tok-k";
      if (tok.startsWith("http")) return "tok-t";
      return "tok-flag";
    });
    return;
  }

  if (lang === "sh" || lang === "bash" || lang === "shell" || lang === "powershell") {
    if (/^\s*#/.test(line)) {
      target.append(span("tok-c", line));
      return;
    }
    const tokenRe = /(#.*$|"(?:\\.|[^"\\])*"|'[^']*'|https?:\/\/\S+|\$\{?[A-Za-z0-9_]+\}?|--?[A-Za-z0-9_-]+|\b[A-Za-z_][A-Za-z0-9_-]*\b|\b\d+(?:\.\d+)?\b|[|;&]{1,2})/g;
    appendNodes(target, line, tokenRe, (m) => {
      const tok = m[0];
      if (tok.startsWith("#")) return "tok-c";
      if (tok.startsWith('"') || tok.startsWith("'") || tok.startsWith("http")) return "tok-s";
      if (tok.startsWith("$")) return "tok-t";
      if (tok.startsWith("-")) return "tok-flag";
      if (/^[|;&]/.test(tok)) return "tok-c";
      if (/^\d/.test(tok)) return "tok-n";
      if (SHELL_KEYWORDS.has(tok)) return "tok-k";
      return null;
    });
    return;
  }

  if (lang === "json") {
    const jsonRe = /("(?:\\.|[^"\\])*"\s*:)|("(?:\\.|[^"\\])*")|\b(true|false|null)\b|(-?\d+(?:\.\d+)?)/g;
    appendNodes(target, line, jsonRe, (m) => {
      if (m[1]) return "tok-t";
      if (m[2]) return "tok-s";
      if (m[3]) return "tok-k";
      if (m[4]) return "tok-n";
      return null;
    });
    return;
  }

  if (lang === "toml" || lang === "yaml" || lang === "yml") {
    if (/^\s*#/.test(line)) {
      target.append(span("tok-c", line));
      return;
    }
    if (/^\s*\[+[^\]]+\]+\s*$/.test(line)) {
      target.append(span("tok-t", line));
      return;
    }
    const cfgRe = /(#.*$|"(?:\\.|[^"\\])*"|'[^']*'|\$\{\{[^}]+\}\}|^[ \t-]*[A-Za-z0-9_.-]+(?=\s*[:=])|\b(?:true|false)\b|\b\d+(?:\.\d+)?\b)/g;
    appendNodes(target, line, cfgRe, (m) => {
      const tok = m[0];
      if (tok.startsWith("#")) return "tok-c";
      if (tok.startsWith('"') || tok.startsWith("'")) return "tok-s";
      if (tok.startsWith("${{")) return "tok-t";
      if (tok === "true" || tok === "false") return "tok-k";
      if (/^\d/.test(tok)) return "tok-n";
      return "tok-flag";
    });
    return;
  }

  // TypeScript / JavaScript / Python / Rust
  if (/^\s*(\/\/|#)/.test(line)) {
    target.append(span("tok-c", line));
    return;
  }
  const codeRe = /(\/\/.*$|#.*$|`(?:\\.|[^`\\])*`|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\b[A-Z][A-Za-z0-9_]*\b|\b[a-zA-Z_][A-Za-z0-9_]*\b(?=\s*\()|\b[a-zA-Z_][A-Za-z0-9_]*\b|\b\d+(?:[._]\d+)*\b)/g;
  appendNodes(target, line, codeRe, (m) => {
    const tok = m[0];
    if (tok.startsWith("//") || tok.startsWith("#")) return "tok-c";
    if (tok.startsWith('"') || tok.startsWith("'") || tok.startsWith("`")) return "tok-s";
    if (/^\d/.test(tok)) return "tok-n";
    if (CODE_KEYWORDS.has(tok)) return "tok-k";
    if (/^[A-Z]/.test(tok)) return "tok-t";
    const end = (m.index ?? 0) + tok.length;
    if (line[end] === "(") return "tok-f";
    return null;
  });
}

/** Highlights an entire multi-line <code> block in place without altering its textContent. */
export function highlightBlock(codeEl: HTMLElement, langHint = ""): void {
  // The line break at the end would become an empty line of its own.
  const raw = (codeEl.textContent ?? "").trimEnd();
  if (!raw.trim()) return;
  const lang = langHint || detectLang(codeEl.className, raw);
  const frag = document.createDocumentFragment();
  const lines = raw.split("\n");
  for (let i = 0; i < lines.length; i++) {
    const holder = document.createElement("span");
    highlightLine(holder, lines[i], lang);
    while (holder.firstChild) frag.append(holder.firstChild);
    if (i < lines.length - 1) frag.append(document.createTextNode("\n"));
  }
  codeEl.replaceChildren(frag);
}

export function detectLang(className: string, content: string): string {
  const match = /language-([a-z0-9_-]+)/i.exec(className);
  if (match) return match[1].toLowerCase();
  const trimmed = content.trim();
  if (trimmed.startsWith("{") || trimmed.startsWith("[")) return "json";
  if (/^\[\[?[a-z_]+\]?\]/m.test(trimmed)) return "toml";
  if (/^(?:curl|brew|cargo|kestrel|gh|export|npm|pip|\$url)/m.test(trimmed)) return "sh";
  return "ts";
}
