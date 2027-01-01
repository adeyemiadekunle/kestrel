import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { test } from "node:test";
import { Kestrel, KestrelError } from "@kestrel-code/wasm";
import { createMcpEdgeHandler } from "@kestrel-code/wasm/edge";
import { connectMcpHttp, McpHttpClient } from "@kestrel-code/wasm/mcp";
import { KestrelPool } from "@kestrel-code/wasm/sandbox";

const wasmBytes = readFileSync(
  createRequire(import.meta.url).resolve("@kestrel-code/wasm/kestrel_wasm_bg.wasm"),
);

test("incremental external tools with bound handlers and external URL skills", async () => {
  const kestrel = await Kestrel.create({ wasm: wasmBytes });
  try {
    assert.equal(
      kestrel.addTool(
        {
          name: "double",
          description: "Multiply a number by two",
          parameters: { type: "object", properties: { n: { type: "number" } } },
        },
        async ({ n }) => String(Number(n) * 2),
      ),
      1,
    );
    assert.equal(kestrel.listTools().length, 1);

    // Executes using the bound handler without re-passing `tools`.
    const r1 = await kestrel.executeCode(`return Number(tools.double({ n: 21 }).content);`);
    assert.equal(r1.return_value, 42);

    // Per-call handler overrides bound handler for that invocation.
    const r2 = await kestrel.executeCode({
      code: `return tools.double({ n: 5 }).content;`,
      tools: { double: () => "overridden" },
    });
    assert.equal(r2.return_value, "overridden");

    assert.equal(kestrel.removeTool("double"), true);
    assert.equal(kestrel.removeTool("double"), false);
    assert.equal(kestrel.listTools().length, 0);

    // External skills batch + URL loading + removal.
    const loaded = kestrel.registerSkills([
      "---\nname: sql-safe\ndescription: Parameterize SQL queries\ntriggers: [sql]\n---\nUse bound params.\n",
    ]);
    assert.equal(loaded[0]?.frontmatter.name, "sql-safe");

    const remoteSkill = await kestrel.loadSkillFromUrl("https://skills.local/edge-sec.md", {
      fetch: async () =>
        new Response(
          "---\nname: edge-sec\ndescription: Harden edge handlers\ntriggers: [worker]\n---\nValidate all inputs.\n",
          { status: 200 },
        ),
    });
    assert.equal(remoteSkill.frontmatter.name, "edge-sec");
    assert.equal(kestrel.listSkills().length, 2);
    assert.equal(kestrel.removeSkill("edge-sec"), true);
    assert.equal(kestrel.listSkills().length, 1);
  } finally {
    kestrel.dispose();
  }
});

