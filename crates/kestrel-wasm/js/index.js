import init, { initSync, WasmHarness } from "./kestrel_wasm.js";

export { default, initSync, WasmHarness } from "./kestrel_wasm.js";

const SUSPEND_SENTINEL = "\0KESTREL_SUSPEND\0";
const DEFAULT_TIMEOUT_MS = 30_000;
const DEFAULT_MAX_TOOL_CALLS = 64;

let wasmInitialized = false;
let wasmInitPromise = null;

/**
 * Structured error thrown by {@link Kestrel} and emitted in {@link Kestrel.executeStream}.
 */
export class KestrelError extends Error {
  /**
   * @param {string} code
   * @param {string} message
   * @param {{ cause?: unknown, details?: unknown }} [options]
   */
  constructor(code, message, options = {}) {
    super(message, options.cause !== undefined ? { cause: options.cause } : undefined);
    this.name = "KestrelError";
    this.code = code;
    if (options.details !== undefined) {
      this.details = options.details;
    }
  }
}

function isBinaryWasmSource(value) {
  if (typeof WebAssembly !== "undefined" && value instanceof WebAssembly.Module) {
    return true;
  }
  return value instanceof ArrayBuffer || ArrayBuffer.isView(value);
}

function wrapWasmError(code, err) {
  if (err instanceof KestrelError) return err;
  const message =
    typeof err === "string"
      ? err
      : err instanceof Error
        ? err.message
        : String(err);
  return new KestrelError(code, message, { cause: err });
}

function parseJson(raw, fallback) {
  try {
    return JSON.parse(raw);
  } catch (err) {
    if (fallback !== undefined) return fallback;
    throw new KestrelError("EXECUTION_ERROR", `Failed to parse WASM JSON payload: ${err}`, {
      cause: err,
    });
  }
}

function canonicalJson(value) {
  if (value === null || typeof value !== "object") {
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) {
    return `[${value.map(canonicalJson).join(",")}]`;
  }
  const keys = Object.keys(value).sort();
  return `{${keys.map((k) => `${JSON.stringify(k)}:${canonicalJson(value[k])}`).join(",")}}`;
}

function normalizeToolOutput(value) {
  if (value === null || value === undefined) {
    return { is_error: false, content: "" };
  }
  if (typeof value === "string") {
    return { is_error: false, content: value };
  }
  if (typeof value === "object" && !Array.isArray(value)) {
    const hasContent = typeof value.content === "string";
    const hasErrFlag =
      typeof value.isError === "boolean" || typeof value.is_error === "boolean";
    if (hasContent && (hasErrFlag || Object.keys(value).length === 1)) {
      return {
        is_error: Boolean(value.isError ?? value.is_error ?? false),
        content: value.content,
      };
    }
  }
  try {
    return { is_error: false, content: JSON.stringify(value) };
  } catch {
    return { is_error: false, content: String(value) };
  }
}

function mergeLimits(base = {}, override = {}) {
  return {
    maxSteps: override.maxSteps ?? base.maxSteps,
    maxToolCalls: override.maxToolCalls ?? base.maxToolCalls,
    maxOutputBytes: override.maxOutputBytes ?? base.maxOutputBytes,
    timeoutMs: override.timeoutMs ?? base.timeoutMs,
    maxStateBytes: override.maxStateBytes ?? base.maxStateBytes,
  };
}

/** The permission modes, the strictest first, with the names that the Kestrel apps show. */
export const PERMISSION_MODES = Object.freeze([
  Object.freeze({ value: "read-only", label: "Read only" }),
  Object.freeze({ value: "interactive", label: "Manual" }),
  Object.freeze({ value: "accept-edits", label: "Accept edits" }),
  Object.freeze({ value: "workspace-write", label: "Auto" }),
]);

