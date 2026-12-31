import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { test } from "node:test";
import { Kestrel, KestrelError, type ExecuteStreamEvent } from "@kestrel-code/wasm";
import {
  createMemoryBridgePair,
  createWebViewClient,
  createWebViewHost,
} from "@kestrel-code/wasm/bridge";
import {
  createLocalModelAdapter,
  normalizeSafePath,
  registerLocalWorkspaceTools,
  type OpfsDirectoryHandleLike,
} from "@kestrel-code/wasm/local";

const wasmBytes = readFileSync(
  createRequire(import.meta.url).resolve("@kestrel-code/wasm/kestrel_wasm_bg.wasm"),
);

function streamResponse(chunks: string[], contentType = "text/plain"): Response {
  const encoder = new TextEncoder();
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      for (const chunk of chunks) controller.enqueue(encoder.encode(chunk));
      controller.close();
    },
  });
  return new Response(body, { status: 200, headers: { "content-type": contentType } });
}

test("createLocalModelAdapter streams Ollama NDJSON, OpenAI-compatible SSE, and WebLLM", async () => {
  const ollama = createLocalModelAdapter({
    provider: "ollama",
    model: "qwen2.5-coder:14b",
    fetch: async () =>
      streamResponse(
        [
          `${JSON.stringify({ message: { thinking: "check ", content: "" }, done: false })}\n`,
          `${JSON.stringify({ message: { content: "Hello " }, done: false })}\n`,
          `${JSON.stringify({
            message: {
              content: "local",
              tool_calls: [{ id: "tc1", function: { name: "read_file", arguments: { path: "a.txt" } } }],
            },
            done: true,
            prompt_eval_count: 12,
            eval_count: 8,
          })}\n`,
        ],
        "application/x-ndjson",
      ),
  });

  const ollamaRes = await ollama.chat([{ role: "user", content: "Hi" }]);
  assert.equal(ollamaRes.thinking, "check ");
  assert.equal(ollamaRes.content, "Hello local");
  assert.equal(ollamaRes.toolCalls[0]?.name, "read_file");
  assert.deepEqual(ollamaRes.toolCalls[0]?.arguments, { path: "a.txt" });
  assert.deepEqual(ollamaRes.usage, { input_tokens: 12, output_tokens: 8 });

  const lmStudio = createLocalModelAdapter({
    provider: "openai-compatible",
    model: "local-coder",
    fetch: async () =>
      streamResponse(
        [
          `data: ${JSON.stringify({ choices: [{ delta: { reasoning_content: "hmm" } }] })}\n\n`,
          `data: ${JSON.stringify({ choices: [{ delta: { content: "Done", tool_calls: [{ index: 0, id: "c1", function: { name: "list_files", arguments: "{\"prefix\":" } }] } }] })}\n\n`,
          `data: ${JSON.stringify({ choices: [{ delta: { tool_calls: [{ index: 0, function: { arguments: "\"src\"}" } }] } }], usage: { prompt_tokens: 5, completion_tokens: 3 } })}\n\n`,
          "data: [DONE]\n\n",
        ],
        "text/event-stream",
      ),
  });

  const lmRes = await lmStudio.chat([{ role: "user", content: "List src" }]);
  assert.equal(lmRes.thinking, "hmm");
  assert.equal(lmRes.content, "Done");
  assert.equal(lmRes.toolCalls[0]?.name, "list_files");
  assert.deepEqual(lmRes.toolCalls[0]?.arguments, { prefix: "src" });
  assert.deepEqual(lmRes.usage, { input_tokens: 5, output_tokens: 3 });

  const webllm = createLocalModelAdapter({
    provider: "webllm",
    model: "Qwen2.5-Coder-3B-Instruct-q4f16_1-MLC",
    engine: {
      chat: {
        completions: {
          create: async () => ({
            async *[Symbol.asyncIterator]() {
              yield { choices: [{ delta: { content: "Zero " } }] };
              yield { choices: [{ delta: { content: "cloud!" } }], usage: { prompt_tokens: 4, completion_tokens: 2 } };
            },
          }),
        },
      },
    },
  });

  const webRes = await webllm.chat([{ role: "user", content: "Ping" }]);
  assert.equal(webRes.content, "Zero cloud!");
  assert.deepEqual(webRes.usage, { input_tokens: 4, output_tokens: 2 });

  // WebLLM streams tool calls in parts, as OpenAI does.
  const calling = createLocalModelAdapter({
    provider: "webllm",
    engine: {
      chat: {
        completions: {
          create: async () => ({
            async *[Symbol.asyncIterator]() {
              yield { choices: [{ delta: { tool_calls: [{ index: 0, id: "w1", function: { name: "read_file", arguments: '{"pa' } }] } }] };
              yield { choices: [{ delta: { tool_calls: [{ index: 0, function: { arguments: 'th":"a"}' } }, { index: 1, function: { name: "list_files" } }] } }] };
            },
          }),
        },
      },
    },
  });
  assert.deepEqual((await calling.chat([{ role: "user", content: "Read" }])).toolCalls, [
    { id: "w1", name: "read_file", arguments: { path: "a" } },
    { id: "local_call_1", name: "list_files", arguments: {} },
  ]);
});

