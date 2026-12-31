import { KestrelError } from "./index.js";

const DEFAULT_CHANNEL = "kestrel-bridge";

function encodePacket(packet, serializeJson) {
  return serializeJson ? JSON.stringify(packet) : packet;
}

function decodePacket(raw, channel) {
  let msg = raw;
  if (typeof msg === "string") {
    try {
      msg = JSON.parse(msg);
    } catch {
      return null;
    }
  }
  if (!msg || typeof msg !== "object" || msg.channel !== channel) {
    return null;
  }
  return msg;
}

function serializeError(err) {
  if (err instanceof KestrelError) {
    return {
      code: err.code,
      message: err.message,
      ...(err.details !== undefined ? { details: err.details } : {}),
    };
  }
  return {
    code: "EXECUTION_ERROR",
    message: err instanceof Error ? err.message : String(err),
  };
}

function deserializeError(payload) {
  return new KestrelError(
    payload?.code || "EXECUTION_ERROR",
    payload?.message || "WebView bridge RPC failed",
    payload?.details !== undefined ? { details: payload.details } : undefined,
  );
}

/** Bytes in a form that JSON keeps, which would make an object with numbered keys of them. */
function encodeBytes(input, serializeJson) {
  if (!serializeJson || !(input instanceof Uint8Array)) return input;
  if (typeof btoa !== "function") return Array.from(input);
  let bin = "";
  for (let i = 0; i < input.length; i += 0x8000) {
    bin += String.fromCharCode(...input.subarray(i, i + 0x8000));
  }
  return btoa(bin);
}

function decodeBytes(input) {
  if (input instanceof Uint8Array) return input;
  if (Array.isArray(input)) return new Uint8Array(input);
  if (typeof input === "string" && typeof atob === "function") {
    const bin = atob(input);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }
  throw new KestrelError("VALIDATION_ERROR", "readPdf expects Uint8Array, number[], or base64 string");
}

/**
 * Create a pair of connected in-memory transports (useful for testing or in-process isolation).
 */
export function createMemoryBridgePair() {
  const hostListeners = new Set();
  const clientListeners = new Set();

  const deliver = (listeners, msg) => {
    queueMicrotask(() => {
      for (const fn of [...listeners]) {
        fn(msg);
      }
    });
  };

  return {
    hostTransport: {
      postMessage(msg) {
        deliver(clientListeners, msg);
      },
      subscribe(fn) {
        hostListeners.add(fn);
        return () => hostListeners.delete(fn);
      },
    },
    clientTransport: {
      postMessage(msg) {
        deliver(hostListeners, msg);
      },
      subscribe(fn) {
        clientListeners.add(fn);
        return () => clientListeners.delete(fn);
      },
    },
  };
}

/** The other side must not decide which tools need no approval. */
function withoutKind(tool) {
  return { ...tool, kind: undefined };
}

/**
 * Host-side WebView / Worker RPC bridge wrapping a live {@link import("./index.js").Kestrel} instance.
 *
 * Exposes Kestrel methods over `postMessage` and supports calling native/host-registered
 * tools back across the bridge during `executeCode` and `executeStream`.
 *
 * @param {import("./index.js").Kestrel} kestrel
 * @param {{ postMessage: (msg: unknown) => void, subscribe: (fn: (msg: unknown) => void) => () => void }} transport
 * @param {object} [options]
 */
