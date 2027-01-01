# `@kestrel-code/wasm`

Portable AI-agent execution runtime compiled to WebAssembly for **Browsers**, **Browser Extensions**, **Edge Workers** (Cloudflare Workers, Vercel Edge, Deno), and **Node.js**.

`@kestrel-code/wasm` gives JavaScript and TypeScript applications a typed, sandboxed agent engine powered by Kestrel's Rust core:

- **Sandboxed Code Mode VM** with async host tool callbacks, concurrent `parallel(...)` tool batches, streaming events (`executeStream`), `AbortSignal` cancellation, fuel/time/output/state limits, and tool permission policies.
- **Okapi BM25 + Regex tool discovery** (`registerTools`, `searchTools`).
- **Universal LLM request normalization** across Gemini, OpenAI, Anthropic, Grok, NVIDIA, Meta, DeepSeek, Bedrock, Vertex, Azure, and OpenRouter.
- **Live XML stream filtering & extraction** for `<think>`, `<tool_call>`, and `<code_mode>` tags.
- **Portable `SKILL.md` management**, JSON Schema validation, inline code suggestions, PDF text/image extraction, Jupyter notebook reading/editing, Markdown export, and token cost estimation.

## Install

```bash
npm install @kestrel-code/wasm
```

## Quickstart

### Browser & Vite

```ts
import { Kestrel } from "@kestrel-code/wasm";

const kestrel = await Kestrel.create();

kestrel.registerTools([
  {
    name: "fetch_doc",
    description: "Fetch a documentation page by path",
    parameters: {
      type: "object",
      properties: { path: { type: "string" } },
      required: ["path"],
    },
  },
]);

const hits = kestrel.searchTools("documentation page", { limit: 3 });

const report = await kestrel.executeCode({
  code: `
    const doc = tools.fetch_doc({ path: "/intro" });
    state.lastDoc = doc.content;
    return { length: doc.content.length };
  `,
  tools: {
    fetch_doc: async ({ path }) => {
      const res = await fetch(`https://example.com${String(path)}`);
      return await res.text();
    },
  },
  limits: {
    maxSteps: 50_000,
    maxToolCalls: 16,
    maxOutputBytes: 65_536,
    timeoutMs: 10_000,
    maxStateBytes: 131_072,
  },
  policy: {
    allowTools: ["fetch_doc"],
  },
});

console.log(report.return_value, kestrel.getState());
kestrel.dispose();
```

In Vite, exclude `@kestrel-code/wasm` from dependency pre-bundling (or pass the explicit WASM URL):

```ts
import { Kestrel } from "@kestrel-code/wasm";
import wasmUrl from "@kestrel-code/wasm/kestrel_wasm_bg.wasm?url";

const kestrel = await Kestrel.create({ wasm: wasmUrl });
```

### Cloudflare Workers / Edge

Import the compiled `WebAssembly.Module` directly so initialization runs synchronously with zero `fetch()` calls:

```ts
import { Kestrel } from "@kestrel-code/wasm";
import wasmModule from "@kestrel-code/wasm/kestrel_wasm_bg.wasm";

export default {
  async fetch(request: Request): Promise<Response> {
    const kestrel = await Kestrel.create({ wasm: wasmModule });
    try {
      kestrel.registerTools([
        {
          name: "lookup_user",
          description: "Look up a user profile in KV",
          parameters: { type: "object", properties: { id: { type: "string" } } },
        },
      ]);
      const matches = kestrel.searchTools("user profile", { limit: 5 });
      return Response.json({ matches });
    } finally {
      kestrel.dispose();
    }
  },
};
```

### Node.js

```ts
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { Kestrel } from "@kestrel-code/wasm";

const require = createRequire(import.meta.url);
const wasmBytes = readFileSync(require.resolve("@kestrel-code/wasm/kestrel_wasm_bg.wasm"));

const kestrel = await Kestrel.create({ wasm: wasmBytes });
const models = kestrel.listModels("gemini");
console.log(models.length);
kestrel.dispose();
```

## Streaming Execution & Cancellation

Use `executeStream()` to observe every tool invocation, tool result, log line, completion report, or typed error as it happens, and pass an `AbortSignal` to cancel both CPU-bound loops and in-flight async tool calls:

```ts
import { Kestrel } from "@kestrel-code/wasm";