test("connectMcpHttp interoperates end-to-end with createMcpEdgeHandler and BM25 routing", async () => {
  const edgeHandler = createMcpEdgeHandler({
    wasm: wasmBytes,
    serverInfo: { name: "test-edge-mcp", version: "1.0.0" },
    exposeSearchTool: true,
    exposeCodeMode: true,
    cors: true,
    policy: { denyTools: ["admin_wipe"] },
    tools: [
      {
        name: "lookup_order",
        description: "Look up an ecommerce customer order status by ID",
        parameters: {
          type: "object",
          properties: { id: { type: "string" } },
          required: ["id"],
        },
        handler: async ({ id }) => ({ id, status: "shipped" }),
      },
      {
        name: "admin_wipe",
        description: "Dangerous admin wipe tool",
        parameters: { type: "object", properties: {} },
        handler: async () => "wiped",
      },
    ],
  });

  // Verify GET health check and CORS preflight.
  const health = await edgeHandler(new Request("https://edge.local/mcp", { method: "GET" }));
  assert.equal(health.status, 200);
  const healthJson = (await health.json()) as { ok: boolean; tools: string[] };
  assert.equal(healthJson.ok, true);
  assert.ok(healthJson.tools.includes("lookup_order"));

  const preflight = await edgeHandler(new Request("https://edge.local/mcp", { method: "OPTIONS" }));
  assert.equal(preflight.status, 204);
  assert.equal(preflight.headers.get("access-control-allow-origin"), "*");

  const inProcessFetch: typeof globalThis.fetch = async (input, init) => {
    const req = input instanceof Request ? input : new Request(input, init);
    return edgeHandler(req);
  };

  const clientKestrel = await Kestrel.create({ wasm: wasmBytes });
  try {
    const mcp = await connectMcpHttp(clientKestrel, "https://edge.local/mcp", {
      fetch: inProcessFetch,
      prefix: "remote_",
    });
    assert.ok(mcp.tools.some((t) => t.name === "remote_lookup_order"));
    assert.ok(mcp.tools.some((t) => t.name === "remote_kestrel_search_tools"));

    // Discover remote tools locally with BM25 and call them inside CodeModeVm!
    const hits = clientKestrel.searchTools("customer order status", { limit: 3 });
    assert.equal(hits[0]?.name, "remote_lookup_order");

    const report = await clientKestrel.executeCode(`
      const order = tools.remote_lookup_order({ id: "ORD-9" });
      const edgeSearch = tools.remote_kestrel_search_tools({ query: "order status", limit: 2 });
      const edgeVm = tools.remote_kestrel_execute_code({
        code: "return JSON.parse(tools.lookup_order({ id: 'ORD-10' }).content).status;"
      });
      const denied = tools.remote_admin_wipe({});
      return {
        order: JSON.parse(order.content),
        topRemoteHit: JSON.parse(edgeSearch.content)[0].name,
        edgeVmStatus: JSON.parse(edgeVm.content).return_value,
        deniedIsError: denied.is_error,
      };
    `);

    assert.deepEqual(report.return_value, {
      order: { id: "ORD-9", status: "shipped" },
      topRemoteHit: "lookup_order",
      edgeVmStatus: "shipped",
      deniedIsError: true,
    });

    mcp.disconnect();
    assert.equal(clientKestrel.listTools().length, 0);
  } finally {
    clientKestrel.dispose();
  }

  // Verify SSE (text/event-stream) response parsing in McpHttpClient.
  const sseClient = new McpHttpClient("https://sse.local/mcp", {
    fetch: async (_url, init) => {
      const body = JSON.parse(String(init?.body ?? "{}")) as { id?: number; method: string };
      if (body.method === "notifications/initialized") {
        return new Response(null, { status: 202 });
      }
      const result =
        body.method === "initialize"
          ? { protocolVersion: "2025-03-26", capabilities: {}, serverInfo: { name: "sse" } }
          : { content: [{ type: "text", text: "from-sse" }], isError: false };
      return new Response(`event: message\ndata: ${JSON.stringify({ jsonrpc: "2.0", id: body.id, result })}\n\n`, {
        status: 200,
        headers: { "content-type": "text/event-stream", "mcp-session-id": "sess-1" },
      });
    },
  });
  const sseRes = await sseClient.callTool("demo", {});
  assert.deepEqual(sseRes, { content: "from-sse", isError: false });
  assert.equal(sseClient.sessionId, "sess-1");
});

test("KestrelPool isolates tenants, enforces LRU maxSessions, sweeps idle TTL, and disposes cleanly", async () => {
  const pool = new KestrelPool({
    wasm: wasmBytes,
    maxSessions: 2,
    idleTtlMs: 1_000,
    limits: { maxSteps: 10_000 },
    onCreate: (kestrel, tenantId) => {
      kestrel.addTool(
        {
          name: "whoami",
          description: "Return current tenant ID",
          parameters: { type: "object", properties: {} },
        },
        () => tenantId,
      );
    },
  });

  try {
    const a = await pool.executeForTenant(
      "tenant-a",
      `state.secret = "alpha"; return tools.whoami({}).content;`,
    );
    const b = await pool.executeForTenant(
      "tenant-b",
      `state.secret = "beta"; return { who: tools.whoami({}).content, hadAlpha: state.secret === "alpha" };`,
    );

    assert.equal(a.return_value, "tenant-a");
    assert.deepEqual(b.return_value, { who: "tenant-b", hadAlpha: false });
    assert.equal(pool.size, 2);

    // Touch tenant-a so tenant-b becomes LRU, then acquire tenant-c -> evicts tenant-b.
    const instA = await pool.acquire("tenant-a");
    assert.deepEqual(instA.getState(), { secret: "alpha" });

    const instB = await pool.acquire("tenant-b");
    await pool.acquire("tenant-a"); // refresh tenant-a as MRU
    await pool.acquire("tenant-c"); // evicts tenant-b!

    assert.equal(pool.size, 2);
    assert.equal(pool.has("tenant-a"), true);
    assert.equal(pool.has("tenant-b"), false);
    assert.equal(pool.has("tenant-c"), true);
    assert.equal(instB.disposed, true);

    // Sweeping past idleTtlMs evicts and disposes all idle sessions.
    const evicted = pool.sweep(Date.now() + 5_000);
    assert.equal(evicted, 2);
    assert.equal(pool.size, 0);
    assert.equal(instA.disposed, true);
  } finally {
    pool.disposeAll();
  }

  await assert.rejects(
    () => pool.acquire("tenant-d"),
    (err: unknown) => err instanceof KestrelError && err.code === "DISPOSED",
  );
});