/** A mode by its value, or `auto` and `manual`. One that is not known must not allow anything. */
function modeOf(mode) {
  if (mode === undefined || mode === null) return undefined;
  const value = { auto: "workspace-write", manual: "interactive" }[mode] ?? mode;
  if (!PERMISSION_MODES.some((known) => known.value === value)) {
    throw new KestrelError("VALIDATION_ERROR", `Unknown permission mode '${String(mode)}'`);
  }
  return value;
}

function stricterMode(a, b) {
  const [first, second] = [modeOf(a), modeOf(b)];
  if (!first || !second) return first ?? second;
  return PERMISSION_MODES.find(({ value }) => value === first || value === second).value;
}

/** Asks both hooks, if there are two. */
function bothAllow(first, second) {
  if (!first || !second || first === second) return second ?? first;
  return async (name, args) =>
    Boolean(await first(name, args)) && Boolean(await second(name, args));
}

function mergePolicies(base = {}, override = {}) {
  let allowTools;
  if (Array.isArray(base.allowTools) && Array.isArray(override.allowTools)) {
    const allowed = new Set(override.allowTools);
    allowTools = base.allowTools.filter((name) => allowed.has(name));
  } else if (Array.isArray(base.allowTools)) {
    allowTools = [...base.allowTools];
  } else if (Array.isArray(override.allowTools)) {
    allowTools = [...override.allowTools];
  }

  const denySet = new Set([
    ...(Array.isArray(base.denyTools) ? base.denyTools : []),
    ...(Array.isArray(override.denyTools) ? override.denyTools : []),
  ]);
  const denyTools = denySet.size > 0 ? [...denySet] : undefined;

  return {
    allowTools,
    denyTools,
    mode: stricterMode(base.mode, override.mode),
    beforeToolCall: bothAllow(base.beforeToolCall, override.beforeToolCall),
    approve: bothAllow(base.approve, override.approve),
  };
}

/** Whether a mode lets a tool of this kind run, denies it, or leaves it to `approve`. */
function verdict(mode, kind) {
  if (!mode || mode === "workspace-write" || kind === "read") return "allow";
  if (mode === "read-only") return "deny";
  return mode === "accept-edits" && kind === "edit" ? "allow" : "ask";
}

/**
 * Throws `POLICY_DENIED` unless `policy` lets `name` run, a tool of this `kind`. `runHook` awaits
 * `beforeToolCall` and `approve`.
 */
async function assertToolPolicy(policy, name, args, kind, runHook = (call) => call()) {
  if (policy.denyTools?.includes(name)) {
    throw new KestrelError("POLICY_DENIED", `Tool '${name}' is denied by policy`, {
      details: { tool: name, reason: "denyTools" },
    });
  }
  if (policy.allowTools && !policy.allowTools.includes(name)) {
    throw new KestrelError("POLICY_DENIED", `Tool '${name}' is not in allowTools`, {
      details: { tool: name, reason: "allowTools" },
    });
  }
  const answer = verdict(policy.mode, kind);
  if (answer === "deny" || (answer === "ask" && !policy.approve)) {
    const why = answer === "deny" ? "" : " without approval, and there is no `approve` to ask";
    throw new KestrelError("POLICY_DENIED", `Tool '${name}' cannot run in ${policy.mode} mode${why}`, {
      details: { tool: name, reason: "mode" },
    });
  }
  if (policy.beforeToolCall && !(await runHook(() => policy.beforeToolCall(name, args)))) {
    throw new KestrelError("POLICY_DENIED", `Tool '${name}' was rejected by beforeToolCall`, {
      details: { tool: name, reason: "beforeToolCall" },
    });
  }
  // Last, so that nobody is asked about a call that the rest refuses.
  if (answer === "ask" && (await runHook(() => policy.approve(name, args))) !== true) {
    throw new KestrelError("POLICY_DENIED", `Tool '${name}' was not approved`, {
      details: { tool: name, reason: "approve" },
    });
  }
}

