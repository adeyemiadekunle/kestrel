import { existsSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { Marked } from "marked";
import type { Plugin } from "vite";

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, "..");
const CHANGELOG = resolve(ROOT, "../../CHANGELOG.md");
const ADDRESS = "https://kunemi-group.github.io/kestrel/";

const FALLBACK_DOCS_INTRO = `## Install

Install the verified single binary on macOS and Linux:

\`\`\`bash
curl -fsSL https://raw.githubusercontent.com/kunemi-group/kestrel/main/scripts/install.sh | sh
\`\`\`

Or install with Homebrew, Cargo, or the native Desktop app:

\`\`\`bash
brew tap kunemi-group/kestrel https://github.com/kunemi-group/kestrel
brew install kunemi-group/kestrel/kestrel
# or from crates.io on any OS
cargo install kestrel-code --locked
\`\`\`

## Start

Run \`kestrel\` inside any project directory. On first run it walks you through selecting a model and saving credentials in your OS keychain.

\`\`\`bash
kestrel
kestrel --worktree fix-checkout --max-cost 2
kestrel run "Fix the failing tax calculation tests" --rollback-on-error
\`\`\`

## Desktop app

Kestrel Desktop packages the exact same Rust engine as a native macOS, Windows, and Linux app with parallel Git worktree sessions, side-by-side whole-session diffs, and ChatGPT OAuth or API key sign-in. Download the installer for your OS from the [latest release](https://github.com/kunemi-group/kestrel-desktop/releases/latest).

## In your editor

Use Kestrel inside VS Code, Zed, JetBrains, and any editor implementing the Agent Client Protocol (\`kestrel acp\`). Inspect diffs beside your code, steer the agent mid-turn, or decline an action with instructions in one step.

## Choose a model

Switch models at any time with \`/model\` or \`F2\`. Kestrel supports Anthropic Claude, OpenAI (API key or ChatGPT OAuth via \`kestrel login openai --oauth\`), Google Gemini, DeepSeek, xAI Grok, NVIDIA NIM, OpenRouter, cloud accounts (Bedrock, Vertex, Azure), and local Ollama models.

## What Kestrel may do

Kestrel enforces four permission modes backed by an OS-level sandbox that confines writes to your workspace and masks \`~/.ssh\` and \`.env\`:

| Mode | Behaviour |
|---|---|
| \`read-only\` | Reads files and searches code without modifying files or running mutating tools |
| \`workspace-write\` | Edits project files and runs sandboxed commands with network disabled by default |
| \`accept-edits\` | Edits project files without asking, and prompts before commands and external MCP calls |
| \`interactive\` | Prompts for approval before edits, commands, and external MCP calls, with one-step deny-and-steer |

## Settings

Configure defaults in your global settings file or a project-level \`kestrel.toml\`. Project settings that start processes or relax permissions stay disabled until you review them and run \`kestrel trust\`.

## Work in several folders

Pass \`--add-dir ../api\` or configure \`folders\` to let a session inspect and coordinate changes across sibling repositories.

## Files to leave alone

Protect sensitive directories from the agent, subagents, and sandboxed commands using \`file_rules\` in \`kestrel.toml\` or \`keep_out\` in the SDKs.

## Trying web apps

Enable the isolated local browser tool with \`web_hosts = ["localhost"]\` so Kestrel can launch a clean Chrome profile, inspect layout and console output, and verify UI changes.

## Models in your company's cloud

Authenticate with AWS, Google Cloud, or Azure CLI credentials—Kestrel automatically routes requests to Bedrock, Vertex AI, or Azure OpenAI without static API keys.

## Suggestions while you type

Configure \`suggestion_model\` in your settings to serve low-latency inline completions via \`kestrel serve\` and \`/v1/completions\`.

## Rules for everyone on a computer

Administrators can place organization-wide guardrails (spend ceilings, disallowed tools, approved providers) in the system configuration directory.

## Reports for your company

Optionally forward aggregate OpenTelemetry metrics (model usage, latency, cost—never prompts or code) by configuring an OTLP collector endpoint.
`;

const FALLBACK_NODE_SDK = `### Install

\`\`\`bash
npm install @kestrel-code/sdk
\`\`\`

### Usage

\`\`\`ts
import { KestrelClient } from "@kestrel-code/sdk";

await using kestrel = await KestrelClient.start({
  model: "anthropic/claude-sonnet-5-6",
  onApproval: (req) => ({ allow: false, note: "Run unit tests only" }),
});

const turn = await kestrel.prompt("Audit auth middleware for edge cases");
console.log(turn.reply);
\`\`\`

The Node.js and TypeScript SDK provides typed streaming events, custom host tools, interactive \`approval.ask\` and \`question.ask\` callbacks, whole-session diffs, and \`AbortSignal\` cancellation.
`;

