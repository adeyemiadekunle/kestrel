import { KestrelError } from "./index.js";

const DEFAULT_OLLAMA_URL = "http://127.0.0.1:11434";
const DEFAULT_OPENAI_LOCAL_URL = "http://127.0.0.1:1234/v1";

function trimTrailingSlash(url) {
  return String(url).replace(/\/+$/, "");
}

function normalizeMessages(messages) {
  return (messages ?? []).map((msg) => {
    if (typeof msg.content === "string") {
      return {
        role: msg.role,
        content: msg.content,
        ...(msg.tool_call_id ? { tool_call_id: msg.tool_call_id } : {}),
        ...(msg.tool_calls ? { tool_calls: msg.tool_calls } : {}),
      };
    }
    const text = Array.isArray(msg.parts)
      ? msg.parts
          .filter((p) => p && typeof p.text === "string")
          .map((p) => p.text)
          .join("\n")
      : "";
    return { role: msg.role, content: text };
  });
}

function toOpenAiTools(tools) {
  if (!Array.isArray(tools) || tools.length === 0) return undefined;
  return tools.map((t) => ({
    type: "function",
    function: {
      name: t.name,
      description: t.description ?? "",
      parameters: t.parameters ?? { type: "object", properties: {} },
    },
  }));
}

async function* readLines(body) {
  if (!body || typeof body.getReader !== "function") return;
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      const lines = buffer.split(/\r?\n/);
      buffer = lines.pop() ?? "";
      for (const line of lines) {
        yield line;
      }
    }
    buffer += decoder.decode();
    if (buffer.length > 0) {
      yield buffer;
    }
  } finally {
    reader.releaseLock();
  }
}

/** One piece of an answer. Servers also report in it what fails after the answer has begun. */
function parseChunk(text) {
  let chunk;
  try {
    chunk = JSON.parse(text);
  } catch {
    throw new KestrelError("EXECUTION_ERROR", `The model server sent no valid JSON: ${text.slice(0, 200)}`);
  }
  if (chunk?.error) {
    const { error } = chunk;
    const why = typeof error === "string" ? error : (error.message ?? JSON.stringify(error));
    throw new KestrelError("EXECUTION_ERROR", `The model server failed during the answer: ${why}`);
  }
  return chunk ?? {};
}

function cutOff() {
  return new KestrelError("EXECUTION_ERROR", "The connection to the model server ended before the answer was complete");
}

function normalizeToolCall(raw, index) {
  const fn = raw?.function ?? raw ?? {};
  let args = fn.arguments ?? raw?.arguments ?? {};
  if (typeof args === "string") {
    try {
      args = JSON.parse(args);
    } catch {
      args = { raw: args };
    }
  }
  return {
    id: raw?.id ?? `local_call_${index}`,
    name: fn.name ?? raw?.name ?? "",
    arguments: args,
  };
}

/** Collects the parts of tool calls that an OpenAI-style stream sends one after another. */
function addToolCallDeltas(partials, deltas) {
  for (const tc of deltas) {
    const idx = typeof tc.index === "number" ? tc.index : partials.size;
    const cur = partials.get(idx) ?? { id: `local_call_${idx}`, name: "", args: "" };
    if (tc.id) cur.id = tc.id;
    if (tc.function?.name) cur.name += tc.function.name;
    if (tc.function?.arguments) cur.args += tc.function.arguments;
    partials.set(idx, cur);
  }
}

function finishToolCalls(partials) {
  const inOrder = [...partials.entries()].sort((a, b) => a[0] - b[0]);
  return inOrder.map(([, { id, name, args }], index) =>
    normalizeToolCall({ id, function: { name, arguments: args || "{}" } }, index),
  );
}

/**
 * Create a privacy-first local model adapter supporting Ollama, local OpenAI-compatible
 * servers (LM Studio, llama.cpp, vLLM), and in-browser WebGPU engines (WebLLM).
 *
 * @param {object} options
 */
