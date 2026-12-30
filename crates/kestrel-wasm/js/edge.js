import { Kestrel, KestrelError } from "./index.js";

const DEFAULT_PROTOCOL_VERSION = "2025-03-26";
const SEARCH_TOOL_NAME = "kestrel_search_tools";
const CODE_MODE_TOOL_NAME = "kestrel_execute_code";

const BUILTIN_SEARCH_DEF = {
  name: SEARCH_TOOL_NAME,
  description:
    "Search registered Edge tools using Okapi BM25 or regex:<pattern> to discover relevant tool schemas",
  inputSchema: {
    type: "object",
    properties: {
      query: { type: "string", description: "Natural language query or regex:<pattern>" },
      limit: { type: "number", description: "Maximum number of tool hits to return (default: 8)" },
    },
    required: ["query"],
  },
};

const BUILTIN_CODE_MODE_DEF = {
  name: CODE_MODE_TOOL_NAME,
  description:
    "Execute a sandboxed TypeScript/JavaScript Code Mode script with access to registered tools",
  inputSchema: {
    type: "object",
    properties: {
      code: { type: "string", description: "Script body to execute inside CodeModeVm" },
    },
    required: ["code"],
  },
};

function makeHeaders(cors, extra = {}) {
  const headers = {
    "content-type": "application/json; charset=utf-8",
    ...extra,
  };
  if (cors) {
    headers["access-control-allow-origin"] = typeof cors === "string" ? cors : "*";
    headers["access-control-allow-methods"] = "GET, POST, OPTIONS";
    headers["access-control-allow-headers"] = "content-type, authorization, mcp-session-id";
  }
  return headers;
}

function jsonResponse(body, status, cors) {
  return new Response(JSON.stringify(body), {
    status,
    headers: makeHeaders(cors),
  });
}

function rpcResult(id, result, cors) {
  return jsonResponse({ jsonrpc: "2.0", id, result }, 200, cors);
}

function rpcError(id, code, message, cors, httpStatus = 200) {
  return jsonResponse(
    { jsonrpc: "2.0", id: id ?? null, error: { code, message } },
    httpStatus,
    cors,
  );
}

async function checkEdgePolicy(policy, name, args) {
  if (!policy) return;
  if (Array.isArray(policy.denyTools) && policy.denyTools.includes(name)) {
    throw new KestrelError("POLICY_DENIED", `Tool '${name}' is denied by policy`);
  }
  if (Array.isArray(policy.allowTools) && !policy.allowTools.includes(name)) {
    throw new KestrelError("POLICY_DENIED", `Tool '${name}' is not in allowTools`);
  }
  if (typeof policy.beforeToolCall === "function") {
    const allowed = await policy.beforeToolCall(name, args);
    if (!allowed) {
      throw new KestrelError("POLICY_DENIED", `Tool '${name}' was rejected by beforeToolCall`);
    }
  }
}

function formatToolText(value) {
  if (value === null || value === undefined) return { text: "", isError: false };
  if (typeof value === "string") return { text: value, isError: false };
  if (typeof value === "object" && !Array.isArray(value) && typeof value.content === "string") {
    return {
      text: value.content,
      isError: Boolean(value.isError ?? value.is_error ?? false),
    };
  }
  return { text: JSON.stringify(value), isError: false };
}

/**
 * Create a Web Standard `(request: Request) => Promise<Response>` remote MCP server
 * and BM25 tool router powered by `@kestrel-code/wasm`.
 *
 * Works out of the box in Cloudflare Workers, Durable Objects, Deno Deploy,
 * Vercel Edge Functions, Bun, and Node.
 *
 * @param {object} [options]
 */