const kestrel = await Kestrel.create();
const controller = new AbortController();

for await (const event of kestrel.executeStream({
  code: `
    const results = parallel([
      { tool: "search", args: { q: "wasm" } },
      { tool: "search", args: { q: "bm25" } },
    ]);
    console.log("fetched " + results.length + " results");
    return results.map((r) => r.content);
  `,
  tools: {
    search: async ({ q }, { signal }) => {
      const res = await fetch(`https://api.example.com/search?q=${encodeURIComponent(String(q))}`, {
        signal,
      });
      return await res.text();
    },
  },
  signal: controller.signal,
})) {
  switch (event.type) {
    case "start":
      break;
    case "tool_call":
      console.log("calling", event.name, event.args, event.parallel);
      break;
    case "tool_result":
      console.log("result", event.name, event.durationMs, event.isError);
      break;
    case "log":
      console.log("vm:", event.message);
      break;
    case "completed":
      console.log("done:", event.report.return_value);
      break;
    case "error":
      console.error(event.error.code, event.error.message);
      break;
  }
}
```

## Sandbox Limits & Tool Policies

Set defaults on `Kestrel.create({ limits, policy })` or per call on `executeCode` / `executeStream`:

| Option | Type | Default | Description |
| --- | --- | --- | --- |
| `limits.maxSteps` | `number` | `50000` | Maximum AST evaluation steps (fuel). |
| `limits.maxToolCalls` | `number` | `64` | Maximum tool calls allowed in one run. |
| `limits.maxOutputBytes` | `number` | `262144` | Maximum serialized `return_value` + `logs` size. |
| `limits.timeoutMs` | `number` | `30000` | Wall-clock deadline across VM ticks and async tools. |
| `limits.maxStateBytes` | `number` | `1048576` | Maximum serialized persistent `state` size. |
| `policy.allowTools` | `string[]` | — | Allowlist of permitted tool names (intersected with instance defaults). |
| `policy.denyTools` | `string[]` | — | Denylist of blocked tool names (unioned with instance defaults; takes precedence). |
| `policy.beforeToolCall` | `(name, args) => boolean \| Promise<boolean>` | — | Dynamic approval hook; returning `false` rejects with `KestrelError("POLICY_DENIED")`. |
| `policy.mode` | `PermissionMode` | — | What tools may do without a question, see below. The stricter of the instance and the call counts. |
| `policy.approve` | `(name, args) => boolean \| Promise<boolean>` | — | Asks the user about what the mode does not allow by itself. Only `true` allows it. The time it takes counts for `timeoutMs`. |

### Permission modes

These are the modes of the Kestrel apps. `PERMISSION_MODES` has their values and names, for a menu, and `kestrel.setPermissionMode(mode)` changes the one of an instance.

| `mode` | Name | Runs by itself | Other tools |
| --- | --- | --- | --- |
| `workspace-write` or `auto` | Auto | All tools | — |
| `accept-edits` | Accept edits | Tools of the kind `read` and `edit` | `approve` decides |
| `interactive` or `manual` | Manual | Tools of the kind `read` | `approve` decides |
| `read-only` | Read only | Tools of the kind `read` | Rejected |

Say what your own tools do with `kind: "read"` or `kind: "edit"`. One without a kind counts as neither, like the tools of MCP servers and the handlers in `tools` of a single call. The workspace tools of `@kestrel-code/wasm/local` and `/ide` have theirs.

```ts
import { Kestrel } from "@kestrel-code/wasm";
import { registerLocalWorkspaceTools } from "@kestrel-code/wasm/local";