function kindOf(tool) {
  if (tool.kind === undefined || tool.kind === "read" || tool.kind === "edit") return tool.kind;
  throw new KestrelError("VALIDATION_ERROR", `Tool '${tool.name}' has an unknown kind`);
}

function buildLimitsPayload(limits, remainingMs) {
  const payload = {};
  if (limits.maxSteps !== undefined) payload.max_steps = limits.maxSteps;
  if (limits.maxToolCalls !== undefined) payload.max_tool_calls = limits.maxToolCalls;
  if (limits.maxOutputBytes !== undefined) payload.max_output_bytes = limits.maxOutputBytes;
  if (limits.maxStateBytes !== undefined) payload.max_state_bytes = limits.maxStateBytes;
  if (remainingMs !== undefined) payload.timeout_ms = Math.max(1, Math.ceil(remainingMs));
  return JSON.stringify(payload);
}

async function raceWithTimeoutAndAbort(promise, remainingMs, totalTimeoutMs, signal) {
  if (signal?.aborted) {
    throw new KestrelError("ABORTED", "CodeMode VM execution was aborted", {
      cause: signal.reason,
    });
  }
  if (remainingMs <= 0) {
    throw new KestrelError("TIMEOUT", `CodeMode VM timed out after ${totalTimeoutMs}ms`);
  }

  let timer;
  let onAbort;
  const racers = [Promise.resolve(promise)];

  if (Number.isFinite(remainingMs)) {
    racers.push(
      new Promise((_, reject) => {
        timer = setTimeout(() => {
          reject(
            new KestrelError("TIMEOUT", `CodeMode VM timed out after ${totalTimeoutMs}ms`),
          );
        }, Math.max(1, Math.ceil(remainingMs)));
      }),
    );
  }

  if (signal) {
    racers.push(
      new Promise((_, reject) => {
        onAbort = () => {
          reject(
            new KestrelError("ABORTED", "CodeMode VM execution was aborted", {
              cause: signal.reason,
            }),
          );
        };
        signal.addEventListener("abort", onAbort, { once: true });
      }),
    );
  }

  try {
    return await Promise.race(racers);
  } finally {
    if (timer !== undefined) clearTimeout(timer);
    if (signal && onAbort) signal.removeEventListener("abort", onAbort);
  }
}

async function ensureWasmReady(wasmSource) {
  if (wasmSource !== undefined) {
    try {
      if (isBinaryWasmSource(wasmSource)) {
        initSync({ module: wasmSource });
      } else {
        await init({ module_or_path: wasmSource });
      }
      wasmInitialized = true;
      return;
    } catch (err) {
      throw wrapWasmError("INIT_ERROR", err);
    }
  }

  if (wasmInitialized) return;

  // If the caller already initialized WASM via init() or initSync(), avoid re-fetching.
  try {
    const probe = new WasmHarness();
    probe.free();
    wasmInitialized = true;
    return;
  } catch {
    // Fall through to async initialization.
  }

  if (!wasmInitPromise) {
    wasmInitPromise = Promise.resolve()
      .then(() => init())
      .then(() => {
        wasmInitialized = true;
      })
      .catch((err) => {
        wasmInitPromise = null;
        throw wrapWasmError("INIT_ERROR", err);
      });
  }
  await wasmInitPromise;
}

/**
 * TypeScript-first Kestrel WebAssembly runtime for browsers, extensions, Edge workers, and Node.
 */
export class Kestrel {
  /**
   * Initialize the WASM module (if needed) and create an isolated Kestrel session.
   *
   * @param {object} [options]
   * @returns {Promise<Kestrel>}
   */
  static async create(options = {}) {
    if (options.harness) {
      return new Kestrel(options.harness, {
        limits: options.limits,
        policy: options.policy,
      });
    }
    await ensureWasmReady(options.wasm);
    try {
      const harness = new WasmHarness();
      return new Kestrel(harness, {
        limits: options.limits,
        policy: options.policy,
      });
    } catch (err) {
      throw wrapWasmError("INIT_ERROR", err);
    }
  }

