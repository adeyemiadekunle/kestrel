import type {
  BoundToolDefinition,
  Kestrel,
  ToolPolicy,
  VmExecutionLimits,
  WasmInitSource,
} from "./index.js";

export interface McpEdgeHandlerOptions {
  /** Pre-created {@link Kestrel} instance to serve (skips lazy initialization). */
  kestrel?: Kestrel;
  /** Custom factory to create the {@link Kestrel} instance on first request. */
  createKestrel?: () => Promise<Kestrel>;
  /** Custom `.wasm` module/bytes/URL used when creating the default instance. */
  wasm?: WasmInitSource;
  /** Server metadata returned in `initialize` and `GET` health checks. */
  serverInfo?: { name?: string; version?: string };
  /** Tools + handlers registered automatically on first request. */
  tools?: BoundToolDefinition[];
  /** Optional `SKILL.md` skills registered automatically on first request. */
  skills?: Array<string | { markdown: string; fallbackName?: string }>;
  /** Default Code Mode limits when `exposeCodeMode` is enabled. */
  limits?: VmExecutionLimits;
  /**
   * Tool permission policy enforced on both `tools/call` and Code Mode runs, on top of the policy
   * that the {@link Kestrel} instance has itself.
   */
  policy?: ToolPolicy;
  /** Expose built-in `kestrel_search_tools` BM25 router tool (default: `true`). */
  exposeSearchTool?: boolean;
  /** Expose built-in `kestrel_execute_code` sandboxed VM tool (default: `false`). */
  exposeCodeMode?: boolean;
  /** Enable CORS headers (`true` for `"*"`, or an explicit origin string). */
  cors?: boolean | string;
}

export declare function createMcpEdgeHandler(
  options?: McpEdgeHandlerOptions,
): (request: Request) => Promise<Response>;