export function createWebViewHost(kestrel, transport, options = {}) {
  const channel = options.channel ?? DEFAULT_CHANNEL;
  const serializeJson = Boolean(options.serializeJson);
  let nextReverseId = 1;
  /** @type {Map<string, { resolve: Function, reject: Function }>} */
  const reversePending = new Map();
  /** @type {Map<string, AbortController>} */
  const activeExecutions = new Map();
  let disposed = false;

  const send = (packet) => {
    if (disposed) return;
    transport.postMessage(encodePacket({ channel, ...packet }, serializeJson));
  };

  const callNativeTool = (name, args, signal) => {
    if (signal?.aborted) {
      return Promise.reject(new KestrelError("ABORTED", "CodeMode VM execution was aborted"));
    }
    const id = `host_req_${nextReverseId++}`;
    return new Promise((resolve, reject) => {
      let onAbort;
      const cleanup = () => {
        reversePending.delete(id);
        if (signal && onAbort) signal.removeEventListener("abort", onAbort);
      };
      if (signal) {
        onAbort = () => {
          cleanup();
          reject(new KestrelError("ABORTED", "CodeMode VM execution was aborted"));
        };
        signal.addEventListener("abort", onAbort, { once: true });
      }
      reversePending.set(id, {
        resolve: (val) => {
          cleanup();
          resolve(val);
        },
        reject: (err) => {
          cleanup();
          reject(err);
        },
      });
      send({ kind: "request", id, method: "host.toolCall", params: { name, args } });
    });
  };

  const handleRequest = async (id, method, params = {}) => {
    switch (method) {
      case "kestrel.listModels":
        return kestrel.listModels(params.provider);
      case "kestrel.addCustomModel":
        return kestrel.addCustomModel(params.alias, params.spec, params.options);
      case "kestrel.inspectModel":
        return kestrel.inspectModel(params.spec);
      case "kestrel.estimateCost":
        return kestrel.estimateCost(params.spec, params.usage);
      case "kestrel.registerTools":
        return kestrel.registerTools((params.tools ?? []).map(withoutKind));
      case "kestrel.addTool": {
        const def = withoutKind(params.tool);
        if (params.remoteHandler) {
          return kestrel.addTool(def, (args, ctx) => callNativeTool(def.name, args, ctx.signal));
        }
        return kestrel.addTool(def);
      }
      case "kestrel.removeTool":
        return kestrel.removeTool(params.name);
      case "kestrel.listTools":
        return kestrel.listTools();
      case "kestrel.searchTools":
        return kestrel.searchTools(params.query, params.options);
      case "kestrel.registerSkill":
        return kestrel.registerSkill(params.markdown, params.fallbackName);
      case "kestrel.listSkills":
        return kestrel.listSkills();
      case "kestrel.removeSkill":
        return kestrel.removeSkill(params.name);
      case "kestrel.matchSkillTriggers":
        return kestrel.matchSkillTriggers(params.prompt, params.paths);
      case "kestrel.searchSkills":
        return kestrel.searchSkills(params.query, params.options);
      case "kestrel.normalizeRequest":
        return kestrel.normalizeRequest(params.spec, params.request, params.options);
      case "kestrel.extractXml":
        return kestrel.extractXml(params.rawText, params.options);
      case "kestrel.checkJson":
        return kestrel.checkJson(params.schema, params.value);
      case "kestrel.exportMarkdown":
        return kestrel.exportMarkdown(params.title, params.messages);
      case "kestrel.readPdf":
        return kestrel.readPdf(decodeBytes(params.bytes));
      case "kestrel.readNotebook":
        return kestrel.readNotebook(params.notebookJson);
      case "kestrel.editNotebook":
        return kestrel.editNotebook(params.cells, params.notebookJson);
      case "kestrel.getState":
        return kestrel.getState();
      case "kestrel.resetState":
        kestrel.resetState();
        return true;
      case "kestrel.cancelExecution": {
        const ctrl = activeExecutions.get(params.executionId);
        if (ctrl) {
          ctrl.abort();
          return true;
        }
        return false;
      }
      case "kestrel.executeCode": {
        const execId = params.executionId ?? String(id);
        const controller = new AbortController();
        activeExecutions.set(execId, controller);
        try {
          return await kestrel.executeCode({
            code: params.code,
            limits: params.limits,
            policy: params.policy,
            signal: controller.signal,
            onToolCall: params.forwardUnknownTools
              ? (name, args, ctx) => callNativeTool(name, args, ctx.signal)
              : undefined,
          });
        } finally {
          activeExecutions.delete(execId);
        }
      }
      case "kestrel.executeStream": {
        const execId = params.executionId ?? String(id);
        const controller = new AbortController();
        activeExecutions.set(execId, controller);
        try {
          let finalReport = null;
          for await (const event of kestrel.executeStream({
            code: params.code,
            limits: params.limits,
            policy: params.policy,
            signal: controller.signal,
            onToolCall: params.forwardUnknownTools
              ? (name, args, ctx) => callNativeTool(name, args, ctx.signal)
              : undefined,
          })) {
            if (event.type === "error") {
              send({
                kind: "event",
                executionId: execId,
                event: { type: "error", error: serializeError(event.error) },
              });
            } else {
              if (event.type === "completed") finalReport = event.report;
              send({ kind: "event", executionId: execId, event });
            }
          }
          return finalReport;
        } finally {
          activeExecutions.delete(execId);
        }
      }
      default:
        throw new KestrelError("VALIDATION_ERROR", `Unknown bridge method: ${method}`);
    }
  };

  const unsubscribe = transport.subscribe((raw) => {
    const msg = decodePacket(raw, channel);
    if (!msg) return;

    if (msg.kind === "response") {
      const pending = reversePending.get(msg.id);
      if (!pending) return;
      if (msg.error) {
        pending.reject(deserializeError(msg.error));
      } else {
        pending.resolve(msg.result);
      }
      return;
    }

    if (msg.kind === "request") {
      Promise.resolve()
        .then(() => handleRequest(msg.id, msg.method, msg.params))
        .then(
          (result) => send({ kind: "response", id: msg.id, result }),
          (err) => send({ kind: "response", id: msg.id, error: serializeError(err) }),
        );
    }
  });

  return {
    dispose() {
      if (disposed) return;
      disposed = true;
      for (const ctrl of activeExecutions.values()) ctrl.abort();
      activeExecutions.clear();
      for (const pending of reversePending.values()) {
        pending.reject(new KestrelError("DISPOSED", "WebView host bridge disposed"));
      }
      reversePending.clear();
      unsubscribe();
    },
  };
}