  /**
   * Wrap an already-initialized {@link WasmHarness} synchronously.
   *
   * @param {WasmHarness} harness
   * @param {object} [defaults]
   * @returns {Kestrel}
   */
  static fromHarness(harness, defaults = {}) {
    return new Kestrel(harness, defaults);
  }

  /**
   * @param {WasmHarness} harness
   * @param {object} [defaults]
   */
  constructor(harness, defaults = {}) {
    this._harness = harness;
    this._defaultLimits = defaults.limits ?? {};
    this._defaultPolicy = defaults.policy ?? {};
    modeOf(this._defaultPolicy.mode);
    /** @type {Map<string, Function>} */
    this._toolHandlers = new Map();
    /** What the tools do, as far as their definitions say. */
    this._toolKinds = new Map();
    this._disposed = false;
    this._activeRuns = 0;
  }

  get disposed() {
    return this._disposed;
  }

  /** Whether a script is running, also while it waits for a tool. */
  get busy() {
    return this._activeRuns > 0;
  }

  get raw() {
    this._assertAlive();
    return this._harness;
  }

  _assertAlive() {
    if (this._disposed) {
      throw new KestrelError("DISPOSED", "Kestrel instance has been disposed");
    }
  }

  // ---- Model catalog, inspection & cost estimation ----

  listModels(provider) {
    this._assertAlive();
    return parseJson(this._harness.list_models(provider), []);
  }

  addCustomModel(alias, spec, options = {}) {
    this._assertAlive();
    try {
      const raw = this._harness.add_custom_model(
        alias,
        spec,
        options.contextWindow,
        options.notes,
      );
      return parseJson(raw);
    } catch (err) {
      throw wrapWasmError("VALIDATION_ERROR", err);
    }
  }

  inspectModel(spec) {
    this._assertAlive();
    return parseJson(this._harness.inspect_model(spec), {});
  }

  estimateCost(spec, usage) {
    this._assertAlive();
    try {
      return this._harness.estimate_cost(spec, JSON.stringify(usage));
    } catch (err) {
      throw wrapWasmError("VALIDATION_ERROR", err);
    }
  }

  // ---- Tool catalog & BM25/regex search ----

  registerTools(tools) {
    this._assertAlive();
    try {
      const defs = [];
      const nextHandlers = new Map();
      const nextKinds = new Map();
      for (const item of tools) {
        const { handler, ...def } = item;
        nextKinds.set(def.name, kindOf(def));
        defs.push({
          name: def.name,
          description: def.description ?? "",
          parameters: def.parameters ?? { type: "object", properties: {} },
        });
        if (typeof handler === "function") {
          nextHandlers.set(def.name, handler);
        }
      }
      const count = this._harness.register_tools(JSON.stringify(defs));
      this._toolHandlers = nextHandlers;
      this._toolKinds = nextKinds;
      return count;
    } catch (err) {
      throw wrapWasmError("VALIDATION_ERROR", err);
    }
  }

  addTool(tool, handler) {
    this._assertAlive();
    try {
      const fn = typeof handler === "function" ? handler : tool?.handler;
      const def = {
        name: tool.name,
        description: tool.description ?? "",
        parameters: tool.parameters ?? { type: "object", properties: {} },
      };
      const kind = kindOf(tool);
      const count = this._harness.upsert_tool(JSON.stringify(def));
      this._toolKinds.set(def.name, kind);
      if (typeof fn === "function") {
        this._toolHandlers.set(def.name, fn);
      }
      return count;
    } catch (err) {
      throw wrapWasmError("VALIDATION_ERROR", err);
    }
  }

  removeTool(name) {
    this._assertAlive();
    this._toolHandlers.delete(name);
    this._toolKinds.delete(name);
    return Boolean(this._harness.remove_tool(name));
  }

  listTools() {
    this._assertAlive();
    return parseJson(this._harness.list_tools(), []);
  }

