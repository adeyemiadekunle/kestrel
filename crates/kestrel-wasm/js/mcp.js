import { KestrelError } from "./index.js";

const DEFAULT_PROTOCOL_VERSION = "2025-03-26";

function parseSseJsonRpc(bodyText) {
  let lastPayload = null;
  const blocks = bodyText.split(/\r?\n\r?\n/);
  for (const block of blocks) {
    const dataLines = [];
    for (const line of block.split(/\r?\n/)) {
      if (line.startsWith("data:")) {
        dataLines.push(line.slice(5).trimStart());
      }
    }
    if (dataLines.length === 0) continue;
    const raw = dataLines.join("\n").trim();
    if (!raw || raw === "[DONE]") continue;
    try {
      const parsed = JSON.parse(raw);
      if (parsed && typeof parsed === "object" && ("result" in parsed || "error" in parsed)) {
        lastPayload = parsed;
      }
    } catch {
      // Ignore non-JSON SSE keepalive events.
    }
  }
  return lastPayload;
}

function formatMcpCallResult(result) {
  const isError = Boolean(result?.isError);
  if (typeof result?.content === "string") {
    return { content: result.content, isError };
  }
  if (Array.isArray(result?.content)) {
    const parts = result.content.map((item) => {
      if (typeof item === "string") return item;
      if (item && typeof item === "object") {
        if (item.type === "text" && typeof item.text === "string") return item.text;
        if (item.type === "resource" && typeof item.resource?.text === "string") {
          return item.resource.text;
        }
        return JSON.stringify(item);
      }
      return String(item);
    });
    return { content: parts.join("\n"), isError };
  }
  if (result?.structuredContent !== undefined) {
    return { content: JSON.stringify(result.structuredContent), isError };
  }
  return { content: JSON.stringify(result ?? null), isError };
}

/**
 * Lightweight Streamable HTTP / JSON-RPC 2.0 MCP client for Browser, Edge, and Node runtimes.
 */
export class McpHttpClient {
  /**
   * @param {string | URL} url
   * @param {object} [options]
   */
  constructor(url, options = {}) {
    this.url = typeof url === "string" ? url : url.toString();
    this._headers = { ...(options.headers ?? {}) };
    this._fetch = options.fetch ?? globalThis.fetch;
    this._clientInfo = options.clientInfo ?? { name: "@kestrel-code/wasm", version: "0.14.0" };
    this._protocolVersion = options.protocolVersion ?? DEFAULT_PROTOCOL_VERSION;
    this._nextId = 1;
    this._sessionId = null;
    this._initialized = false;
    this._renewal = null;
  }

  get sessionId() {
    return this._sessionId;
  }

  async _rpc(method, params, options = {}) {
    if (typeof this._fetch !== "function") {
      throw new KestrelError("EXECUTION_ERROR", "No fetch implementation available for MCP client");
    }
    const id = options.notification ? undefined : this._nextId++;
    const body = options.notification
      ? { jsonrpc: "2.0", method, ...(params !== undefined ? { params } : {}) }
      : { jsonrpc: "2.0", id, method, ...(params !== undefined ? { params } : {}) };

    const headers = {
      "content-type": "application/json",
      accept: "application/json, text/event-stream",
      ...this._headers,
    };
    if (this._sessionId) {
      headers["mcp-session-id"] = this._sessionId;
    }

    const res = await this._fetch(this.url, {
      method: "POST",
      headers,
      body: JSON.stringify(body),
      signal: options.signal,
    });

    // The server has forgotten the session, for example after a restart. A new one goes on.
    const used = headers["mcp-session-id"];
    if (res.status === 404 && used && !options.notification && !options.isRetry) {
      if (this._sessionId === used) {
        this._sessionId = null;
        this._initialized = false;
        this._renewal = this.initialize().finally(() => {
          this._renewal = null;
        });
      }
      await this._renewal;
      return this._rpc(method, params, { ...options, isRetry: true });
    }

    const sid = res.headers?.get?.("mcp-session-id");
    if (sid) {
      this._sessionId = sid;
    }

    if (options.notification) {
      return undefined;
    }

    if (!res.ok) {
      const detail = await res.text().catch(() => "");
      throw new KestrelError(
        "EXECUTION_ERROR",
        `MCP HTTP request '${method}' failed with HTTP ${res.status}${detail ? `: ${detail}` : ""}`,
        { details: { method, status: res.status, url: this.url } },
      );
    }

    const contentType = (res.headers?.get?.("content-type") ?? "").toLowerCase();
    let payload;
    if (contentType.includes("text/event-stream")) {
      const text = await res.text();
      payload = parseSseJsonRpc(text);
      if (!payload) {
        throw new KestrelError(
          "EXECUTION_ERROR",
          `MCP SSE response for '${method}' contained no JSON-RPC payload`,
        );
      }
    } else {
      payload = await res.json();
    }

    if (payload?.error) {
      throw new KestrelError(
        "EXECUTION_ERROR",
        payload.error.message || `MCP JSON-RPC error (${payload.error.code ?? "unknown"})`,
        { details: payload.error },
      );
    }
    return payload?.result;
  }