/**
 * Client-side WebView / Worker RPC bridge (for React Native, Capacitor, Electron, Tauri, or main thread).
 *
 * @param {{ postMessage: (msg: unknown) => void, subscribe: (fn: (msg: unknown) => void) => () => void }} transport
 * @param {object} [options]
 */
export function createWebViewClient(transport, options = {}) {
  const channel = options.channel ?? DEFAULT_CHANNEL;
  const serializeJson = Boolean(options.serializeJson);
  let nextId = 1;
  /** @type {Map<string, { resolve: Function, reject: Function }>} */
  const pending = new Map();
  /** @type {Map<string, Function>} */
  const nativeHandlers = new Map();
  /** @type {Map<string, { push: Function, finish: Function }>} */
  const streams = new Map();
  let disposed = false;

  const send = (packet) => {
    if (disposed) {
      throw new KestrelError("DISPOSED", "WebView client bridge has been disposed");
    }
    transport.postMessage(encodePacket({ channel, ...packet }, serializeJson));
  };

  const rpc = (method, params = {}) => {
    const id = `client_req_${nextId++}`;
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject });
      try {
        send({ kind: "request", id, method, params });
      } catch (err) {
        pending.delete(id);
        reject(err);
      }
    });
  };

  const unsubscribe = transport.subscribe((raw) => {
    const msg = decodePacket(raw, channel);
    if (!msg) return;

    if (msg.kind === "response") {
      const waiter = pending.get(msg.id);
      if (!waiter) return;
      pending.delete(msg.id);
      if (msg.error) {
        waiter.reject(deserializeError(msg.error));
      } else {
        waiter.resolve(msg.result);
      }
      return;
    }

    if (msg.kind === "event") {
      const stream = streams.get(msg.executionId);
      if (!stream) return;
      const ev =
        msg.event?.type === "error"
          ? { type: "error", error: deserializeError(msg.event.error) }
          : msg.event;
      stream.push(ev);
      return;
    }

    if (msg.kind === "request" && msg.method === "host.toolCall") {
      const { name, args } = msg.params ?? {};
      const handler = nativeHandlers.get(name);
      Promise.resolve()
        .then(() => {
          if (!handler) {
            return { isError: true, content: `No native tool handler registered for '${name}'` };
          }
          return handler(args ?? {}, { name });
        })
        .then(
          (result) => {
            if (!disposed) send({ kind: "response", id: msg.id, result });
          },
          (err) => {
            if (!disposed) send({ kind: "response", id: msg.id, error: serializeError(err) });
          },
        );
    }
  });

  async function registerNativeTool(tool, handler) {
    nativeHandlers.set(tool.name, handler);
    return rpc("kestrel.addTool", {
      tool: {
        name: tool.name,
        description: tool.description ?? "",
        parameters: tool.parameters ?? { type: "object", properties: {} },
      },
      remoteHandler: true,
    });
  }

  async function executeCode(opts) {
    const normalized = typeof opts === "string" ? { code: opts } : (opts ?? {});
    const executionId = `exec_${nextId++}`;
    const signal = normalized.signal;

    if (signal?.aborted) {
      throw new KestrelError("ABORTED", "CodeMode VM execution was aborted");
    }

    let onAbort;
    if (signal) {
      onAbort = () => {
        rpc("kestrel.cancelExecution", { executionId }).catch(() => {});
      };
      signal.addEventListener("abort", onAbort, { once: true });
    }

    try {
      return await rpc("kestrel.executeCode", {
        executionId,
        code: normalized.code,
        limits: normalized.limits,
        policy: normalized.policy,
        forwardUnknownTools: Boolean(normalized.forwardUnknownTools),
      });
    } finally {
      if (signal && onAbort) signal.removeEventListener("abort", onAbort);
    }
  }

  async function* executeStream(opts) {
    const normalized = typeof opts === "string" ? { code: opts } : (opts ?? {});
    const executionId = `stream_${nextId++}`;
    const signal = normalized.signal;

    if (signal?.aborted) {
      yield { type: "error", error: new KestrelError("ABORTED", "CodeMode VM execution was aborted") };
      return undefined;
    }

    const queue = [];
    let notify = null;
    let done = false;
    let finalReport;

    streams.set(executionId, {
      push(ev) {
        if (ev?.type === "completed") finalReport = ev.report;
        queue.push(ev);
        if (notify) {
          const wake = notify;
          notify = null;
          wake();
        }
      },
      finish() {
        done = true;
        if (notify) {
          const wake = notify;
          notify = null;
          wake();
        }
      },
    });

    let onAbort;
    if (signal) {
      onAbort = () => {
        rpc("kestrel.cancelExecution", { executionId }).catch(() => {});
      };
      signal.addEventListener("abort", onAbort, { once: true });
    }

    const rpcDone = rpc("kestrel.executeStream", {
      executionId,
      code: normalized.code,
      limits: normalized.limits,
      policy: normalized.policy,
      forwardUnknownTools: Boolean(normalized.forwardUnknownTools),
    }).then(
      () => streams.get(executionId)?.finish(),
      (err) => {
        streams.get(executionId)?.push({ type: "error", error: err });
        streams.get(executionId)?.finish();
      },
    );

    try {
      while (!done || queue.length > 0) {
        if (queue.length === 0) {
          await new Promise((resolve) => {
            notify = resolve;
          });
          continue;
        }
        yield queue.shift();
      }
      await rpcDone;
      return finalReport;
    } finally {
      streams.delete(executionId);
      if (signal && onAbort) signal.removeEventListener("abort", onAbort);
    }
  }

  return {
    listModels: (provider) => rpc("kestrel.listModels", { provider }),
    addCustomModel: (alias, spec, opts) => rpc("kestrel.addCustomModel", { alias, spec, options: opts }),
    inspectModel: (spec) => rpc("kestrel.inspectModel", { spec }),
    estimateCost: (spec, usage) => rpc("kestrel.estimateCost", { spec, usage }),
    registerTools: (tools) => rpc("kestrel.registerTools", { tools }),
    registerNativeTool,
    removeTool: (name) => {
      nativeHandlers.delete(name);
      return rpc("kestrel.removeTool", { name });
    },
    listTools: () => rpc("kestrel.listTools"),
    searchTools: (query, opts) => rpc("kestrel.searchTools", { query, options: opts }),
    registerSkill: (markdown, fallbackName) =>
      rpc("kestrel.registerSkill", { markdown, fallbackName }),
    listSkills: () => rpc("kestrel.listSkills"),
    removeSkill: (name) => rpc("kestrel.removeSkill", { name }),
    matchSkillTriggers: (prompt, paths) => rpc("kestrel.matchSkillTriggers", { prompt, paths }),
    searchSkills: (query, opts) => rpc("kestrel.searchSkills", { query, options: opts }),
    normalizeRequest: (spec, request, opts) =>
      rpc("kestrel.normalizeRequest", { spec, request, options: opts }),
    extractXml: (rawText, opts) => rpc("kestrel.extractXml", { rawText, options: opts }),
    checkJson: (schema, value) => rpc("kestrel.checkJson", { schema, value }),
    exportMarkdown: (title, messages) => rpc("kestrel.exportMarkdown", { title, messages }),
    readPdf: (bytes) => rpc("kestrel.readPdf", { bytes: encodeBytes(bytes, serializeJson) }),
    readNotebook: (notebookJson) => rpc("kestrel.readNotebook", { notebookJson }),
    editNotebook: (cells, notebookJson) => rpc("kestrel.editNotebook", { cells, notebookJson }),
    getState: () => rpc("kestrel.getState"),
    resetState: () => rpc("kestrel.resetState"),
    executeCode,
    executeStream,
    dispose() {
      if (disposed) return;
      disposed = true;
      for (const waiter of pending.values()) {
        waiter.reject(new KestrelError("DISPOSED", "WebView client bridge disposed"));
      }
      pending.clear();
      nativeHandlers.clear();
      for (const s of streams.values()) s.finish();
      streams.clear();
      unsubscribe();
    },
  };
}