export function createLocalModelAdapter(options) {
  const provider = options?.provider ?? "ollama";
  const model = options?.model;
  if (!model && provider !== "webllm") {
    throw new KestrelError("VALIDATION_ERROR", "createLocalModelAdapter requires a `model` name");
  }
  const baseUrl = trimTrailingSlash(
    options?.baseUrl ??
      (provider === "ollama" ? DEFAULT_OLLAMA_URL : DEFAULT_OPENAI_LOCAL_URL),
  );
  const headers = { ...(options?.headers ?? {}) };
  const fetchImpl = options?.fetch ?? globalThis.fetch;
  const engine = options?.engine;

  if (provider === "webllm" && (!engine || typeof engine?.chat?.completions?.create !== "function")) {
    throw new KestrelError(
      "VALIDATION_ERROR",
      "webllm provider requires `engine` with `chat.completions.create(...)`",
    );
  }

  async function* streamOllama(messages, callOpts = {}) {
    if (typeof fetchImpl !== "function") {
      throw new KestrelError("EXECUTION_ERROR", "No fetch implementation available");
    }
    const res = await fetchImpl(`${baseUrl}/api/chat`, {
      method: "POST",
      headers: { "content-type": "application/json", ...headers },
      body: JSON.stringify({
        model: callOpts.model ?? model,
        messages: normalizeMessages(messages),
        tools: toOpenAiTools(callOpts.tools),
        stream: true,
        ...(callOpts.temperature !== undefined
          ? { options: { temperature: callOpts.temperature } }
          : {}),
      }),
      signal: callOpts.signal,
    });
    if (!res.ok) {
      const text = await res.text().catch(() => "");
      throw new KestrelError(
        "EXECUTION_ERROR",
        `Ollama request failed with HTTP ${res.status}${text ? `: ${text}` : ""}`,
      );
    }

    let fullText = "";
    let fullThinking = "";
    const toolCalls = [];
    let usage = { input_tokens: 0, output_tokens: 0 };
    let isComplete = false;

    for await (const line of readLines(res.body)) {
      const trimmed = line.trim();
      if (!trimmed) continue;
      const chunk = parseChunk(trimmed);
      const msg = chunk.message ?? {};
      if (typeof msg.thinking === "string" && msg.thinking.length > 0) {
        fullThinking += msg.thinking;
        yield { type: "thinking_delta", text: msg.thinking };
      }
      if (typeof msg.content === "string" && msg.content.length > 0) {
        fullText += msg.content;
        yield { type: "text_delta", text: msg.content };
      }
      if (Array.isArray(msg.tool_calls)) {
        for (const tc of msg.tool_calls) {
          const normalized = normalizeToolCall(tc, toolCalls.length);
          toolCalls.push(normalized);
          yield { type: "tool_call", call: normalized };
        }
      }
      if (chunk.done) {
        isComplete = true;
        usage = {
          input_tokens: Number(chunk.prompt_eval_count ?? 0),
          output_tokens: Number(chunk.eval_count ?? 0),
        };
      }
    }

    if (!isComplete) throw cutOff();
    yield {
      type: "done",
      content: fullText,
      thinking: fullThinking,
      toolCalls,
      usage,
    };
  }

  async function* streamOpenAiCompatible(messages, callOpts = {}) {
    if (typeof fetchImpl !== "function") {
      throw new KestrelError("EXECUTION_ERROR", "No fetch implementation available");
    }
    const res = await fetchImpl(`${baseUrl}/chat/completions`, {
      method: "POST",
      headers: { "content-type": "application/json", ...headers },
      body: JSON.stringify({
        model: callOpts.model ?? model,
        messages: normalizeMessages(messages),
        tools: toOpenAiTools(callOpts.tools),
        stream: true,
        ...(callOpts.temperature !== undefined ? { temperature: callOpts.temperature } : {}),
        ...(callOpts.maxTokens !== undefined ? { max_tokens: callOpts.maxTokens } : {}),
      }),
      signal: callOpts.signal,
    });
    if (!res.ok) {
      const text = await res.text().catch(() => "");
      throw new KestrelError(
        "EXECUTION_ERROR",
        `Local OpenAI-compatible request failed with HTTP ${res.status}${text ? `: ${text}` : ""}`,
      );
    }

    let fullText = "";
    let fullThinking = "";
    /** @type {Map<number, { id: string, name: string, args: string }>} */
    const partials = new Map();
    let usage = { input_tokens: 0, output_tokens: 0 };
    let isComplete = false;

    for await (const line of readLines(res.body)) {
      const trimmed = line.trim();
      if (!trimmed.startsWith("data:")) continue;
      const data = trimmed.slice(5).trim();
      if (data === "[DONE]") isComplete = true;
      if (!data || data === "[DONE]") continue;
      const chunk = parseChunk(data);
      // Some servers leave out `[DONE]`.
      if (chunk.choices?.[0]?.finish_reason) isComplete = true;
      if (chunk.usage) {
        usage = {
          input_tokens: Number(chunk.usage.prompt_tokens ?? 0),
          output_tokens: Number(chunk.usage.completion_tokens ?? 0),
        };
      }
      const delta = chunk.choices?.[0]?.delta;
      if (!delta) continue;
      if (typeof delta.reasoning_content === "string" && delta.reasoning_content.length > 0) {
        fullThinking += delta.reasoning_content;
        yield { type: "thinking_delta", text: delta.reasoning_content };
      }
      if (typeof delta.content === "string" && delta.content.length > 0) {
        fullText += delta.content;
        yield { type: "text_delta", text: delta.content };
      }
      if (Array.isArray(delta.tool_calls)) {
        addToolCallDeltas(partials, delta.tool_calls);
      }
    }

    if (!isComplete) throw cutOff();
    const toolCalls = finishToolCalls(partials);
    for (const call of toolCalls) yield { type: "tool_call", call };

    yield {
      type: "done",
      content: fullText,
      thinking: fullThinking,
      toolCalls,
      usage,
    };
  }

  async function* streamWebLlm(messages, callOpts = {}) {
    const response = await engine.chat.completions.create({
      model: callOpts.model ?? model,
      messages: normalizeMessages(messages),
      tools: toOpenAiTools(callOpts.tools),
      stream: Boolean(callOpts.stream ?? true),
      ...(callOpts.temperature !== undefined ? { temperature: callOpts.temperature } : {}),
      ...(callOpts.maxTokens !== undefined ? { max_tokens: callOpts.maxTokens } : {}),
    });

    let fullText = "";
    const toolCalls = [];
    let usage = { input_tokens: 0, output_tokens: 0 };

    if (response && typeof response[Symbol.asyncIterator] === "function") {
      const partials = new Map();
      for await (const chunk of response) {
        if (callOpts.signal?.aborted) {
          throw new KestrelError("ABORTED", "Local WebLLM stream was aborted");
        }
        const delta = chunk?.choices?.[0]?.delta;
        if (typeof delta?.content === "string" && delta.content.length > 0) {
          fullText += delta.content;
          yield { type: "text_delta", text: delta.content };
        }
        if (Array.isArray(delta?.tool_calls)) addToolCallDeltas(partials, delta.tool_calls);
        if (chunk?.usage) {
          usage = {
            input_tokens: Number(chunk.usage.prompt_tokens ?? 0),
            output_tokens: Number(chunk.usage.completion_tokens ?? 0),
          };
        }
      }
      for (const call of finishToolCalls(partials)) {
        toolCalls.push(call);
        yield { type: "tool_call", call };
      }
    } else {
      const msg = response?.choices?.[0]?.message ?? {};
      if (typeof msg.content === "string" && msg.content.length > 0) {
        fullText = msg.content;
        yield { type: "text_delta", text: msg.content };
      }
      if (Array.isArray(msg.tool_calls)) {
        for (const tc of msg.tool_calls) {
          const normalized = normalizeToolCall(tc, toolCalls.length);
          toolCalls.push(normalized);
          yield { type: "tool_call", call: normalized };
        }
      }
      if (response?.usage) {
        usage = {
          input_tokens: Number(response.usage.prompt_tokens ?? 0),
          output_tokens: Number(response.usage.completion_tokens ?? 0),
        };
      }
    }

    yield {
      type: "done",
      content: fullText,
      thinking: "",
      toolCalls,
      usage,
    };
  }

  async function* stream(messages, callOpts = {}) {
    if (provider === "ollama") {
      yield* streamOllama(messages, callOpts);
      return;
    }
    if (provider === "openai-compatible") {
      yield* streamOpenAiCompatible(messages, callOpts);
      return;
    }
    if (provider === "webllm") {
      yield* streamWebLlm(messages, callOpts);
      return;
    }
    throw new KestrelError("VALIDATION_ERROR", `Unsupported local provider: ${provider}`);
  }

  async function chat(messages, callOpts = {}) {
    let result = {
      content: "",
      thinking: "",
      toolCalls: [],
      usage: { input_tokens: 0, output_tokens: 0 },
    };
    for await (const event of stream(messages, callOpts)) {
      if (event.type === "done") {
        result = {
          content: event.content,
          thinking: event.thinking,
          toolCalls: event.toolCalls,
          usage: event.usage,
        };
      }
    }
    return result;
  }

  return {
    provider,
    model,
    baseUrl: provider === "webllm" ? "webllm://in-browser" : baseUrl,
    chat,
    stream,
  };
}