const FALLBACK_PYTHON_SDK = `### Install

\`\`\`bash
pip install kestrel-code-sdk
\`\`\`

### Usage

\`\`\`python
from kestrel_sdk import KestrelClient

with KestrelClient(model="openai/gpt-6.2-sol", keep_out=["secrets/"]) as kestrel:
    turn = kestrel.prompt("Add retry backoff to the webhook worker")
    print(kestrel.diff(scope="session"))
\`\`\`

Zero-dependency synchronous and asynchronous Python clients with custom tools, JSON Schema structured answers, spend caps, and session rewind.
`;

const FALLBACK_CHANGELOG = `## 0.13.0, 2026-12-28

Kestrel 0.13.0 expands multi-surface portability with typed WebAssembly adapters, inline GitHub PR review annotations, and faster workspace diffs.

### Added

- **Typed WebAssembly adapters**: Subpath runtimes for multi-tenant sandboxes (\`@kestrel-code/wasm/sandbox\`), Edge MCP servers (\`@kestrel-code/wasm/edge\`), offline Ollama/OPFS workspaces (\`@kestrel-code/wasm/local\`), WebView bridges, and Browser IDEs.
- **Inline GitHub PR review comments**: Enable \`review-comments: true\` in the GitHub Action to post structured findings directly on diff lines in read-only sandboxed workflows.
- **Ephemeral \`/btw\` side-questions**: Ask fast cached questions against your current conversation prefix without modifying session history.
- **Single-file undo**: Revert an individual file from its latest checkpoint via \`session.undo_file\` while keeping other edits intact.
- **Live HTTP SSE streaming and \`POST /v1/stop\`**: Stream events live from \`kestrel serve --http\` and interrupt active turns immediately.
- **ChatGPT OAuth device-code and PKCE sign-in**: Sign in with \`kestrel login openai --oauth\` in both desktop browsers and headless SSH terminals.

## 0.12.0, 2026-12-26

### Added

- **Isolated Git worktrees**: Launch parallel sessions with \`kestrel --worktree <label>\` and inspect or merge changes cleanly.
- **Whole-session diffs**: Inspect all modifications across a session with \`/diff all\` or \`session.diff({ scope: "session" })\`.
- **Interactive deny-and-steer**: Decline any approval prompt with corrective instructions in one step.

## 0.11.0, 2026-12-25

### Added

- **Multi-folder workspaces**: Work across multiple directories with \`--add-dir\` and runtime folder management.
- **File protection rules**: Block access to sensitive paths across the agent, subagents, and sandboxed commands.
- **Build provenance attestations**: Every binary release ships with signed GitHub attestations and \`SHA256SUMS.txt\`.

## 0.8.0, 2026-12-24

### Added

- **Initial public release**: Local Rust coding agent with OS sandbox, MCP support, durable \`/undo\`, and WebAssembly browser runtime.
`;

const FALLBACK_INCLUDES: Record<string, string> = {
  "../../README.md": FALLBACK_DOCS_INTRO,
  "../../sdks/node/README.md": FALLBACK_NODE_SDK,
  "../../sdks/python/README.md": FALLBACK_PYTHON_SDK,
};

interface Page {
  title: string;
  description: string;
  markdown: () => string;
}