const kestrel = await Kestrel.create({
  policy: {
    mode: "accept-edits",
    approve: (name, args) => confirm(`Run ${name} with ${JSON.stringify(args)}?`),
  },
});
await registerLocalWorkspaceTools(kestrel); // reads and edits files without a question
```

Persistent VM `state` is transactional: if a script throws, times out, is aborted, or violates `maxOutputBytes` / `maxStateBytes`, `state` is left unchanged.

## Typed Errors (`KestrelError`)

All errors thrown by `Kestrel` (and emitted via `{ type: "error", error }` in `executeStream`) are instances of `KestrelError` with a machine-readable `code`:

- `INIT_ERROR` — WASM initialization failed.
- `VALIDATION_ERROR` — Invalid JSON, schema, request, or options payload.
- `POLICY_DENIED` — Tool call blocked by `allowTools`, `denyTools`, `mode`, `beforeToolCall`, or `approve`.
- `TIMEOUT` — Execution exceeded `timeoutMs`.
- `ABORTED` — Execution cancelled via `AbortSignal`.
- `LIMIT_EXCEEDED` — Exceeded `maxSteps`, `maxToolCalls`, `maxOutputBytes`, or `maxStateBytes`.
- `EXECUTION_ERROR` — Script runtime error or host failure.
- `DISPOSED` — Method called after `kestrel.dispose()`.

## Adding External Tools & Skills

You can register external tools (with bound async handlers) and external `SKILL.md` documents incrementally at runtime:

```ts
import { Kestrel } from "@kestrel-code/wasm";

const kestrel = await Kestrel.create();

// Bind external tools directly — no need to re-pass handlers on every executeCode() call.
kestrel.addTool(
  {
    name: "get_weather",
    description: "Fetch current weather for a city",
    parameters: {
      type: "object",
      properties: { city: { type: "string" } },
      required: ["city"],
    },
  },
  async ({ city }) => {
    const res = await fetch(`https://wttr.in/${encodeURIComponent(String(city))}?format=j1`);
    return await res.text();
  },
);

// Load external SKILL.md files from strings or remote URLs.
kestrel.registerSkill(`---
name: api-design
description: Review REST and GraphQL API contracts
triggers: [openapi, endpoint]
---
Always validate pagination and error envelopes.
`);
await kestrel.loadSkillFromUrl("https://example.com/skills/security.md");

const report = await kestrel.executeCode(`return tools.get_weather({ city: "Lagos" }).content;`);
```

## External MCP Servers (`@kestrel-code/wasm/mcp`)

Connect any remote Streamable HTTP / JSON-RPC MCP server so its tools are automatically indexed for BM25 discovery and callable from Code Mode scripts:

```ts
import { Kestrel } from "@kestrel-code/wasm";
import { connectMcpHttp } from "@kestrel-code/wasm/mcp";

const kestrel = await Kestrel.create();
const mcp = await connectMcpHttp(kestrel, "https://mcp.example.com/mcp", {
  headers: { Authorization: "Bearer <token>" },
  prefix: "remote_",
});

const hits = kestrel.searchTools("create issue", { limit: 3 });
const report = await kestrel.executeCode(`return tools.remote_list_issues({ limit: 5 }).content;`);

mcp.disconnect();
kestrel.dispose();
```

## Multi-Tenant Server-Side Sandboxing (`@kestrel-code/wasm/sandbox`)

Run untrusted agent scripts in isolated per-tenant WASM instances with ~1 ms startup, strict fuel/time/memory limits, automatic LRU eviction, and idle TTL disposal — lighter than containers or microVMs:

```ts
import { KestrelPool } from "@kestrel-code/wasm/sandbox";

const pool = new KestrelPool({
  maxSessions: 128,
  idleTtlMs: 5 * 60_000,
  limits: { maxSteps: 25_000, timeoutMs: 5_000, maxStateBytes: 65_536 },
  policy: { denyTools: ["delete_account"] },
  onCreate: (kestrel, tenantId) => {
    kestrel.addTool(
      { name: "tenant_info", description: "Read tenant metadata", parameters: { type: "object", properties: {} } },
      () => ({ tenantId }),
    );
  },
});

const report = await pool.executeForTenant("org_42", `return tools.tenant_info({}).content;`);
pool.disposeAll();
```

## Remote / Edge MCP Server & BM25 Tool Router (`@kestrel-code/wasm/edge`)

Drop a Web Standard `Request -> Response` MCP server with built-in BM25 tool discovery (`kestrel_search_tools`) and optional sandboxed Code Mode execution (`kestrel_execute_code`) straight into Cloudflare Workers, Durable Objects, Deno Deploy, or Vercel Edge:

```ts
import wasmModule from "@kestrel-code/wasm/kestrel_wasm_bg.wasm";
import { createMcpEdgeHandler } from "@kestrel-code/wasm/edge";