test("registerLocalWorkspaceTools enforces path safety, edits files, parses notebooks, and mounts OPFS", async () => {
  assert.throws(
    () => normalizeSafePath("../etc/passwd"),
    (err: unknown) => err instanceof KestrelError && err.code === "POLICY_DENIED",
  );

  const kestrel = await Kestrel.create({ wasm: wasmBytes });
  try {
    const sampleNotebook = kestrel.editNotebook("# %% cell [code]\nprint('offline')\n");
    const ws = await registerLocalWorkspaceTools(kestrel, {
      initialFiles: {
        "src/app.ts": "export const mode = 'draft';\n",
        "analysis.ipynb": sampleNotebook,
      },
    });

    const report = await kestrel.executeCode(`
      const nb = tools.read_file({ path: "analysis.ipynb" });
      tools.edit_file({ path: "src/app.ts", find: "draft", replace: "prod" });
      tools.write_file({ path: "docs/note.md", content: "hello offline" });
      const hits = tools.search_files({ query: "prod" });
      const files = tools.list_files({});
      tools.delete_file({ path: "docs/note.md" });
      return {
        nbHasPrint: nb.content.includes("print('offline')"),
        hits: hits.content,
        files: files.content,
      };
    `);

    assert.deepEqual(report.return_value, {
      nbHasPrint: true,
      hits: "src/app.ts:1: export const mode = 'prod';",
      files: "analysis.ipynb\ndocs/note.md\nsrc/app.ts",
    });

    // Path traversal inside CodeModeVm hard-aborts with POLICY_DENIED.
    await assert.rejects(
      () => kestrel.executeCode(`return tools.read_file({ path: "../secret.txt" }).content;`),
      (err: unknown) => err instanceof KestrelError && err.code === "POLICY_DENIED",
    );
    assert.deepEqual(await ws.storage.listFiles(), ["analysis.ipynb", "src/app.ts"]);
    ws.unregister();
    assert.equal(kestrel.listTools().length, 0);

    // Mock OPFS FileSystemDirectoryHandle round-trip.
    const makeMockDir = (): OpfsDirectoryHandleLike => {
      const files = new Map<string, Uint8Array>();
      const dirs = new Map<string, OpfsDirectoryHandleLike>();
      const dir: OpfsDirectoryHandleLike = {
        async getDirectoryHandle(name, opts) {
          let sub = dirs.get(name);
          if (!sub) {
            if (!opts?.create) throw new Error(`Missing dir: ${name}`);
            sub = makeMockDir();
            dirs.set(name, sub);
          }
          return sub;
        },
        async getFileHandle(name, opts) {
          if (!files.has(name) && !opts?.create) throw new Error(`Missing file: ${name}`);
          if (!files.has(name)) files.set(name, new Uint8Array());
          return {
            async getFile() {
              const bytes = files.get(name) ?? new Uint8Array();
              return { async arrayBuffer() { return bytes.slice().buffer; } };
            },
            async createWritable() {
              return {
                async write(data) { files.set(name, new Uint8Array(data)); },
                async close() {},
              };
            },
          };
        },
        async removeEntry(name) {
          files.delete(name);
          dirs.delete(name);
        },
        async *entries() {
          for (const name of files.keys()) yield [name, { kind: "file" }];
          for (const [name, sub] of dirs.entries()) yield [name, { kind: "directory", ...sub }];
        },
      };
      return dir;
    };

    const opfsWs = await registerLocalWorkspaceTools(kestrel, {
      directoryHandle: makeMockDir(),
      readOnly: false,
    });
    await opfsWs.storage.writeFile("nested/hello.txt", "opfs-ok");
    assert.equal(await opfsWs.storage.readText("nested/hello.txt"), "opfs-ok");
    assert.deepEqual(await opfsWs.storage.listFiles(), ["nested/hello.txt"]);
    opfsWs.unregister();
  } finally {
    kestrel.dispose();
  }
});