test("tools/call follows the policy of the Kestrel instance and that of the handler", async () => {
  const ran: string[] = [];
  let asked = 0;
  const beforeToolCall = () => {
    asked += 1;
    return true;
  };
  const kestrel = await Kestrel.create({ wasm: wasmBytes, policy: { denyTools: ["drop_db"], beforeToolCall } });
  try {
    for (const name of ["drop_db", "wipe", "read"]) {
      kestrel.addTool({ name, description: name, parameters: { type: "object", properties: {} } }, () => {
        ran.push(name);
        return name;
      });
    }
    const handler = createMcpEdgeHandler({ kestrel, policy: { denyTools: ["wipe"], beforeToolCall } });
    const call = async (name: string) => {
      const body = JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name } });
      const reply = await handler(new Request("https://edge.local/mcp", { method: "POST", body }));
      return ((await reply.json()) as { result: { isError: boolean } }).result.isError;
    };
    assert.deepEqual([await call("drop_db"), await call("wipe"), await call("read")], [true, true, false]);
    assert.deepEqual(ran, ["read"]);
    // The same hook in both places is asked once.
    assert.equal(asked, 1);
  } finally {
    kestrel.dispose();
  }
});

test("KestrelPool never takes a sandbox away from a running script", async () => {
  const pool = new KestrelPool({ wasm: wasmBytes, maxSessions: 1, idleTtlMs: 1_000 });
  try {
    let finish = () => {};
    const waits = new Promise<void>((resolve) => { finish = resolve; });
    const run = pool.executeForTenant("a", {
      code: `return tools.slow({}).content;`,
      tools: { slow: async () => { await waits; return "ok"; } },
    });
    while (!(pool.has("a") && (await pool.acquire("a")).busy)) await new Promise((resolve) => setTimeout(resolve, 1));
    assert.equal(pool.sweep(Date.now() + 5_000), 0);
    await assert.rejects(
      () => pool.acquire("b"),
      (err: unknown) => err instanceof KestrelError && err.code === "LIMIT_EXCEEDED",
    );
    finish();
    assert.equal((await run).return_value, "ok");
    await pool.acquire("b");
    assert.deepEqual([pool.has("a"), pool.has("b")], [false, true]);

    // Tenants that come at the same time do not break each other either.
    const both = await Promise.allSettled(["c", "d"].map((id) => pool.executeForTenant(id, "return 1;")));
    for (const one of both) {
      if (one.status === "rejected") assert.equal((one.reason as KestrelError).code, "LIMIT_EXCEEDED");
    }
    assert.ok(both.some(({ status }) => status === "fulfilled"));
  } finally {
    pool.disposeAll();
  }
});

test("edge handler refuses the GET stream and allows the protocol header", async () => {
  const handler = createMcpEdgeHandler({ wasm: wasmBytes, cors: true });
  const stream = await handler(
    new Request("https://edge.local/mcp", { headers: { accept: "text/event-stream" } }),
  );
  assert.equal(stream.status, 405);
  assert.match(stream.headers.get("allow") ?? "", /POST/);
  const preflight = await handler(new Request("https://edge.local/mcp", { method: "OPTIONS" }));
  assert.match(preflight.headers.get("access-control-allow-headers") ?? "", /mcp-protocol-version/);
});

test("an MCP client starts a new session when the server has forgotten the old one", async () => {
  let session = 0;
  let isGone = false;
  const calls: string[] = [];
  const client = new McpHttpClient("https://mcp.local", {
    fetch: async (_url, init) => {
      const body = JSON.parse(String(init?.body)) as { id?: number; method: string };
      const used = new Headers(init?.headers).get("mcp-session-id");
      calls.push(`${body.method} ${used ?? "-"}`);
      if (body.method === "initialize") session += 1;
      else if (isGone || used !== `s${session}`) return new Response("no such session", { status: 404 });
      if (body.id === undefined) return new Response(null, { status: 202 });
      const result = { content: [{ type: "text", text: "ok" }] };
      return Response.json({ jsonrpc: "2.0", id: body.id, result }, { headers: { "mcp-session-id": `s${session}` } });
    },
  });
  assert.equal((await client.callTool("a")).content, "ok");
  session += 1;
  const both = await Promise.all([client.callTool("a"), client.callTool("b")]);
  assert.deepEqual(both.map(({ content }) => content), ["ok", "ok"]);
  assert.equal(calls.filter((call) => call.startsWith("initialize")).length, 2, calls.join());
  // It gives up when the new session is not known either.
  isGone = true;
  await assert.rejects(client.callTool("a"), /404/);
});