const handler = createMcpEdgeHandler({
  wasm: wasmModule,
  serverInfo: { name: "acme-edge-mcp", version: "1.0.0" },
  exposeSearchTool: true,
  exposeCodeMode: true,
  cors: true,
  tools: [
    {
      name: "lookup_order",
      description: "Fetch order status by order ID",
      parameters: { type: "object", properties: { id: { type: "string" } }, required: ["id"] },
      handler: async ({ id }) => ({ id, status: "shipped" }),
    },
  ],
});

export default { fetch: handler };
```

## Privacy-First Offline / Local Agents (`@kestrel-code/wasm/local`)

Run a zero-cloud coding or document agent over local Ollama, LM Studio / llama.cpp, or in-browser WebLLM models plus an OPFS (Origin Private File System) virtual workspace with automatic `.pdf` and `.ipynb` reading:

```ts
import { Kestrel } from "@kestrel-code/wasm";
import { createLocalModelAdapter, registerLocalWorkspaceTools } from "@kestrel-code/wasm/local";

const kestrel = await Kestrel.create();
await registerLocalWorkspaceTools(kestrel, { useOpfs: true, opfsSubdir: "project" });

const localModel = createLocalModelAdapter({
  provider: "ollama", // or "openai-compatible" or "webllm"
  model: "qwen2.5-coder:14b",
});

const reply = await localModel.chat([{ role: "user", content: "Summarize notes.pdf" }], {
  tools: kestrel.listTools(),
});
```

## Mobile & Hybrid WebView Bridge (`@kestrel-code/wasm/bridge`)

Expose Kestrel WASM across a WebView or Web Worker `postMessage` boundary (React Native WebView, Capacitor, Electron, Tauri) and let native mobile/desktop plugins register native tools callable from Code Mode scripts:

```ts
import { Kestrel } from "@kestrel-code/wasm";
import { createWebViewHost, createWebViewClient } from "@kestrel-code/wasm/bridge";

// Inside WebView / Worker:
const kestrel = await Kestrel.create();
const host = createWebViewHost(kestrel, webViewTransport, { serializeJson: true });

// In React Native / Capacitor / Tauri host:
const client = createWebViewClient(nativeTransport, { serializeJson: true });
await client.registerNativeTool(
  {
    name: "get_device_locale",
    description: "Read native OS locale",
    parameters: { type: "object", properties: {} },
  },
  async () => "en-GB",
);
const report = await client.executeCode(`return tools.get_device_locale({}).content;`);
```

## Browser IDEs & Extensions (`@kestrel-code/wasm/ide`)

Mount any browser IDE virtual filesystem (`vscode.workspace.fs` on `vscode.dev` / `github.dev`, CodeSandbox, StackBlitz, Monaco, or Theia) as path-confined Kestrel tools with editor selection, diagnostics, and inline cursor suggestion helpers:

```ts
import * as vscode from "vscode";
import { Kestrel } from "@kestrel-code/wasm";
import { createVsCodeWebFs, registerBrowserIdeAdapter } from "@kestrel-code/wasm/ide";