// ---- Local OPFS & In-Memory Virtual Workspace Storage ----

export function normalizeSafePath(rawPath) {
  if (typeof rawPath !== "string" || rawPath.trim().length === 0) {
    throw new KestrelError("VALIDATION_ERROR", "Path must be a non-empty string");
  }
  if (rawPath.includes("\0")) {
    throw new KestrelError("VALIDATION_ERROR", "Path must not contain null bytes");
  }
  const normalized = rawPath.replace(/\\/g, "/").replace(/^\/+/, "");
  const segments = normalized.split("/").filter((s) => s.length > 0 && s !== ".");
  if (segments.length === 0) {
    throw new KestrelError("VALIDATION_ERROR", "Path must refer to a file");
  }
  for (const seg of segments) {
    if (seg === "..") {
      throw new KestrelError("POLICY_DENIED", `Path '${rawPath}' escapes the local workspace`);
    }
  }
  return segments.join("/");
}

class MemoryWorkspaceStorage {
  constructor(initialFiles = {}) {
    /** @type {Map<string, Uint8Array>} */
    this._files = new Map();
    this._encoder = new TextEncoder();
    this._decoder = new TextDecoder();
    if (initialFiles instanceof Map) {
      for (const [k, v] of initialFiles.entries()) {
        this._setSync(k, v);
      }
    } else if (initialFiles && typeof initialFiles === "object") {
      for (const [k, v] of Object.entries(initialFiles)) {
        this._setSync(k, v);
      }
    }
  }