  getToolHandler(name) {
    this._assertAlive();
    return this._toolHandlers.get(name);
  }

  /** The mode that every call keeps to, or `undefined` if there is none. */
  get permissionMode() {
    return modeOf(this._defaultPolicy.mode);
  }

  /** Changes the mode for the scripts that start from now on. */
  setPermissionMode(mode) {
    this._assertAlive();
    this._defaultPolicy = { ...this._defaultPolicy, mode: modeOf(mode) };
  }

  /**
   * Throws `POLICY_DENIED` unless the policy of this instance, and `policy` too, let the tool run.
   * For hosts that call the handler of a tool themselves.
   */
  async checkToolPolicy(name, args = {}, policy = {}) {
    this._assertAlive();
    const merged = mergePolicies(this._defaultPolicy, policy);
    await assertToolPolicy(merged, name, args, this._toolKinds.get(name));
  }

  searchTools(query, options = {}) {
    this._assertAlive();
    const limit = typeof options === "number" ? options : (options.limit ?? 8);
    return parseJson(this._harness.search_tools(query, limit), []);
  }

  // ---- Portable skills ----

  registerSkill(markdown, fallbackName = "skill") {
    this._assertAlive();
    try {
      return parseJson(this._harness.register_skill_markdown(markdown, fallbackName));
    } catch (err) {
      throw wrapWasmError("VALIDATION_ERROR", err);
    }
  }

  registerSkills(skills) {
    this._assertAlive();
    return skills.map((entry) =>
      typeof entry === "string"
        ? this.registerSkill(entry)
        : this.registerSkill(entry.markdown, entry.fallbackName ?? "skill"),
    );
  }

  removeSkill(name) {
    this._assertAlive();
    return Boolean(this._harness.remove_skill(name));
  }

  async loadSkillFromUrl(url, options = {}) {
    this._assertAlive();
    const fetchImpl = options.fetch ?? globalThis.fetch;
    if (typeof fetchImpl !== "function") {
      throw new KestrelError("EXECUTION_ERROR", "No fetch implementation available");
    }
    const target = typeof url === "string" ? url : url.toString();
    const res = await fetchImpl(target, {
      headers: options.headers,
      signal: options.signal,
    });
    if (!res.ok) {
      throw new KestrelError(
        "EXECUTION_ERROR",
        `Failed to fetch skill from ${target}: HTTP ${res.status}`,
        { details: { url: target, status: res.status } },
      );
    }
    const markdown = await res.text();
    const derivedName =
      options.fallbackName ??
      (target
        .split("?")[0]
        .split("/")
        .filter(Boolean)
        .pop()
        ?.replace(/\.md$/i, "") ||
        "skill");
    return this.registerSkill(markdown, derivedName);
  }

  listSkills() {
    this._assertAlive();
    return parseJson(this._harness.list_skills(), []);
  }

  renderSkillsPromptIndex() {
    this._assertAlive();
    return this._harness.render_skills_prompt_index();
  }

  matchSkillTriggers(prompt, paths = []) {
    this._assertAlive();
    return parseJson(this._harness.match_skill_triggers(prompt, JSON.stringify(paths)), []);
  }

  searchSkills(query, options = {}) {
    this._assertAlive();
    const limit = typeof options === "number" ? options : (options.limit ?? 8);
    return parseJson(this._harness.search_skills(query, limit), []);
  }

  // ---- Request normalization & XML streaming ----

  normalizeRequest(spec, request, options = {}) {
    this._assertAlive();
    try {
      const payload = {
        tools: [],
        tool_choice: "auto",
        stop_sequences: [],
        stream: false,
        extra_headers: {},
        ...request,
      };
      const raw = this._harness.normalize_request(
        spec,
        JSON.stringify(payload),
        Boolean(options.forceXmlTools),
      );
      return parseJson(raw);
    } catch (err) {
      throw wrapWasmError("VALIDATION_ERROR", err);
    }
  }

