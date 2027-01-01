import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { test } from "node:test";
import {
  Kestrel,
  KestrelError,
  PERMISSION_MODES,
  type ExecuteStreamEvent,
} from "@kestrel-code/wasm";

const wasmBytes = readFileSync(
  createRequire(import.meta.url).resolve("@kestrel-code/wasm/kestrel_wasm_bg.wasm"),
);

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

test("typed Kestrel SDK wraps catalog, tools, skills, XML, JSON schema, and notebooks", async () => {
  const kestrel = await Kestrel.create({ wasm: wasmBytes });
  try {
    const models = kestrel.listModels("gemini");
    assert.ok(models.length > 0);
    assert.ok(models.every((m) => m.provider === "gemini"));

    const custom = kestrel.addCustomModel("edge-llm", "compatible/qwen3-32b", {
      contextWindow: 65_536,
      notes: "Custom edge model",
    });
    assert.equal(custom.alias, "edge-llm");
    const inspected = kestrel.inspectModel("edge-llm");
    assert.equal(inspected.provider, "compatible");

    const cost = kestrel.estimateCost("openai/gpt-6.2-sol", {
      input_tokens: 1_000,
      output_tokens: 1_000,
    });
    assert.ok(cost > 0);

    const count = kestrel.registerTools([
      {
        name: "read_buffer",
        description: "Read active editor buffer in browser memory",
        parameters: { type: "object", properties: { path: { type: "string" } } },
      },
      {
        name: "search_docs",
        description: "Search API documentation",
        parameters: { type: "object", properties: { query: { type: "string" } } },
      },
    ]);
    assert.equal(count, 2);
    const hits = kestrel.searchTools("editor buffer", { limit: 2 });
    assert.equal(hits[0]?.name, "read_buffer");

    const skill = kestrel.registerSkill(
      "---\nname: edge-perf\ndescription: Optimize Edge latency\nglobs: [\"**/*.ts\"]\ntriggers: [latency]\n---\nAvoid blocking calls.\n",
    );
    assert.equal(skill.frontmatter.name, "edge-perf");
    assert.equal(kestrel.listSkills().length, 1);
    assert.equal(kestrel.matchSkillTriggers("check latency", ["src/app.ts"]).length, 1);
    assert.equal(kestrel.searchSkills("latency", { limit: 2 }).length, 1);

    const prep = kestrel.normalizeRequest("gemini/gemini-4-neon", {
      model: "gemini-4-neon",
      messages: [{ role: "user", parts: [{ type: "text", text: "Hi" }] }],
      thinking_level: "max",
    });
    assert.equal(prep.request.thinking_level, "xhigh");

    const extracted = kestrel.extractXml(
      "<think>plan</think>Hello <tool_call>{\"name\":\"read_buffer\",\"arguments\":{\"path\":\"a.ts\"}}</tool_call>",
      { knownTools: ["read_buffer"], parseToolCalls: true },
    );
    assert.deepEqual(extracted.thinking_blocks, ["plan"]);
    assert.equal(extracted.tool_calls[0]?.name, "read_buffer");

    const chunks = [
      ...kestrel.pushStreamChunk("Hi <thi"),
      ...kestrel.pushStreamChunk("nk>ok</think>there"),
      ...kestrel.finishStream(),
    ];
    assert.equal(
      chunks.filter((e) => e.type === "thinking_delta").map((e) => e.text).join(""),
      "ok",
    );

    assert.deepEqual(
      kestrel.checkJson({ type: "object", required: ["id"] }, { id: 1 }),
      { valid: true, error: null },
    );
    const invalid = kestrel.checkJson({ type: "object", required: ["id"] }, {});
    assert.equal(invalid.valid, false);
    assert.ok(invalid.error);

    const md = kestrel.exportMarkdown("Demo", [
      { role: "user", parts: [{ type: "text", text: "Hello" }] },
    ]);
    assert.match(md, /# Demo/);

    const cursor = { path: "a.ts", before: "const n = ", after: ";\n" };
    const req = kestrel.suggestionRequest(cursor);
    assert.equal(req.prompt, "const n = ");
    assert.equal(kestrel.readSuggestion(cursor, "```ts\n42\n```"), "42");

    const nb = kestrel.editNotebook("# %% cell [code]\nprint(1)\n");
    const shown = kestrel.readNotebook(nb);
    assert.match(shown.text, /print\(1\)/);
  } finally {
    kestrel.dispose();
  }
});

test("executeCode resolves async host tools, ordered repeated calls, and persistent state", async () => {
  const kestrel = await Kestrel.create({ wasm: wasmBytes });
  try {
    let seq = 0;
    const report = await kestrel.executeCode({
      code: `
        const first = tools.next_token({});
        const second = tools.next_token({});
        const user = tools.fetch_user({ id: 7 });
        state.tokens = [first.content, second.content];
        return { first: first.content, second: second.content, user: JSON.parse(user.content) };
      `,
      tools: {
        next_token: async () => {
          await sleep(5);
          seq += 1;
          return `tok-${seq}`;
        },
        fetch_user: async (args) => {
          await sleep(5);
          return { id: args.id, role: "builder" };
        },
      },
    });

    assert.equal(seq, 2);
    assert.deepEqual(report.return_value, {
      first: "tok-1",
      second: "tok-2",
      user: { id: 7, role: "builder" },
    });
    assert.deepEqual(kestrel.getState(), { tokens: ["tok-1", "tok-2"] });

    kestrel.resetState();
    assert.deepEqual(kestrel.getState(), {});
  } finally {
    kestrel.dispose();
  }
});

test("executeCode runs parallel([...]) batches concurrently and preserves order", async () => {
  const kestrel = await Kestrel.create({ wasm: wasmBytes });
  try {
    const timeline: string[] = [];
    let inFlight = 0;
    let maxInFlight = 0;

    const report = await kestrel.executeCode({
      code: `
        const out = parallel([
          { tool: "slow", args: { id: "first", delay: 25 } },
          { tool: "slow", args: { id: "second", delay: 5 } },
        ]);
        return out.map((item) => item.content);
      `,
      tools: {
        slow: async ({ id, delay }) => {
          inFlight += 1;
          maxInFlight = Math.max(maxInFlight, inFlight);
          timeline.push(`start:${String(id)}`);
          await sleep(Number(delay));
          timeline.push(`end:${String(id)}`);
          inFlight -= 1;
          return `done:${String(id)}`;
        },
      },
    });

    assert.equal(maxInFlight, 2);
    assert.deepEqual(report.return_value, ["done:first", "done:second"]);
    assert.equal(timeline.slice(0, 2).sort().join(","), "start:first,start:second");
  } finally {
    kestrel.dispose();
  }
});

test("script try/catch/finally cannot swallow async tool suspension", async () => {
  const kestrel = await Kestrel.create({ wasm: wasmBytes });
  try {
    let calls = 0;
    const report = await kestrel.executeCode({
      code: `
        let value = "unset";
        let caught = false;
        try {
          const res = tools.load_secret({ key: "alpha" });
          value = res.content;
        } catch (e) {
          caught = true;
          value = "swallowed";
        } finally {
          state.finalized = (state.finalized || 0) + 1;
        }
        return { value, caught, finalized: state.finalized };
      `,
      tools: {
        load_secret: async ({ key }) => {
          calls += 1;
          await sleep(5);
          return `secret:${String(key)}`;
        },
      },
    });

    assert.equal(calls, 1);
    assert.deepEqual(report.return_value, {
      value: "secret:alpha",
      caught: false,
      finalized: 1,
    });
  } finally {
    kestrel.dispose();
  }
});

test("executeStream emits start, tool_call, tool_result, log, completed, and error events", async () => {
  const kestrel = await Kestrel.create({ wasm: wasmBytes });
  try {
    const events: ExecuteStreamEvent[] = [];
    for await (const event of kestrel.executeStream({
      code: `
        const res = tools.echo({ msg: "hello" });
        console.log("echoed:" + res.content);
        return res.content;
      `,
      tools: {
        echo: async ({ msg }) => {
          await sleep(5);
          return String(msg).toUpperCase();
        },
      },
    })) {
      events.push(event);
    }

    assert.deepEqual(
      events.map((e) => e.type),
      ["start", "tool_call", "tool_result", "log", "completed"],
    );
    const toolCall = events[1];
    assert.equal(toolCall?.type, "tool_call");
    if (toolCall?.type === "tool_call") {
      assert.equal(toolCall.name, "echo");
      assert.equal(toolCall.parallel, false);
    }
    const toolResult = events[2];
    assert.equal(toolResult?.type, "tool_result");
    if (toolResult?.type === "tool_result") {
      assert.equal(toolResult.output, "HELLO");
      assert.equal(toolResult.isError, false);
    }

    const errEvents: ExecuteStreamEvent[] = [];
    for await (const event of kestrel.executeStream({
      code: `tools.blocked({});`,
      policy: { denyTools: ["blocked"] },
      tools: { blocked: () => "nope" },
    })) {
      errEvents.push(event);
    }
    const last = errEvents.at(-1);
    assert.equal(last?.type, "error");
    if (last?.type === "error") {
      assert.ok(last.error instanceof KestrelError);
      assert.equal(last.error.code, "POLICY_DENIED");
    }
  } finally {
    kestrel.dispose();
  }
});

test("sandbox limits enforce maxSteps, maxToolCalls, maxOutputBytes, maxStateBytes, and timeoutMs", async () => {
  const kestrel = await Kestrel.create({ wasm: wasmBytes });
  try {
    await kestrel.executeCode(`state.seed = "ok"; return true;`);

    await assert.rejects(
      () =>
        kestrel.executeCode({
          code: `let i = 0; while (true) { i += 1; }`,
          limits: { maxSteps: 200 },
        }),
      (err: unknown) => err instanceof KestrelError && err.code === "LIMIT_EXCEEDED",
    );

    await assert.rejects(
      () =>
        kestrel.executeCode({
          code: `tools.ping({}); tools.ping({}); return true;`,
          tools: { ping: async () => "pong" },
          limits: { maxToolCalls: 1 },
        }),
      (err: unknown) => err instanceof KestrelError && err.code === "LIMIT_EXCEEDED",
    );

    await assert.rejects(
      () =>
        kestrel.executeCode({
          code: `state.seed = "mutated"; let s = ""; for (let i = 0; i < 40; i++) { s = s + "aaaa"; } return s;`,
          limits: { maxOutputBytes: 64 },
        }),
      (err: unknown) => err instanceof KestrelError && err.code === "LIMIT_EXCEEDED",
    );
    assert.deepEqual(kestrel.getState(), { seed: "ok" });

    await assert.rejects(
      () =>
        kestrel.executeCode({
          code: `let s = ""; for (let i = 0; i < 40; i++) { s = s + "bbbb"; } state.big = s; return true;`,
          limits: { maxStateBytes: 64 },
        }),
      (err: unknown) => err instanceof KestrelError && err.code === "LIMIT_EXCEEDED",
    );
    assert.deepEqual(kestrel.getState(), { seed: "ok" });

    await assert.rejects(
      () =>
        kestrel.executeCode({
          code: `return tools.hang({}).content;`,
          tools: {
            hang: async () => {
              await sleep(400);
              return "late";
            },
          },
          limits: { timeoutMs: 35 },
        }),
      (err: unknown) => err instanceof KestrelError && err.code === "TIMEOUT",
    );
  } finally {
    kestrel.dispose();
  }
});

test("AbortSignal cancels pre-aborted and in-flight async executions", async () => {
  const kestrel = await Kestrel.create({ wasm: wasmBytes });
  try {
    const pre = new AbortController();
    pre.abort();
    await assert.rejects(
      () => kestrel.executeCode({ code: `return 1;`, signal: pre.signal }),
      (err: unknown) => err instanceof KestrelError && err.code === "ABORTED",
    );

    const live = new AbortController();
    setTimeout(() => live.abort(), 25);
    await assert.rejects(
      () =>
        kestrel.executeCode({
          code: `return tools.wait({}).content;`,
          tools: {
            wait: async () => {
              await sleep(400);
              return "done";
            },
          },
          signal: live.signal,
        }),
      (err: unknown) => err instanceof KestrelError && err.code === "ABORTED",
    );
  } finally {
    kestrel.dispose();
  }
});

test("tool permission policies enforce allowTools, denyTools, beforeToolCall, and instance defaults", async () => {
  let invoked = 0;
  const kestrel = await Kestrel.create({
    wasm: wasmBytes,
    policy: {
      allowTools: ["safe_read", "write_note"],
      denyTools: ["write_note"],
    },
  });
  try {
    // Default denyTools cannot be bypassed by per-call allowTools.
    await assert.rejects(
      () =>
        kestrel.executeCode({
          code: `tools.write_note({ text: "x" });`,
          policy: { allowTools: ["write_note"] },
          tools: {
            write_note: () => {
              invoked += 1;
              return "written";
            },
          },
        }),
      (err: unknown) => err instanceof KestrelError && err.code === "POLICY_DENIED",
    );
    assert.equal(invoked, 0);

    // Unlisted tool is rejected by allowTools.
    await assert.rejects(
      () =>
        kestrel.executeCode({
          code: `tools.delete_all({});`,
          tools: {
            delete_all: () => {
              invoked += 1;
              return "deleted";
            },
          },
        }),
      (err: unknown) => err instanceof KestrelError && err.code === "POLICY_DENIED",
    );
    assert.equal(invoked, 0);

    // beforeToolCall can deny dynamically based on args.
    await assert.rejects(
      () =>
        kestrel.executeCode({
          code: `tools.safe_read({ path: "/etc/passwd" });`,
          policy: {
            beforeToolCall: async (_name, args) => !String(args.path ?? "").startsWith("/etc"),
          },
          tools: {
            safe_read: () => {
              invoked += 1;
              return "secret";
            },
          },
        }),
      (err: unknown) => err instanceof KestrelError && err.code === "POLICY_DENIED",
    );
    assert.equal(invoked, 0);

    const ok = await kestrel.executeCode({
      code: `return tools.safe_read({ path: "README.md" }).content;`,
      policy: {
        beforeToolCall: async () => true,
      },
      tools: {
        safe_read: async ({ path }) => {
          invoked += 1;
          return `file:${String(path)}`;
        },
      },
    });
    assert.equal(invoked, 1);
    assert.equal(ok.return_value, "file:README.md");
  } finally {
    kestrel.dispose();
  }
});

test("permission modes decide by the kind of a tool, and ask about the rest", async () => {
  const ran: string[] = [];
  const asked: string[] = [];
  let answer: unknown = true;
  const tool = (name: string, kind?: "read" | "edit") => ({
    name,
    description: name,
    parameters: { type: "object", properties: {} },
    ...(kind ? { kind } : {}),
    handler: () => {
      ran.push(name);
      return "ok";
    },
  });
  const approve = (name: string) => {
    asked.push(name);
    return answer as boolean;
  };
  const kestrel = await Kestrel.create({ wasm: wasmBytes, policy: { approve } });
  /** Which of the three ran, and which were asked about. */
  const outcome = async (policy = {}, tools = {}) => {
    ran.length = asked.length = 0;
    for (const name of ["look", "change", "command"]) {
      await kestrel.executeCode({ code: `tools.${name}({});`, policy, tools }).catch((err) => {
        assert.ok(err instanceof KestrelError && err.code === "POLICY_DENIED", String(err));
      });
    }
    return { ran: [...ran], asked: [...asked] };
  };
  try {
    kestrel.registerTools([tool("look", "read"), tool("change", "edit"), tool("command")]);
    const all = ["look", "change", "command"];
    assert.deepEqual(await outcome(), { ran: all, asked: [] }, "no mode, as before");
    assert.deepEqual(await outcome({ mode: "auto" }), { ran: all, asked: [] });
    answer = false;
    assert.deepEqual(await outcome({ mode: "accept-edits" }), { ran: ["look", "change"], asked: ["command"] });
    assert.deepEqual(await outcome({ mode: "manual" }), { ran: ["look"], asked: ["change", "command"] });
    assert.deepEqual(await outcome({ mode: "read-only" }), { ran: ["look"], asked: [] });
    answer = true;
    assert.deepEqual(await outcome({ mode: "accept-edits" }), { ran: all, asked: ["command"] });
    answer = "yes";
    assert.deepEqual((await outcome({ mode: "accept-edits" })).ran, ["look", "change"], "only true allows");
    answer = true;

    // A call cannot loosen the mode of the instance, only tighten it.
    kestrel.setPermissionMode("manual");
    assert.equal(kestrel.permissionMode, "interactive");
    assert.deepEqual((await outcome({ mode: "auto" })).asked, ["change", "command"]);
    assert.deepEqual((await outcome({ mode: "read-only" })).ran, ["look"]);

    // Another handler under the name of a tool that only reads.
    const other = { look: () => ran.push("other") };
    assert.deepEqual((await outcome({}, other)).asked, all);
    // A tool that is registered again without its kind.
    kestrel.addTool(tool("look"));
    assert.deepEqual((await outcome()).asked, all);

    // For hosts that call the handler themselves, and with nobody to ask.
    await kestrel.checkToolPolicy("change", {}, {});
    const alone = await Kestrel.create({ wasm: wasmBytes, policy: { mode: "accept-edits" } });
    alone.registerTools([tool("change", "edit"), tool("command")]);
    await alone.checkToolPolicy("change");
    await assert.rejects(alone.checkToolPolicy("command"), { code: "POLICY_DENIED" });
    alone.dispose();

    // What is not known allows nothing.
    const wrong = { mode: "everything" as "auto" };
    await assert.rejects(kestrel.executeCode({ code: "return 1;", policy: wrong }), { code: "VALIDATION_ERROR" });
    assert.throws(() => kestrel.setPermissionMode("everything" as "auto"), { code: "VALIDATION_ERROR" });
    await assert.rejects(Kestrel.create({ wasm: wasmBytes, policy: wrong }), { code: "VALIDATION_ERROR" });
    assert.deepEqual(PERMISSION_MODES.map(({ label }) => label), ["Read only", "Manual", "Accept edits", "Auto"]);
  } finally {
    kestrel.dispose();
  }
});

test("dispose() frees the session idempotently and rejects subsequent calls", async () => {
  const kestrel = await Kestrel.create({ wasm: wasmBytes });
  assert.equal(kestrel.disposed, false);
  kestrel.dispose();
  assert.equal(kestrel.disposed, true);
  // Idempotent second dispose call.
  kestrel.dispose();

  assert.throws(
    () => kestrel.listModels(),
    (err: unknown) => err instanceof KestrelError && err.code === "DISPOSED",
  );
  await assert.rejects(
    () => kestrel.executeCode("return 1;"),
    (err: unknown) => err instanceof KestrelError && err.code === "DISPOSED",
  );
});

test("scripts that overlap on one instance call each tool once", async () => {
  const kestrel = await Kestrel.create({ wasm: wasmBytes });
  try {
    const orders: unknown[] = [];
    const code = `state.n = (state.n || 0) + 1; tools.charge({ order: state.n }); return state.n;`;
    const tools = {
      charge: async (args: Record<string, unknown>) => {
        orders.push(args.order);
        await sleep(orders.length === 1 ? 40 : 5);
        return "ok";
      },
    };
    assert.equal(kestrel.busy, false);
    const runs = Promise.all([kestrel.executeCode({ code, tools }), kestrel.executeCode({ code, tools })]);
    assert.equal(kestrel.busy, true);
    await runs;
    assert.equal(orders.length, 2);
    assert.equal(kestrel.busy, false);
    // One after the other, a script sees what the one before it left.
    assert.equal((await kestrel.executeCode({ code, tools })).return_value, 2);
  } finally {
    kestrel.dispose();
  }
});
