import type {
  CompletionRequest,
  CustomModelEntry,
  ExecuteStreamEvent,
  ExtractedXml,
  JsonValidationResult,
  Kestrel,
  Message,
  ModelCatalogEntry,
  ModelInspection,
  ParsedSkill,
  PreparedRequest,
  ShownFile,
  SkillSummary,
  TokenUsage,
  ToolDefinition,
  ToolHandler,
  ToolPolicy,
  ToolSearchHit,
  VmExecutionLimits,
  VmExecutionReport,
} from "./index.js";

export interface BridgeTransport {
  postMessage(message: unknown): void;
  subscribe(listener: (message: unknown) => void): () => void;
}

export interface WebViewBridgeOptions {
  /** Message channel tag so unrelated WebView messages are ignored (default: `"kestrel-bridge"`). */
  channel?: string;
  /** Serialize bridge packets as JSON strings (set `true` for React Native WebView). */
  serializeJson?: boolean;
}

export interface BridgeExecuteOptions {
  code: string;
  limits?: VmExecutionLimits;
  policy?: Pick<ToolPolicy, "allowTools" | "denyTools" | "mode">;
  signal?: AbortSignal;
  forwardUnknownTools?: boolean;
}

export interface WebViewHostHandle {
  dispose(): void;
}

export interface WebViewClient {
  listModels(provider?: string): Promise<ModelCatalogEntry[]>;
  addCustomModel(
    alias: string,
    spec: string,
    options?: { contextWindow?: number; notes?: string },
  ): Promise<CustomModelEntry>;
  inspectModel(spec: string): Promise<ModelInspection>;
  estimateCost(spec: string, usage: TokenUsage): Promise<number>;
  registerTools(tools: ToolDefinition[]): Promise<number>;
  registerNativeTool(tool: ToolDefinition, handler: ToolHandler): Promise<number>;
  removeTool(name: string): Promise<boolean>;
  listTools(): Promise<ToolDefinition[]>;
  searchTools(query: string, options?: number | { limit?: number }): Promise<ToolSearchHit[]>;
  registerSkill(markdown: string, fallbackName?: string): Promise<ParsedSkill>;
  listSkills(): Promise<SkillSummary[]>;
  removeSkill(name: string): Promise<boolean>;
  matchSkillTriggers(prompt: string, paths?: string[]): Promise<string[]>;
  searchSkills(query: string, options?: number | { limit?: number }): Promise<SkillSummary[]>;
  normalizeRequest(
    spec: string,
    request: CompletionRequest,
    options?: { forceXmlTools?: boolean },
  ): Promise<PreparedRequest>;
  extractXml(
    rawText: string,
    options?: { knownTools?: string[]; parseToolCalls?: boolean },
  ): Promise<ExtractedXml>;
  checkJson(schema: Record<string, unknown>, value: unknown): Promise<JsonValidationResult>;
  exportMarkdown(title: string, messages: Message[]): Promise<string>;
  readPdf(bytes: Uint8Array | number[] | string): Promise<ShownFile>;
  readNotebook(notebookJson: string | Record<string, unknown>): Promise<ShownFile>;
  editNotebook(cells: string, notebookJson?: string | Record<string, unknown> | null): Promise<string>;
  getState(): Promise<Record<string, unknown>>;
  resetState(): Promise<boolean>;
  executeCode(options: string | BridgeExecuteOptions): Promise<VmExecutionReport>;
  executeStream(
    options: string | BridgeExecuteOptions,
  ): AsyncGenerator<ExecuteStreamEvent, VmExecutionReport | undefined, void>;
  dispose(): void;
}

export declare function createMemoryBridgePair(): {
  hostTransport: BridgeTransport;
  clientTransport: BridgeTransport;
};

export declare function createWebViewHost(
  kestrel: Kestrel,
  transport: BridgeTransport,
  options?: WebViewBridgeOptions,
): WebViewHostHandle;

export declare function createWebViewClient(
  transport: BridgeTransport,
  options?: WebViewBridgeOptions,
): WebViewClient;