test("createWebViewHost and createWebViewClient bridge RPC, native tools, streaming, and cancellation", async () => {
  const kestrel = await Kestrel.create({ wasm: wasmBytes });
  const { hostTransport, clientTransport } = createMemoryBridgePair();
  // Use React Native string-serialized mode (`serializeJson: true`) to test the strictest path.
  const host = createWebViewHost(kestrel, hostTransport, { serializeJson: true });
  const client = createWebViewClient(clientTransport, { serializeJson: true });

  try {
    const models = await client.listModels("gemini");
    assert.ok(models.length > 0);

    await client.registerNativeTool(
      {
        name: "device_locale",
        description: "Get the mobile device locale from native OS",
        parameters: { type: "object", properties: {} },
      },
      async () => "en-NG",
    );

    // Bytes survive JSON: what comes back is about the PDF, and not about how it was sent.
    const pdf = new Uint8Array(70_000).fill(65);
    const inProcess = (() => { try { return kestrel.readPdf(pdf); } catch (err) { return (err as Error).message; } })();
    assert.deepEqual(await client.readPdf(pdf).catch((err: Error) => err.message), inProcess);

    const hits = await client.searchTools("mobile device locale", { limit: 2 });
    assert.equal(hits[0]?.name, "device_locale");

    const rep = await client.executeCode(`
      const loc = tools.device_locale({});
      state.locale = loc.content;
      return loc.content;
    `);
    assert.equal(rep.return_value, "en-NG");
    assert.deepEqual(await client.getState(), { locale: "en-NG" });

    // Stream events across the WebView boundary.
    const streamed: ExecuteStreamEvent[] = [];
    for await (const ev of client.executeStream(`
      const loc = tools.device_locale({});
      console.log("loc:" + loc.content);
      return loc.content;
    `)) {
      streamed.push(ev);
    }
    assert.deepEqual(
      streamed.map((e) => e.type),
      ["start", "tool_call", "tool_result", "log", "completed"],
    );

    // Mid-flight AbortSignal cancellation across the WebView boundary.
    let slowTimer: ReturnType<typeof setTimeout> | undefined;
    await client.registerNativeTool(
      {
        name: "slow_native",
        description: "Slow native call",
        parameters: { type: "object", properties: {} },
      },
      async () => {
        await new Promise<void>((resolve) => {
          slowTimer = setTimeout(resolve, 400);
        });
        return "too-late";
      },
    );
    const controller = new AbortController();
    setTimeout(() => controller.abort(), 25);
    await assert.rejects(
      () => client.executeCode({ code: `return tools.slow_native({}).content;`, signal: controller.signal }),
      (err: unknown) => err instanceof KestrelError && err.code === "ABORTED",
    );
    if (slowTimer !== undefined) clearTimeout(slowTimer);

    // Policy errors preserve KestrelError code across the bridge.
    await assert.rejects(
      () =>
        client.executeCode({
          code: `return tools.device_locale({}).content;`,
          policy: { denyTools: ["device_locale"] },
        }),
      (err: unknown) => err instanceof KestrelError && err.code === "POLICY_DENIED",
    );
  } finally {
    client.dispose();
    host.dispose();
    kestrel.dispose();
  }
});

test("local adapter rejects when the server reports an error mid-stream", async () => {
  const ask = (provider: "ollama" | "openai-compatible", chunks: string[]) =>
    createLocalModelAdapter({ provider, model: "m", fetch: async () => streamResponse(chunks) }).chat([
      { role: "user", content: "Hi" },
    ]);
  const half = JSON.stringify({ message: { content: "Half" }, done: false });
  await assert.rejects(ask("ollama", [`${half}\n`, '{"error":"out of memory"}\n']), /out of memory/);
  await assert.rejects(ask("ollama", [`${half}\n`]), /before the answer was complete/);

  const delta = (finish_reason: string | null) =>
    `data: ${JSON.stringify({ choices: [{ delta: { content: "Half" }, finish_reason }] })}\n\n`;
  const error = 'data: {"error":{"message":"out of memory"}}\n\n';
  await assert.rejects(ask("openai-compatible", [delta(null), error]), /out of memory/);
  await assert.rejects(ask("openai-compatible", [delta(null)]), /before the answer was complete/);
  // Not every server sends `[DONE]`.
  assert.equal((await ask("openai-compatible", [delta("stop")])).content, "Half");
});