  extractXml(rawText, options = {}) {
    this._assertAlive();
    const knownToolsJson = Array.isArray(options.knownTools)
      ? JSON.stringify(options.knownTools)
      : undefined;
    const parseToolCalls = options.parseToolCalls ?? true;
    return parseJson(this._harness.extract_xml(rawText, knownToolsJson, parseToolCalls), {
      visible_text: rawText,
      thinking_blocks: [],
      tool_calls: [],
    });
  }

  pushStreamChunk(chunk) {
    this._assertAlive();
    return parseJson(this._harness.stream_filter_push(chunk), []);
  }

  finishStream() {
    this._assertAlive();
    return parseJson(this._harness.stream_filter_finish(), []);
  }

  // ---- Validation, export, suggestions, PDF & Jupyter notebooks ----

  checkJson(schema, value) {
    this._assertAlive();
    try {
      const error = this._harness.check_json(
        JSON.stringify(schema),
        JSON.stringify(value),
      );
      return {
        valid: error === undefined || error === null,
        error: error ?? null,
      };
    } catch (err) {
      throw wrapWasmError("VALIDATION_ERROR", err);
    }
  }

  exportMarkdown(title, messages) {
    this._assertAlive();
    try {
      return this._harness.export_markdown(title, JSON.stringify(messages));
    } catch (err) {
      throw wrapWasmError("VALIDATION_ERROR", err);
    }
  }

  suggestionRequest(cursor) {
    this._assertAlive();
    try {
      return parseJson(this._harness.suggestion_request(JSON.stringify(cursor)));
    } catch (err) {
      throw wrapWasmError("VALIDATION_ERROR", err);
    }
  }

  readSuggestion(cursor, answer) {
    this._assertAlive();
    try {
      const result = this._harness.read_suggestion(JSON.stringify(cursor), answer);
      return result ?? null;
    } catch (err) {
      throw wrapWasmError("VALIDATION_ERROR", err);
    }
  }

  readPdf(bytes) {
    this._assertAlive();
    try {
      const input = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
      return parseJson(this._harness.read_pdf(input));
    } catch (err) {
      throw wrapWasmError("EXECUTION_ERROR", err);
    }
  }

  readNotebook(notebookJson) {
    this._assertAlive();
    try {
      const raw =
        typeof notebookJson === "string" ? notebookJson : JSON.stringify(notebookJson);
      return parseJson(this._harness.read_notebook(raw));
    } catch (err) {
      throw wrapWasmError("VALIDATION_ERROR", err);
    }
  }

  editNotebook(cells, notebookJson = null) {
    this._assertAlive();
    try {
      const raw =
        notebookJson === null || notebookJson === undefined
          ? undefined
          : typeof notebookJson === "string"
            ? notebookJson
            : JSON.stringify(notebookJson);
      return this._harness.edit_notebook(raw, cells);
    } catch (err) {
      throw wrapWasmError("VALIDATION_ERROR", err);
    }
  }

  // ---- Code Mode VM execution (async, streaming, sandboxed) ----

  /**
   * Execute a Code Mode script to completion with async host tools, sandbox limits,
   * tool permission policies, and `AbortSignal` cancellation.
   *
   * @param {string | object} options
   * @returns {Promise<object>}
   */
  async executeCode(options) {
    let finalReport;
    for await (const event of this.executeStream(options)) {
      if (event.type === "error") {
        throw event.error;
      }
      if (event.type === "completed") {
        finalReport = event.report;
      }
    }
    if (!finalReport) {
      throw new KestrelError("EXECUTION_ERROR", "CodeMode VM did not produce a report");
    }
    return finalReport;
  }