  _setSync(rawPath, data) {
    const key = normalizeSafePath(rawPath);
    const bytes =
      data instanceof Uint8Array
        ? new Uint8Array(data)
        : this._encoder.encode(String(data ?? ""));
    this._files.set(key, bytes);
  }

  async readBytes(rawPath) {
    const key = normalizeSafePath(rawPath);
    const bytes = this._files.get(key);
    if (!bytes) {
      throw new KestrelError("EXECUTION_ERROR", `File not found: ${key}`);
    }
    return new Uint8Array(bytes);
  }

  async readText(rawPath) {
    const bytes = await this.readBytes(rawPath);
    return this._decoder.decode(bytes);
  }

  async writeFile(rawPath, content) {
    this._setSync(rawPath, content);
  }

  async deleteFile(rawPath) {
    const key = normalizeSafePath(rawPath);
    if (!this._files.has(key)) {
      throw new KestrelError("EXECUTION_ERROR", `File not found: ${key}`);
    }
    this._files.delete(key);
  }

  async listFiles(prefix = "") {
    const cleanPrefix = prefix ? prefix.replace(/\\/g, "/").replace(/^\/+/, "") : "";
    const names = [];
    for (const key of this._files.keys()) {
      if (!cleanPrefix || key.startsWith(cleanPrefix)) {
        names.push(key);
      }
    }
    return names.sort();
  }
}

class OpfsWorkspaceStorage {
  constructor(rootDir) {
    this._root = rootDir;
    this._encoder = new TextEncoder();
    this._decoder = new TextDecoder();
  }

