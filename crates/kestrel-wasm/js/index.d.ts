import type { WasmHarness as RawWasmHarness } from "./kestrel_wasm.js";

export { default, initSync, WasmHarness } from "./kestrel_wasm.js";

export type KestrelErrorCode =
  | "INIT_ERROR"
  | "VALIDATION_ERROR"
  | "POLICY_DENIED"
  | "TIMEOUT"
  | "ABORTED"
  | "LIMIT_EXCEEDED"
  | "EXECUTION_ERROR"
  | "DISPOSED";

export declare class KestrelError extends Error {
  readonly code: KestrelErrorCode;
  readonly details?: unknown;
  constructor(
    code: KestrelErrorCode,
    message: string,
    options?: { cause?: unknown; details?: unknown },
  );
}

export type WasmInitSource =
  | string
  | URL
  | Response
  | ArrayBuffer
  | ArrayBufferView
  | WebAssembly.Module;

export interface VmExecutionLimits {
  /** Maximum AST evaluation steps (default: 50,000). */
  maxSteps?: number;
  /** Maximum tool invocations per execution (default: 64). */
  maxToolCalls?: number;
  /** Maximum combined serialized return value + logs bytes (default: 262,144). */
  maxOutputBytes?: number;
  /** Wall-clock execution deadline in milliseconds (default: 30,000). */
  timeoutMs?: number;
  /** Maximum serialized persistent `state` size in bytes (default: 1,048,576). */
  maxStateBytes?: number;
}

/**
 * What tools may do without a question:
 *
 * - `read-only`: only tools of the kind `read` run.
 * - `interactive` (Manual): `approve` decides about all others.
 * - `accept-edits` (Accept edits): tools of the kind `edit` run too, and `approve` decides about the
 *   rest.
 * - `workspace-write` (Auto): all tools run.
 */
export type PermissionMode = "read-only" | "interactive" | "accept-edits" | "workspace-write";

/** The permission modes, the strictest first, with the names that the Kestrel apps show. */
export declare const PERMISSION_MODES: ReadonlyArray<{
  readonly value: PermissionMode;
  readonly label: string;
}>;

export interface ToolPolicy {
  /**
   * Without one, all tools run that the rest of the policy lets run. If both the instance and a
   * call have one, the stricter counts. `auto` and `manual` are other names of `workspace-write`
   * and `interactive`.
   */
  mode?: PermissionMode | "auto" | "manual";
  /**
   * Asks the user about a tool that the mode does not let run by itself. Only `true` allows it, and
   * without this hook it is rejected with `POLICY_DENIED`. The time it takes counts for `timeoutMs`.
   */
  approve?: (name: string, args: Record<string, unknown>) => boolean | Promise<boolean>;
  /** If set, only tool names in this list are permitted. */
  allowTools?: string[];
  /** Tool names in this list are always rejected (takes precedence over `allowTools`). */
  denyTools?: string[];
  /** Optional dynamic policy hook; returning `false` rejects the call with `POLICY_DENIED`. */
  beforeToolCall?: (
    name: string,
    args: Record<string, unknown>,
  ) => boolean | Promise<boolean>;
}

export interface KestrelCreateOptions {
  /** Custom `.wasm` URL, `Response`, `ArrayBuffer`/`Uint8Array`, or pre-compiled `WebAssembly.Module`. */
  wasm?: WasmInitSource;
  /** Pre-constructed raw `WasmHarness` instance (skips WASM initialization). */
  harness?: RawWasmHarness;
  /** Default execution limits applied to every `executeCode` / `executeStream` call. */
  limits?: VmExecutionLimits;
  /** Default tool permission policy applied to every `executeCode` / `executeStream` call. */
  policy?: ToolPolicy;
}

export interface ModelCatalogEntry {
  alias?: string;
  spec: string;
  provider: string;
  family: string;
  context_window: number;
  notes: string;
  is_custom: boolean;
}

export interface CustomModelEntry {
  alias: string;
  spec: string;
  provider: string;
  context_window: number;
  notes: string;
}

export interface ModelInspection {
  spec: string;
  provider: string;
  base_url: string;
  capabilities: Record<string, unknown>;
  thinking_levels: string[];
}