export const PAGES: Record<string, Page> = {
  docs: {
    title: "Documentation",
    description: "Install Kestrel, choose an AI model, set what it may do, add skills and tools, and fix common problems.",
    markdown: () => read("docs.md"),
  },
  desktop: {
    title: "Kestrel Desktop",
    description: "Install the app on macOS, Windows or Linux, give it a first task, and find your way around sessions, permissions and settings.",
    markdown: () => read("desktop.md"),
  },
  mcp: {
    title: "MCP servers",
    description: "Connect Kestrel to Notion, Linear, GitHub and other services with MCP, sign in, and choose what they may do.",
    markdown: () => read("mcp.md"),
  },
  code: {
    title: "SDKs",
    description: "Use the Kestrel coding agent from Node.js, Python, Rust, the browser, or any other language.",
    markdown: () => read("code.md"),
  },
  api: {
    title: "JSON-RPC & HTTP API",
    description: "The methods, events and addresses of kestrel serve, for using Kestrel from any programming language.",
    markdown: () => read("api.md"),
  },
  changelog: {
    title: "Changelog",
    description: "What is new, changed and fixed in each version of Kestrel.",
    markdown: () =>
      existsSync(CHANGELOG)
        ? part(readFileSync(CHANGELOG, "utf8"), /^## \[\d/m, "").replace(/^## \[([^\]]+)\] - /gm, "## $1, ")
        : FALLBACK_CHANGELOG,
  },
  privacy: {
    title: "Privacy",
    description: "What the Kestrel website and program send, to whom, and what they keep on your computer.",
    markdown: () => read("privacy.md"),
  },
};

/** The text from the start of one heading up to another. An empty end means the rest. */
function part(text: string, start: string | RegExp, end: string): string {
  const from = typeof start === "string" ? text.indexOf(`${start}\n`) : text.search(start);
  const to = end ? text.indexOf(`${end}\n`, from) : text.length;
  if (from < 0 || to < 0) throw new Error(`There is no "${from < 0 ? start : end}" to include.`);
  return text.slice(from, to);
}

/** Reads a page, with the parts of other files that it names, falling back cleanly when built standalone. */
function read(name: string): string {
  return readFileSync(resolve(HERE, name), "utf8").replace(
    /^<!-- include (\S+) from "([^"]*)" to "([^"]*)" -->$/gm,
    (_, path: string, start: string, end: string) => {
      const target = resolve(ROOT, path);
      if (!existsSync(target)) {
        return FALLBACK_INCLUDES[path] ?? "";
      }
      const text = part(readFileSync(target, "utf8"), start, end);
      return path.includes("/sdks/") ? text.replace(/^## /gm, "### ") : text;
    },
  );
}

const escape = (text: string) =>
  text.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);

interface Section {
  id: string;
  title: string;
  /** The smaller headings in it. */
  parts: { id: string; title: string }[];
}

/** Makes the HTML of a page, and the list of its sections. */
export function render(markdown: string): { body: string; sections: Section[] } {
  const sections: Section[] = [];
  const used = new Map<string, number>();
  const marked = new Marked({
    renderer: {
      heading({ tokens, depth }) {
        const html = this.parser.parseInline(tokens);
        const title = html.replace(/<[^>]+>/g, "");
        // The same names as on GitHub, so that links work in both places.
        const name = title.toLowerCase().replace(/&#?\w+;/g, "").replace(/[^\p{L}\p{N} _-]/gu, "").replace(/ /g, "-");
        const count = used.get(name) ?? 0;
        used.set(name, count + 1);
        const id = count ? `${name}-${count}` : name;
        if (depth === 2) sections.push({ id, title, parts: [] });
        if (depth === 3) sections.at(-1)?.parts.push({ id, title });
        return `<h${depth} id="${id}"><a href="#${id}">${html}</a></h${depth}>\n`;
      },
    },
  });
  const body = (marked.parse(markdown, { async: false }) as string)
    // A wide table scrolls by itself. One without column names gets no empty row.
    .replace(/<table>\n<thead>\n<tr>\n(?:<th[^>]*><\/th>\n)+<\/tr>\n<\/thead>/g, "<table>")
    .replace(/<table>/g, '<div class="table"><table>')
    .replace(/<\/table>/g, "</table></div>")
    .replaceAll('href="https://github.com/kunemi-group/kestrel#install"', 'href="../docs/#install"')
    // The changelog links to sections of the README, which are on this page.
    .replaceAll('href="README.md#', 'href="../docs/#');
  return { body, sections };
}

export function html(path: string): string {
  const { title, description, markdown } = PAGES[path];
  const { body, sections } = render(markdown());
  // In the changelog, they are the same few words for each version.
  const partsOf = ({ parts }: Section) =>
    path === "changelog" || parts.length === 0
      ? ""
      : `<div class="sections-parts">${parts.map(({ id, title }) => `<a href="#${id}">${title}</a>`).join("")}</div>`;
  const link = (to: string, text: string) =>
    `<a href="../${to}/"${to === path ? ' aria-current="page"' : ""}>${text}</a>`;
  return `<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; font-src 'self' https://fonts.gstatic.com; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'" />
    <meta name="color-scheme" content="dark light" />
    <title>${title} · Kestrel</title>
    <meta name="description" content="${escape(description)}" />
    <link rel="canonical" href="${ADDRESS}${path}/" />
    <meta property="og:type" content="website" />
    <meta property="og:site_name" content="Kestrel" />
    <meta property="og:title" content="${title} · Kestrel" />
    <meta property="og:description" content="${escape(description)}" />
    <meta property="og:url" content="${ADDRESS}${path}/" />
    <meta property="og:image" content="${ADDRESS}share.png" />
    <meta name="twitter:card" content="summary_large_image" />
    <link rel="preconnect" href="https://fonts.googleapis.com" />
    <link rel="preconnect" href="https://fonts.gstatic.com" crossorigin />
    <link href="https://fonts.googleapis.com/css2?family=Bricolage+Grotesque:opsz,wght@12..96,600;12..96,700&family=JetBrains+Mono:wght@400;500;600&family=Plus+Jakarta+Sans:wght@400;500;600;700&display=swap" rel="stylesheet" />
    <!-- In the page itself, because some browsers do not load it from a file. -->
    <link rel="icon" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0.5 1.5 15 15'%3E%3Cpath fill='%23c8541e' d='M1 4l7 3 7-3-5 6-2 4-2-4z'/%3E%3C/svg%3E" type="image/svg+xml" />
    <link rel="icon" href="/favicon.ico" sizes="96x96" />
    <link rel="icon" href="/favicon.png" type="image/png" sizes="96x96" />
    <link rel="apple-touch-icon" href="/apple-touch-icon.png" />
    <link rel="stylesheet" href="/src/style.css" />
    <link rel="stylesheet" href="/site/page.css" />
  </head>
  <body>
    <header class="site-header">
      <a class="logo" href="../">
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M1 4l7 3 7-3-5 6-2 4-2-4z" /></svg>
        Kestrel
      </a>
      <nav id="site-nav" aria-label="Site">
        ${link("docs", "Docs")}
        ${link("desktop", "Desktop")}
        ${link("mcp", "MCP")}
        ${link("code", "SDKs")}
        ${link("changelog", "Changelog")}
        <a href="https://github.com/kunemi-group/kestrel">GitHub</a>
      </nav>
      <div class="header-actions">
        <a class="action" href="../#install">Install</a>
        <button class="nav-toggle" type="button" aria-expanded="false" aria-controls="site-nav" aria-label="Open menu">
          <svg class="icon-menu" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M4 7h16M4 12h16M4 17h16" /></svg>
          <svg class="icon-close" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M6 6l12 12M18 6l-12 12" /></svg>
        </button>
      </div>
    </header>
    <main class="page">
      <nav class="sections" aria-label="On this page">
        <span class="sections-label">On this page</span>
        <button class="sections-toggle" type="button" aria-expanded="false" aria-controls="toc-list">
          <span>On this page</span>
          <span class="sections-count">${sections.length} sections</span>
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 6l4 4 4-4" /></svg>
        </button>
        <div class="sections-list" id="toc-list">
          ${sections.map((section) => `<a href="#${section.id}">${section.title}</a>${partsOf(section)}`).join("\n          ")}
        </div>
      </nav>
      <article>
        <div class="article-head">
          <div class="article-meta">
            <a href="../">Kestrel</a>
            <span aria-hidden="true">/</span>
            <span>${title}</span>
          </div>
          <h1>${title}</h1>
          <p class="article-desc">${escape(description)}</p>
        </div>
        ${body}
      </article>
    </main>
    <footer id="credit">
      <span>MIT Open Source · Developed by Kunemi Technology Limited</span>
      <span class="credit-links">
        <a href="https://github.com/kunemi-group/kestrel">GitHub</a>
        ${link("privacy", "Privacy")}
        <a href="https://kunemi.com">kunemi.com</a>
        <button id="theme-toggle" class="theme-switch" type="button" aria-label="Switch theme">
          <svg class="icon-moon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" /></svg>
          <svg class="icon-sun" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><circle cx="12" cy="12" r="4" /><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41" /></svg>
        </button>
      </span>
    </footer>
    <script type="module" src="/site/page.ts"></script>
  </body>
</html>
`;
}

/** Fills in the start page: the drawing, the numbers, public adoption stats, and the news of the last release. */
export function home(page: string): string {
  const { sizeMiB, startMs, measuredOn } = JSON.parse(readFileSync(resolve(ROOT, "release.json"), "utf8"));
  return page
    .replace("<!-- bird -->", () => readFileSync(resolve(HERE, "bird.svg"), "utf8").trim())
    .replace("<!-- size -->", `${sizeMiB} MiB`)
    .replace("<!-- start -->", `${startMs} milliseconds, measured on an ${measuredOn.split(", ").pop()}`)
    .replace("<!-- adoption -->", () => adoption())
    .replace("<!-- news -->", () => news(PAGES.changelog.markdown()));
}

/** Public registry adoption counters fetched at build time (zero client-side tracking). */
function adoption(): string {
  const statsPath = resolve(ROOT, "stats.json");
  if (!existsSync(statsPath)) return "";
  const stats = JSON.parse(readFileSync(statsPath, "utf8")) as {
    updatedAt?: string;
    githubStars?: number;
    releaseDownloads?: number;
    cratesDownloads?: number;
    npmDownloads?: number;
    pypiDownloads?: number;
    totalDownloads?: number;
  };
  const fmt = (n: number) => (n >= 100_000 ? `${(n / 1000).toFixed(0)}k` : n.toLocaleString("en"));
  const cells: [string, string][] = [
    [fmt(stats.totalDownloads ?? 0), "Total downloads"],
    [fmt(stats.releaseDownloads ?? 0), "GitHub releases"],
    [fmt(stats.cratesDownloads ?? 0), "crates.io"],
    [fmt(stats.npmDownloads ?? 0), "npm"],
    [fmt(stats.pypiDownloads ?? 0), "PyPI"],
  ];
  if ((stats.githubStars ?? 0) > 0) {
    cells.push([fmt(stats.githubStars!), "GitHub stars"]);
  }
  const items = cells
    .map(([value, label]) => `<div class="oss-stat"><strong>${value}</strong><span>${label}</span></div>`)
    .join("");
  const updated = stats.updatedAt ? ` · updated ${escape(stats.updatedAt)}` : "";
  return `<div class="oss-stats" aria-label="Public package and release downloads">
          <div class="oss-stats-grid">${items}</div>
          <p class="oss-stats-note">Aggregated at build time from public registries (GitHub Releases, crates.io, npm, PyPI)${updated} · 0 cookies or browser tracking.</p>
        </div>`;
}

/** The introduction of the newest release, and the names of its first new features. */
function news(changelog: string): string {
  const match = /^## ([\d.]+), (\S+)\n([^]*?)(?=^## |$(?![^]))/m.exec(changelog);
  if (!match) return "";
  const [, version, date, rest] = match;
  const added = part(`${rest}\n### End\n`, "### Added", "### End").split(/^### (?!Added)/m)[0];
  const names = [...added.matchAll(/^- (?=.*\*\*)(.*?\*\*.*?\*\*)/gm)].slice(0, 6);
  const introduction = rest.trim().startsWith("#") ? "" : rest.trim().split("\n\n")[0];
  const list = names.map(([, name]) => `- ${name.replaceAll("**", "").replace(/\.$/, "")}`).join("\n");
  return `<section class="release-card" aria-label="Latest release">
        <div class="release-head">
          <p class="section-meta">Latest release · ${escape(date)}</p>
          <h2>New in ${version}</h2>
          <p class="release-link"><a href="./changelog/">Read the full changelog →</a></p>
        </div>
        <div class="release-body">
          ${render(`${introduction}\n\n${list}`).body}
        </div>
      </section>`;
}

/** Serves the home page and all documentation subpages in dev and production builds. */
export function site(): Plugin {
  const files = new Map(Object.keys(PAGES).map((path) => [resolve(ROOT, path, "index.html"), path]));
  return {
    name: "kestrel-site",
    transformIndexHtml: { order: "pre", handler: home },
    config: () => ({
      build: { rolldownOptions: { input: [resolve(ROOT, "index.html"), ...files.keys()] } },
    }),
    resolveId: (id) => (files.has(id) ? id : undefined),
    load(id) {
      const path = files.get(id);
      return path && html(path);
    },
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const path = /^\/([a-z]+)\/?(?:\?|$)/.exec(req.url ?? "")?.[1] ?? "";
        if (!Object.hasOwn(PAGES, path)) return next();
        if (!req.url!.startsWith(`/${path}/`)) return void res.writeHead(302, { location: `/${path}/` }).end();
        server.transformIndexHtml(`/${path}/index.html`, html(path)).then((page) => {
          res.setHeader("content-type", "text/html; charset=utf-8");
          res.end(page);
        }, next);
      });
    },
  };
}