  async initialize(options = {}) {
    if (this._initialized) return undefined;
    const result = await this._rpc(
      "initialize",
      {
        protocolVersion: this._protocolVersion,
        capabilities: {},
        clientInfo: this._clientInfo,
      },
      options,
    );
    await this._rpc("notifications/initialized", undefined, {
      ...options,
      notification: true,
    }).catch(() => {});
    this._initialized = true;
    return result;
  }

  async listTools(options = {}) {
    if (!this._initialized) {
      await this.initialize(options);
    }
    const all = [];
    let cursor;
    for (let page = 0; page < 50; page++) {
      const result = await this._rpc(
        "tools/list",
        cursor ? { cursor } : {},
        options,
      );
      const batch = Array.isArray(result?.tools) ? result.tools : [];
      all.push(...batch);
      if (!result?.nextCursor) break;
      cursor = result.nextCursor;
    }
    return all;
  }

  async callTool(name, args = {}, options = {}) {
    if (!this._initialized) {
      await this.initialize(options);
    }
    const result = await this._rpc(
      "tools/call",
      { name, arguments: args ?? {} },
      options,
    );
    return formatMcpCallResult(result);
  }
}

/**
 * Connects a remote Streamable HTTP MCP server to a {@link Kestrel} instance:
 * discovers tools via `tools/list`, registers them into Kestrel's BM25 search index,
 * and binds async handlers that forward invocations to `tools/call`.
 *
 * @param {import("./index.js").Kestrel} kestrel
 * @param {string | URL} url
 * @param {object} [options]
 */
export async function connectMcpHttp(kestrel, url, options = {}) {
  const client = new McpHttpClient(url, options);
  const serverInfo = await client.initialize({ signal: options.signal });
  const remoteTools = await client.listTools({ signal: options.signal });
  const prefix = options.prefix ?? "";
  const filter = options.filter;

  const registeredNames = [];
  const registeredTools = [];

  for (const tool of remoteTools) {
    if (!tool || typeof tool.name !== "string") continue;
    if (typeof filter === "function" && !filter(tool)) continue;

    const localName = `${prefix}${tool.name}`;
    const def = {
      name: localName,
      description: tool.description ?? "",
      parameters: tool.inputSchema ?? tool.parameters ?? { type: "object", properties: {} },
    };

    kestrel.addTool(def, async (args, ctx) => {
      return await client.callTool(tool.name, args, { signal: ctx.signal });
    });
    registeredNames.push(localName);
    registeredTools.push(def);
  }

  return {
    client,
    serverInfo,
    tools: registeredTools,
    disconnect() {
      if (kestrel.disposed) return;
      for (const name of registeredNames) {
        kestrel.removeTool(name);
      }
    },
  };
}