  async _resolveFile(rawPath, create) {
    const key = normalizeSafePath(rawPath);
    const parts = key.split("/");
    const fileName = parts.pop();
    let dir = this._root;
    for (const part of parts) {
      dir = await dir.getDirectoryHandle(part, { create });
    }
    const handle = await dir.getFileHandle(fileName, { create });
    return { dir, fileName, handle, key };
  }

  async readBytes(rawPath) {
    const { handle } = await this._resolveFile(rawPath, false);
    const file = await handle.getFile();
    return new Uint8Array(await file.arrayBuffer());
  }

  async readText(rawPath) {
    const bytes = await this.readBytes(rawPath);
    return this._decoder.decode(bytes);
  }

  async writeFile(rawPath, content) {
    const { handle } = await this._resolveFile(rawPath, true);
    const writable = await handle.createWritable();
    try {
      const data =
        content instanceof Uint8Array
          ? content
          : this._encoder.encode(String(content ?? ""));
      await writable.write(data);
    } finally {
      await writable.close();
    }
  }

  async deleteFile(rawPath) {
    const key = normalizeSafePath(rawPath);
    const parts = key.split("/");
    const fileName = parts.pop();
    let dir = this._root;
    for (const part of parts) {
      dir = await dir.getDirectoryHandle(part, { create: false });
    }
    await dir.removeEntry(fileName);
  }

  async listFiles(prefix = "") {
    const cleanPrefix = prefix ? prefix.replace(/\\/g, "/").replace(/^\/+/, "") : "";
    const out = [];
    async function walk(dir, base) {
      for await (const [name, handle] of dir.entries()) {
        const rel = base ? `${base}/${name}` : name;
        if (handle.kind === "directory") {
          await walk(handle, rel);
        } else if (!cleanPrefix || rel.startsWith(cleanPrefix)) {
          out.push(rel);
        }
      }
    }
    await walk(this._root, "");
    return out.sort();
  }
}

/**
 * Create an OPFS-backed or in-memory local workspace storage adapter.
 *
 * @param {object} [options]
 */
export async function createLocalWorkspaceStorage(options = {}) {
  if (options.directoryHandle) {
    return new OpfsWorkspaceStorage(options.directoryHandle);
  }
  if (
    options.useOpfs &&
    typeof navigator !== "undefined" &&
    typeof navigator?.storage?.getDirectory === "function"
  ) {
    const root = await navigator.storage.getDirectory();
    const target = options.opfsSubdir
      ? await root.getDirectoryHandle(options.opfsSubdir, { create: true })
      : root;
    return new OpfsWorkspaceStorage(target);
  }
  return new MemoryWorkspaceStorage(options.initialFiles);
}

/**
 * Build a privacy-first local workspace tool pack (`read_file`, `write_file`, `edit_file`,
 * `list_files`, `search_files`, `delete_file`) with automatic PDF & Jupyter notebook
 * parsing when `kestrel` is provided.
 *
 * @param {object} storage
 * @param {object} [options]
 */