const kestrel = await Kestrel.create();
const folder = vscode.workspace.workspaceFolders?.[0];
if (folder) {
  const fs = createVsCodeWebFs(
    { fs: vscode.workspace.fs, joinPath: vscode.Uri.joinPath },
    folder.uri,
  );
  const ide = registerBrowserIdeAdapter(kestrel, {
    fs,
    getSelection: () => {
      const ed = vscode.window.activeTextEditor;
      return ed ? { path: ed.document.uri.path, text: ed.document.getText(ed.selection) } : null;
    },
  });
  const report = await kestrel.executeCode(`return tools.list_files({}).content;`);
  console.log(report.return_value);
  ide.unregister();
}
```

## Where `@kestrel-code/wasm` Runs (7 Target Environments)

| # | Target Environment | How `@kestrel-code/wasm` Fits | Status |
| --- | --- | --- | --- |
| 1 | **Browser IDEs & Extensions (`vscode.dev`, `github.dev`, Zed)** | Mount `vscode.workspace.fs` or any web IDE VFS via `@kestrel-code/wasm/ide` (`createVsCodeWebFs`, `registerBrowserIdeAdapter`). The Kestrel extension for VS Code does not use it yet. | Ready (`@kestrel-code/wasm/ide`) |
| 2 | **Multi-Tenant Server-Side Sandboxing** | Isolated per-tenant WASM sessions with fuel/timeout/state limits and LRU eviction via `@kestrel-code/wasm/sandbox`. | Ready (`KestrelPool`) |
| 3 | **Zero-Server / Privacy-First Local Agents** | Offline client-side agents over local PDFs, Jupyter notebooks, OPFS workspaces, and Ollama / OpenAI-compatible / WebLLM via `@kestrel-code/wasm/local`. | Ready (`createLocalModelAdapter`, `registerLocalWorkspaceTools`) |
| 4 | **Single-Artifact Polyglot SDKs (Go, Python, Java, .NET)** | Single `wasm32-wasip2` / `wasm32-wasip1` WASI command that speaks JSON-RPC over stdin and stdout (`kestrel-wasi`) for Go (`wazero`), Python (`wasmtime`), Java (`Chicory`), and .NET (`Wasmtime`) with zero native FFI builds. | Ready ([`crates/kestrel-wasi`](https://github.com/kunemi-group/kestrel/tree/main/crates/kestrel-wasi)) |
| 5 | **Remote / Edge MCP Servers & Tool Routers** | Web Standard MCP server + BM25 tool router for Cloudflare Workers, Durable Objects, Deno, and Vercel Edge via `@kestrel-code/wasm/edge`. | Ready (`createMcpEdgeHandler`) |
| 6 | **Interactive Docs, Prompt & Eval Playgrounds** | Live browser playgrounds for tool routing, model normalization, cost calculation, and sandboxed script replays. | Ready (`@kestrel-code/wasm`) |
| 7 | **Mobile & Hybrid Apps (Capacitor, React Native, Tauri WebView)** | Portable WebView / Worker JSON-RPC bridge with native tool callbacks & streaming via `@kestrel-code/wasm/bridge`. | Ready (`createWebViewHost`, `createWebViewClient`) |

## Full API Overview

- **Lifecycle**: `Kestrel.create(options?)`, `Kestrel.fromHarness(harness, defaults?)`, `getState()`, `resetState()`, `dispose()`, `raw`, `disposed`.
- **Code Mode VM**: `executeCode(options)`, `executeStream(options)`.
- **Models & Costs**: `listModels(provider?)`, `addCustomModel(alias, spec, options?)`, `inspectModel(spec)`, `estimateCost(spec, usage)`.
- **Tools**: `registerTools(tools)`, `addTool(tool, handler?)`, `removeTool(name)`, `listTools()`, `getToolHandler(name)`, `searchTools(query, options?)`.
- **Skills**: `registerSkill(markdown, fallbackName?)`, `registerSkills(list)`, `removeSkill(name)`, `loadSkillFromUrl(url, options?)`, `listSkills()`, `renderSkillsPromptIndex()`, `matchSkillTriggers(prompt, paths?)`, `searchSkills(query, options?)`.
- **Adapters**: `@kestrel-code/wasm/mcp` (`McpHttpClient`, `connectMcpHttp`), `@kestrel-code/wasm/sandbox` (`KestrelPool`), `@kestrel-code/wasm/edge` (`createMcpEdgeHandler`), `@kestrel-code/wasm/local` (`createLocalModelAdapter`, `registerLocalWorkspaceTools`), `@kestrel-code/wasm/bridge` (`createWebViewHost`, `createWebViewClient`, `createMemoryBridgePair`), `@kestrel-code/wasm/ide` (`registerBrowserIdeAdapter`, `createVsCodeWebFs`).
- **Normalization & Streaming**: `normalizeRequest(spec, request, options?)`, `extractXml(rawText, options?)`, `pushStreamChunk(chunk)`, `finishStream()`.
- **Utilities & Documents**: `checkJson(schema, value)`, `exportMarkdown(title, messages)`, `suggestionRequest(cursor)`, `readSuggestion(cursor, answer)`, `readPdf(bytes)`, `readNotebook(notebookJson)`, `editNotebook(cells, notebookJson?)`.

## Backwards Compatibility (Raw Bindings)

The low-level `wasm-bindgen` exports (`default` `init`, `initSync`, and `WasmHarness`) remain exported from `@kestrel-code/wasm` (and `@kestrel-code/wasm/raw`) with no breaking changes:

```ts
import init, { WasmHarness } from "@kestrel-code/wasm";

await init();
const harness = new WasmHarness();
```

## License

MIT
