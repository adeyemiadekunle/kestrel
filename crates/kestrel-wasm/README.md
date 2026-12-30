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

Persistent VM `state` is transactional: if a script throws, times out, is aborted, or violates `maxOutputBytes` / `maxStateBytes`, `state` is left unchanged.

## Typed Errors (`KestrelError`)

All errors thrown by `Kestrel` (and emitted via `{ type: "error", error }` in `executeStream`) are instances of `KestrelError` with a machine-readable `code`:

- `INIT_ERROR` — WASM initialization failed.
- `VALIDATION_ERROR` — Invalid JSON, schema, request, or options payload.
- `POLICY_DENIED` — Tool call blocked by `allowTools`, `denyTools`, or `beforeToolCall`.
- `TIMEOUT` — Execution exceeded `timeoutMs`.
- `ABORTED` — Execution cancelled via `AbortSignal`.
- `LIMIT_EXCEEDED` — Exceeded `maxSteps`, `maxToolCalls`, `maxOutputBytes`, or `maxStateBytes`.
- `EXECUTION_ERROR` — Script runtime error or host failure.
- `DISPOSED` — Method called after `kestrel.dispose()`.

## Full API Overview

- **Lifecycle**: `Kestrel.create(options?)`, `Kestrel.fromHarness(harness, defaults?)`, `getState()`, `resetState()`, `dispose()`, `raw`, `disposed`.
- **Code Mode VM**: `executeCode(options)`, `executeStream(options)`.
- **Models & Costs**: `listModels(provider?)`, `addCustomModel(alias, spec, options?)`, `inspectModel(spec)`, `estimateCost(spec, usage)`.
- **Tools**: `registerTools(tools)`, `searchTools(query, options?)`.
- **Skills**: `registerSkill(markdown, fallbackName?)`, `listSkills()`, `renderSkillsPromptIndex()`, `matchSkillTriggers(prompt, paths?)`, `searchSkills(query, options?)`.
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