export interface TokenUsage {
  input_tokens: number;
  output_tokens: number;
  cached_tokens?: number;
  cache_write_tokens?: number;
  cost_usd?: number;
}

export interface ToolDefinition {
  name: string;
  description: string;
  parameters: Record<string, unknown>;
}

export interface BoundToolDefinition extends ToolDefinition {
  /**
   * What the tool does, for the permission mode: `read` changes nothing, and `edit` only changes
   * files of the workspace. Leave it out for all else, such as commands and requests.
   */
  kind?: "read" | "edit";
  /** Optional default handler bound for `executeCode` / `executeStream`. */
  handler?: ToolHandler;
}

export interface LoadSkillOptions {
  fallbackName?: string;
  headers?: Record<string, string>;
  signal?: AbortSignal;
  fetch?: typeof globalThis.fetch;
}

export interface ToolSearchHit {
  name: string;
  score: number;
  signature: string;
  description: string;
  parameters: Record<string, unknown>;
}

export interface SkillFrontmatter {
  name: string;
  description: string;
  globs?: string[];
  triggers?: string[];
  tags?: string[];
  [key: string]: unknown;
}

export interface ParsedSkill {
  frontmatter: SkillFrontmatter;
  body: string;
  [key: string]: unknown;
}

export interface SkillSummary {
  name: string;
  description: string;
  globs?: string[];
  triggers?: string[];
  tags?: string[];
  [key: string]: unknown;
}

export interface MessagePart {
  type: string;
  [key: string]: unknown;
}

export interface Message {
  role: string;
  parts: MessagePart[];
  [key: string]: unknown;
}

export interface CompletionRequest {
  model: string;
  messages: Message[];
  tools?: ToolDefinition[];
  system?: string;
  thinking_level?: string | null;
  max_tokens?: number;
  temperature?: number;
  [key: string]: unknown;
}

export interface PreparedRequest {
  system_prompt: string;
  using_xml_tools: boolean;
  request: Record<string, unknown>;
}

export interface ExtractedToolCall {
  id: string;
  name: string;
  arguments: unknown;
  [key: string]: unknown;
}

export interface ExtractedXml {
  visible_text: string;
  thinking_blocks: string[];
  tool_calls: ExtractedToolCall[];
}

export type StreamFilterEvent =
  | { type: "text_delta"; text: string }
  | { type: "thinking_delta"; text: string };

export interface JsonValidationResult {
  valid: boolean;
  error: string | null;
}

export interface SuggestionOtherFile {
  path: string;
  text: string;
}

export interface SuggestionCursor {
  before: string;
  after: string;
  path?: string;
  others?: SuggestionOtherFile[];
}

export interface SuggestionPrompt {
  prompt: string;
  suffix: string;
  instructions: string;
  question: string;
}

export interface ShownPicture {
  line: number;
  data: string;
}

export interface ShownFile {
  text: string;
  pictures: ShownPicture[];
}

export interface ToolCallContext {
  name: string;
  signal?: AbortSignal;
}

export type ToolHandlerResult =
  | string
  | { content: string; isError?: boolean; is_error?: boolean }
  | Record<string, unknown>
  | unknown[]
  | number
  | boolean
  | null
  | undefined;

export type ToolHandler = (
  args: Record<string, unknown>,
  ctx: ToolCallContext,
) => ToolHandlerResult | Promise<ToolHandlerResult>;

export interface ExecuteCodeOptions {
  code: string;
  /** Map of tool names to sync or async handler functions. */
  tools?: Record<string, ToolHandler>;
  /** Fallback sync or async handler for tools not present in `tools`. */
  onToolCall?: (
    name: string,
    args: Record<string, unknown>,
    ctx: ToolCallContext,
  ) => ToolHandlerResult | Promise<ToolHandlerResult>;
  /** Per-execution sandbox limits (merged with instance defaults). */
  limits?: VmExecutionLimits;
  /** Per-execution tool policy (merged safely with instance defaults). */
  policy?: ToolPolicy;
  /** Optional `AbortSignal` to cancel both VM execution and in-flight async tool calls. */
  signal?: AbortSignal;
}

export interface VmExecutionReport {
  return_value: unknown;
  logs: string[];
  failed_calls: string[];
  tool_calls_executed: number;
  steps_executed: number;
  elapsed_us: number;
}