export function createLocalWorkspaceTools(storage, options = {}) {
  const prefix = options.prefix ?? "";
  const readOnly = Boolean(options.readOnly);
  const kestrel = options.kestrel;

  const tools = [
    {
      name: `${prefix}read_file`,
      kind: "read",
      description:
        "Read a local workspace file (automatically extracts text from .pdf and .ipynb files)",
      parameters: {
        type: "object",
        properties: { path: { type: "string", description: "Relative file path" } },
        required: ["path"],
      },
      handler: async ({ path }) => {
        const clean = normalizeSafePath(String(path ?? ""));
        const lower = clean.toLowerCase();
        if (kestrel && lower.endsWith(".pdf")) {
          const bytes = await storage.readBytes(clean);
          const shown = kestrel.readPdf(bytes);
          return shown.text;
        }
        if (kestrel && lower.endsWith(".ipynb")) {
          const raw = await storage.readText(clean);
          const shown = kestrel.readNotebook(raw);
          return shown.text;
        }
        return await storage.readText(clean);
      },
    },
    {
      name: `${prefix}list_files`,
      kind: "read",
      description: "List relative file paths inside the local workspace",
      parameters: {
        type: "object",
        properties: { prefix: { type: "string", description: "Optional path prefix filter" } },
      },
      handler: async ({ prefix: pathPrefix } = {}) => {
        const files = await storage.listFiles(pathPrefix ? String(pathPrefix) : "");
        return files.join("\n");
      },
    },
    {
      name: `${prefix}search_files`,
      kind: "read",
      description: "Search lines across local workspace files (case-insensitive substring match)",
      parameters: {
        type: "object",
        properties: {
          query: { type: "string", description: "Text to search for" },
          maxResults: { type: "number", description: "Maximum matching lines (default: 50)" },
        },
        required: ["query"],
      },
      handler: async ({ query, maxResults }) => {
        const needle = String(query ?? "").toLowerCase();
        if (!needle) return "";
        const limit = typeof maxResults === "number" ? Math.max(1, maxResults) : 50;
        const files = await storage.listFiles();
        const hits = [];
        for (const file of files) {
          if (file.toLowerCase().endsWith(".pdf")) continue;
          const text = await storage.readText(file);
          const lines = text.split(/\r?\n/);
          for (let i = 0; i < lines.length; i++) {
            if (lines[i].toLowerCase().includes(needle)) {
              hits.push(`${file}:${i + 1}: ${lines[i]}`);
              if (hits.length >= limit) return hits.join("\n");
            }
          }
        }
        return hits.join("\n");
      },
    },
  ];

  if (!readOnly) {
    tools.push(
      {
        name: `${prefix}write_file`,
        kind: "edit",
        description: "Write or overwrite a text file in the local workspace",
        parameters: {
          type: "object",
          properties: {
            path: { type: "string" },
            content: { type: "string" },
          },
          required: ["path", "content"],
        },
        handler: async ({ path, content }) => {
          const clean = normalizeSafePath(String(path ?? ""));
          await storage.writeFile(clean, String(content ?? ""));
          return `Wrote ${clean}`;
        },
      },
      {
        name: `${prefix}edit_file`,
        kind: "edit",
        description: "Replace the first occurrence of `find` with `replace` in a local file",
        parameters: {
          type: "object",
          properties: {
            path: { type: "string" },
            find: { type: "string" },
            replace: { type: "string" },
          },
          required: ["path", "find", "replace"],
        },
        handler: async ({ path, find, replace }) => {
          const clean = normalizeSafePath(String(path ?? ""));
          const needle = String(find ?? "");
          const text = await storage.readText(clean);
          const idx = text.indexOf(needle);
          if (idx === -1) {
            return { isError: true, content: `Text to replace not found in ${clean}` };
          }
          const updated = text.slice(0, idx) + String(replace ?? "") + text.slice(idx + needle.length);
          await storage.writeFile(clean, updated);
          return `Edited ${clean}`;
        },
      },
      {
        name: `${prefix}delete_file`,
        kind: "edit",
        description: "Delete a file from the local workspace",
        parameters: {
          type: "object",
          properties: { path: { type: "string" } },
          required: ["path"],
        },
        handler: async ({ path }) => {
          const clean = normalizeSafePath(String(path ?? ""));
          await storage.deleteFile(clean);
          return `Deleted ${clean}`;
        },
      },
    );
  }

  return tools;
}

/**
 * Create local OPFS/memory workspace storage and register its tools directly on `kestrel`.
 *
 * @param {import("./index.js").Kestrel} kestrel
 * @param {object} [options]
 */
export async function registerLocalWorkspaceTools(kestrel, options = {}) {
  const storage = options.storage ?? (await createLocalWorkspaceStorage(options));
  const tools = createLocalWorkspaceTools(storage, {
    prefix: options.prefix,
    readOnly: options.readOnly,
    kestrel,
  });
  for (const tool of tools) {
    kestrel.addTool(tool, tool.handler);
  }
  return {
    storage,
    tools,
    unregister() {
      if (kestrel.disposed) return;
      for (const tool of tools) {
        kestrel.removeTool(tool.name);
      }
    },
  };
}