export function createMcpEdgeHandler(options = {}) {
  const serverInfo = {
    name: options.serverInfo?.name ?? "kestrel-edge-mcp",
    version: options.serverInfo?.version ?? "0.13.0",
  };
  const exposeSearchTool = options.exposeSearchTool ?? true;
  const exposeCodeMode = options.exposeCodeMode ?? false;
  const cors = options.cors ?? false;

  let readyPromise = null;
  let seededExternal = false;

  async function getKestrel() {
    if (options.kestrel) {
      if (!seededExternal) {
        seededExternal = true;
        if (Array.isArray(options.tools) && options.tools.length > 0) {
          for (const tool of options.tools) {
            options.kestrel.addTool(tool, tool.handler);
          }
        }
        if (Array.isArray(options.skills) && options.skills.length > 0) {
          options.kestrel.registerSkills(options.skills);
        }
      }
      return options.kestrel;
    }
    if (!readyPromise) {
      readyPromise = (async () => {
        const instance =
          typeof options.createKestrel === "function"
            ? await options.createKestrel()
            : await Kestrel.create({
                wasm: options.wasm,
                limits: options.limits,
                policy: options.policy,
              });
        if (Array.isArray(options.tools) && options.tools.length > 0) {
          instance.registerTools(options.tools);
        }
        if (Array.isArray(options.skills) && options.skills.length > 0) {
          instance.registerSkills(options.skills);
        }
        return instance;
      })().catch((err) => {
        readyPromise = null;
        throw err;
      });
    }
    return readyPromise;
  }

  return async function handleMcpRequest(request) {
    const method = (request.method || "GET").toUpperCase();

    if (method === "OPTIONS" && cors) {
      return new Response(null, { status: 204, headers: makeHeaders(cors) });
    }

    const kestrel = await getKestrel();

    if (method === "GET") {
      const registered = kestrel.listTools();
      return jsonResponse(
        {
          ok: true,
          server: serverInfo,
          tools: registered.map((t) => t.name),
          skills: kestrel.listSkills().map((s) => s.name),
        },
        200,
        cors,
      );
    }

    if (method !== "POST") {
      return jsonResponse({ error: "Method Not Allowed" }, 405, cors);
    }

    let body;
    try {
      body = await request.json();
    } catch {
      return rpcError(null, -32700, "Parse error: invalid JSON body", cors, 400);
    }

    if (!body || typeof body !== "object" || typeof body.method !== "string") {
      return rpcError(body?.id ?? null, -32600, "Invalid JSON-RPC request", cors, 400);
    }

    const id = body.id;
    const rpcMethod = body.method;
    const params = body.params ?? {};

    if (rpcMethod === "notifications/initialized" || id === undefined) {
      return new Response(null, { status: 202, headers: makeHeaders(cors) });
    }

    if (rpcMethod === "ping") {
      return rpcResult(id, {}, cors);
    }

    if (rpcMethod === "initialize") {
      return rpcResult(
        id,
        {
          protocolVersion: params.protocolVersion ?? DEFAULT_PROTOCOL_VERSION,
          capabilities: { tools: {} },
          serverInfo,
        },
        cors,
      );
    }

    if (rpcMethod === "tools/list") {
      const tools = kestrel.listTools().map((t) => ({
        name: t.name,
        description: t.description,
        inputSchema: t.parameters,
      }));
      if (exposeSearchTool && !tools.some((t) => t.name === SEARCH_TOOL_NAME)) {
        tools.unshift(BUILTIN_SEARCH_DEF);
      }
      if (exposeCodeMode && !tools.some((t) => t.name === CODE_MODE_TOOL_NAME)) {
        tools.push(BUILTIN_CODE_MODE_DEF);
      }
      return rpcResult(id, { tools }, cors);
    }

    if (rpcMethod === "tools/call") {
      const toolName = params.name;
      const toolArgs = params.arguments ?? {};
      if (typeof toolName !== "string" || toolName.length === 0) {
        return rpcError(id, -32602, "tools/call requires a non-empty `name`", cors);
      }

      if (toolName === SEARCH_TOOL_NAME && exposeSearchTool) {
        const query = String(toolArgs.query ?? "");
        const limit = typeof toolArgs.limit === "number" ? toolArgs.limit : 8;
        const hits = kestrel.searchTools(query, { limit });
        return rpcResult(
          id,
          { content: [{ type: "text", text: JSON.stringify(hits) }], isError: false },
          cors,
        );
      }

      if (toolName === CODE_MODE_TOOL_NAME && exposeCodeMode) {
        try {
          const report = await kestrel.executeCode({
            code: String(toolArgs.code ?? ""),
            limits: options.limits,
            policy: options.policy,
            signal: request.signal,
          });
          return rpcResult(
            id,
            { content: [{ type: "text", text: JSON.stringify(report) }], isError: false },
            cors,
          );
        } catch (err) {
          const message = err instanceof Error ? err.message : String(err);
          return rpcResult(
            id,
            { content: [{ type: "text", text: message }], isError: true },
            cors,
          );
        }
      }

      const handler = kestrel.getToolHandler(toolName);
      if (!handler) {
        return rpcError(id, -32602, `Unknown tool: ${toolName}`, cors);
      }

      try {
        await checkEdgePolicy(options.policy, toolName, toolArgs);
        const raw = await handler(toolArgs, { name: toolName, signal: request.signal });
        const { text, isError } = formatToolText(raw);
        return rpcResult(
          id,
          { content: [{ type: "text", text }], isError },
          cors,
        );
      } catch (err) {
        const message = err instanceof Error ? err.message : String(err);
        return rpcResult(
          id,
          { content: [{ type: "text", text: message }], isError: true },
          cors,
        );
      }
    }

    return rpcError(id, -32601, `Method not found: ${rpcMethod}`, cors);
  };
}