export type ExecuteStreamEvent =
  | { type: "start" }
  | {
      type: "tool_call";
      name: string;
      args: Record<string, unknown>;
      index: number;
      parallel: boolean;
    }
  | {
      type: "tool_result";
      name: string;
      args: Record<string, unknown>;
      index: number;
      output: string;
      isError: boolean;
      durationMs: number;
    }
  | { type: "log"; message: string }
  | { type: "completed"; report: VmExecutionReport }
  | { type: "error"; error: KestrelError };

export declare class Kestrel {
  static create(options?: KestrelCreateOptions): Promise<Kestrel>;
  static fromHarness(
    harness: RawWasmHarness,
    defaults?: Pick<KestrelCreateOptions, "limits" | "policy">,
  ): Kestrel;

  constructor(
    harness: RawWasmHarness,
    defaults?: Pick<KestrelCreateOptions, "limits" | "policy">,
  );

  readonly disposed: boolean;
  /** Whether a script is running, also while it waits for a tool. */
  readonly busy: boolean;
  readonly raw: RawWasmHarness;

  listModels(provider?: string): ModelCatalogEntry[];
  addCustomModel(
    alias: string,
    spec: string,
    options?: { contextWindow?: number; notes?: string },
  ): CustomModelEntry;
  inspectModel(spec: string): ModelInspection;
  estimateCost(spec: string, usage: TokenUsage): number;

  registerTools(tools: Array<ToolDefinition | BoundToolDefinition>): number;
  addTool(tool: ToolDefinition | BoundToolDefinition, handler?: ToolHandler): number;
  removeTool(name: string): boolean;
  listTools(): ToolDefinition[];
  getToolHandler(name: string): ToolHandler | undefined;
  /** The mode that every call keeps to, or `undefined` if there is none. */
  readonly permissionMode: PermissionMode | undefined;
  /** Changes the mode for the scripts that start from now on. */
  setPermissionMode(mode: PermissionMode | "auto" | "manual"): void;
  /**
   * Rejects with `POLICY_DENIED` unless the policy of this instance, and `policy` too, let the
   * tool run. For hosts that call the handler of a tool themselves.
   */
  checkToolPolicy(name: string, args?: Record<string, unknown>, policy?: ToolPolicy): Promise<void>;
  searchTools(query: string, options?: number | { limit?: number }): ToolSearchHit[];

  registerSkill(markdown: string, fallbackName?: string): ParsedSkill;
  registerSkills(
    skills: Array<string | { markdown: string; fallbackName?: string }>,
  ): ParsedSkill[];
  removeSkill(name: string): boolean;
  loadSkillFromUrl(url: string | URL, options?: LoadSkillOptions): Promise<ParsedSkill>;
  listSkills(): SkillSummary[];
  renderSkillsPromptIndex(): string;
  matchSkillTriggers(prompt: string, paths?: string[]): string[];
  searchSkills(query: string, options?: number | { limit?: number }): SkillSummary[];

  normalizeRequest(
    spec: string,
    request: CompletionRequest,
    options?: { forceXmlTools?: boolean },
  ): PreparedRequest;
  extractXml(
    rawText: string,
    options?: { knownTools?: string[]; parseToolCalls?: boolean },
  ): ExtractedXml;
  pushStreamChunk(chunk: string): StreamFilterEvent[];
  finishStream(): StreamFilterEvent[];

  checkJson(schema: Record<string, unknown>, value: unknown): JsonValidationResult;
  exportMarkdown(title: string, messages: Message[]): string;
  suggestionRequest(cursor: SuggestionCursor): SuggestionPrompt;
  readSuggestion(cursor: SuggestionCursor, answer: string): string | null;
  readPdf(bytes: Uint8Array | ArrayBuffer): ShownFile;
  readNotebook(notebookJson: string | Record<string, unknown>): ShownFile;
  editNotebook(cells: string, notebookJson?: string | Record<string, unknown> | null): string;

  executeCode(options: string | ExecuteCodeOptions): Promise<VmExecutionReport>;
  executeStream(
    options: string | ExecuteCodeOptions,
  ): AsyncGenerator<ExecuteStreamEvent, VmExecutionReport | undefined, void>;

  getState(): Record<string, unknown>;
  resetState(): void;
  dispose(): void;
}