  /**
   * Execute a Code Mode script and yield structured lifecycle & tool events as an async iterable.
   *
   * @param {string | object} options
   * @returns {AsyncGenerator<object, object | undefined, void>}
   */
  async *executeStream(options) {
    this._assertAlive();

    const opts = typeof options === "string" ? { code: options } : (options ?? {});
    if (typeof opts.code !== "string") {
      const err = new KestrelError("VALIDATION_ERROR", "executeCode requires a string `code`");
      yield { type: "error", error: err };
      return undefined;
    }

    const limits = mergeLimits(this._defaultLimits, opts.limits);
    const policy = mergePolicies(this._defaultPolicy, opts.policy);
    const timeoutMs = limits.timeoutMs ?? DEFAULT_TIMEOUT_MS;
    const maxToolCalls = limits.maxToolCalls ?? DEFAULT_MAX_TOOL_CALLS;
    const maxRounds = Math.max(4, maxToolCalls + 4);
    const signal = opts.signal;
    const toolMap = opts.tools ?? {};
    const onToolCall = opts.onToolCall;

    const startedAt = Date.now();
    /** @type {Array<{ name: string, argsJson: string, output: { is_error: boolean, content: string } }>} */
    const cache = [];
    let totalEmittedCalls = 0;
    // Every round replays the script from the beginning. Another script that ends in between must
    // not change what this one sees, or its tools would be called again with other arguments.
    const stateJson = this._harness.get_vm_state();

    const checkPolicy = (name, args, remainingMs) => {
      // A handler of this call can do something else than the tool that was registered.
      const isOwn = Object.prototype.hasOwnProperty.call(toolMap, name);
      const kind = isOwn ? undefined : this._toolKinds.get(name);
      return assertToolPolicy(policy, name, args, kind, (call) =>
        raceWithTimeoutAndAbort(Promise.resolve().then(call), remainingMs, timeoutMs, signal),
      );
    };

    const invokeHost = async (name, args, remainingMs) => {
      const handler = Object.prototype.hasOwnProperty.call(toolMap, name)
        ? toolMap[name]
        : this._toolHandlers.get(name);
      if (!handler && !onToolCall) {
        return {
          is_error: true,
          content: `No handler registered for tool '${name}'`,
        };
      }
      try {
        const ctx = { name, signal };
        const result = await raceWithTimeoutAndAbort(
          Promise.resolve().then(() =>
            handler ? handler(args, ctx) : onToolCall(name, args, ctx),
          ),
          remainingMs,
          timeoutMs,
          signal,
        );
        return normalizeToolOutput(result);
      } catch (err) {
        if (
          err instanceof KestrelError &&
          (err.code === "ABORTED" || err.code === "TIMEOUT" || err.code === "POLICY_DENIED")
        ) {
          throw err;
        }
        const message = err instanceof Error ? err.message : String(err);
        return { is_error: true, content: message };
      }
    };

    this._activeRuns += 1;
    try {
      yield { type: "start" };
      for (let round = 0; round < maxRounds; round++) {
        this._assertAlive();
        if (signal?.aborted) {
          throw new KestrelError("ABORTED", "CodeMode VM execution was aborted", {
            cause: signal.reason,
          });
        }
        const elapsedMs = Date.now() - startedAt;
        const remainingMs = timeoutMs - elapsedMs;
        if (remainingMs <= 0) {
          throw new KestrelError("TIMEOUT", `CodeMode VM timed out after ${timeoutMs}ms`);
        }

        let replayIndex = 0;

        const syncHostCallback = (name, argsJson) => {
          const canonArgs = canonicalJson(parseJson(argsJson, {}));
          const cached = cache[replayIndex];
          if (cached && cached.name === name && cached.argsJson === canonArgs) {
            replayIndex += 1;
            return JSON.stringify(cached.output);
          }
          if (cached) {
            cache.length = replayIndex;
          }
          return SUSPEND_SENTINEL;
        };

        const syncParallelCallback = (specsJson) => {
          const specs = parseJson(specsJson, []);
          if (replayIndex + specs.length <= cache.length) {
            let matches = true;
            for (let i = 0; i < specs.length; i++) {
              const entry = cache[replayIndex + i];
              const specArgsJson = canonicalJson(specs[i].args ?? {});
              if (!entry || entry.name !== specs[i].name || entry.argsJson !== specArgsJson) {
                matches = false;
                break;
              }
            }
            if (matches) {
              const outputs = [];
              for (let i = 0; i < specs.length; i++) {
                outputs.push(cache[replayIndex + i].output);
              }
              replayIndex += specs.length;
              return JSON.stringify(outputs);
            }
          }
          if (replayIndex < cache.length) {
            cache.length = replayIndex;
          }
          return SUSPEND_SENTINEL;
        };

        const cancelCheck = signal ? () => Boolean(signal.aborted) : undefined;
        const limitsJson = buildLimitsPayload(limits, remainingMs);

        const rawEnvelope = this._harness.execute_code_with_options(
          opts.code,
          syncHostCallback,
          syncParallelCallback,
          limitsJson,
          cancelCheck,
          stateJson,
        );
        const envelope = parseJson(rawEnvelope);

        if (envelope.status === "completed") {
          const report = envelope.report;
          if (Array.isArray(report.logs)) {
            for (const message of report.logs) {
              yield { type: "log", message };
            }
          }
          yield { type: "completed", report };
          return report;
        }

        if (envelope.status === "error") {
          throw new KestrelError(
            envelope.code || "EXECUTION_ERROR",
            envelope.message || "CodeMode VM execution failed",
          );
        }

        if (envelope.status === "suspended") {
          const calls = Array.isArray(envelope.calls) ? envelope.calls : [];
          const isParallel = calls.length > 1;
          const callIndices = [];

          // Enforce policies before invoking any tool in the batch.
          for (const call of calls) {
            const rem = timeoutMs - (Date.now() - startedAt);
            await checkPolicy(call.name, call.args ?? {}, rem);
          }

          for (const call of calls) {
            const idx = totalEmittedCalls++;
            callIndices.push(idx);
            yield {
              type: "tool_call",
              name: call.name,
              args: call.args ?? {},
              index: idx,
              parallel: isParallel,
            };
          }

          const batchRemainingMs = timeoutMs - (Date.now() - startedAt);
          const settled = await Promise.all(
            calls.map(async (call) => {
              const callStart = Date.now();
              const output = await invokeHost(call.name, call.args ?? {}, batchRemainingMs);
              const durationMs = Math.max(0, Date.now() - callStart);
              return { call, output, durationMs };
            }),
          );

          for (let i = 0; i < settled.length; i++) {
            const { call, output, durationMs } = settled[i];
            const argsObj = call.args ?? {};
            cache.push({
              name: call.name,
              argsJson: canonicalJson(argsObj),
              output,
            });
            yield {
              type: "tool_result",
              name: call.name,
              args: argsObj,
              index: callIndices[i],
              output: output.content,
              isError: output.is_error,
              durationMs,
            };
          }
          continue;
        }

        throw new KestrelError(
          "EXECUTION_ERROR",
          `Unexpected WASM VM status: ${String(envelope.status)}`,
        );
      }

      throw new KestrelError(
        "LIMIT_EXCEEDED",
        `CodeMode VM exceeded maximum async replay rounds (${maxRounds})`,
      );
    } catch (err) {
      const kestrelErr = wrapWasmError("EXECUTION_ERROR", err);
      yield { type: "error", error: kestrelErr };
      return undefined;
    } finally {
      this._activeRuns -= 1;
    }
  }

  // ---- Session state & lifecycle ----

  getState() {
    this._assertAlive();
    return parseJson(this._harness.get_vm_state(), {});
  }

  resetState() {
    this._assertAlive();
    this._harness.reset_vm_state();
  }

  dispose() {
    if (this._disposed) return;
    this._disposed = true;
    this._toolHandlers.clear();
    this._toolKinds.clear();
    this._harness.free();
  }
}
