import type {
  BoundToolDefinition,
  Kestrel,
  Message,
  TokenUsage,
  ToolDefinition,
} from "./index.js";

export interface LocalToolCall {
  id: string;
  name: string;
  arguments: Record<string, unknown>;
}

export type LocalStreamEvent =
  | { type: "text_delta"; text: string }
  | { type: "thinking_delta"; text: string }
  | { type: "tool_call"; call: LocalToolCall }
  | {
      type: "done";
      content: string;
      thinking: string;
      toolCalls: LocalToolCall[];
      usage: TokenUsage;
    };

export interface LocalChatResult {
  content: string;
  thinking: string;
  toolCalls: LocalToolCall[];
  usage: TokenUsage;
}

export interface LocalChatCallOptions {
  model?: string;
  tools?: ToolDefinition[];
  temperature?: number;
  maxTokens?: number;
  stream?: boolean;
  signal?: AbortSignal;
}

export interface WebLlmLikeEngine {
  chat: {
    completions: {
      create: (request: Record<string, unknown>) => Promise<unknown>;
    };
  };
}

export interface LocalModelAdapterOptions {
  provider: "ollama" | "openai-compatible" | "webllm";
  model?: string;
  baseUrl?: string;
  headers?: Record<string, string>;
  fetch?: typeof globalThis.fetch;
  engine?: WebLlmLikeEngine;
}

export interface LocalModelAdapter {
  readonly provider: "ollama" | "openai-compatible" | "webllm";
  readonly model: string | undefined;
  readonly baseUrl: string;
  chat(
    messages: Array<Message | { role: string; content: string }>,
    options?: LocalChatCallOptions,
  ): Promise<LocalChatResult>;
  stream(
    messages: Array<Message | { role: string; content: string }>,
    options?: LocalChatCallOptions,
  ): AsyncGenerator<LocalStreamEvent, void, void>;
}

export declare function createLocalModelAdapter(
  options: LocalModelAdapterOptions,
): LocalModelAdapter;

export interface LocalWorkspaceStorage {
  readBytes(path: string): Promise<Uint8Array>;
  readText(path: string): Promise<string>;
  writeFile(path: string, content: string | Uint8Array): Promise<void>;
  deleteFile(path: string): Promise<void>;
  listFiles(prefix?: string): Promise<string[]>;
}

export interface OpfsDirectoryHandleLike {
  getDirectoryHandle(name: string, options?: { create?: boolean }): Promise<OpfsDirectoryHandleLike>;
  getFileHandle(
    name: string,
    options?: { create?: boolean },
  ): Promise<{
    getFile(): Promise<{ arrayBuffer(): Promise<ArrayBuffer> }>;
    createWritable(): Promise<{
      write(data: Uint8Array): Promise<void>;
      close(): Promise<void>;
    }>;
  }>;
  removeEntry(name: string): Promise<void>;
  entries(): AsyncIterable<[string, { kind: "file" | "directory" } & Partial<OpfsDirectoryHandleLike>]>;
}

export interface LocalWorkspaceStorageOptions {
  /** Explicit OPFS `FileSystemDirectoryHandle` to mount. */
  directoryHandle?: OpfsDirectoryHandleLike;
  /** Auto-open `navigator.storage.getDirectory()` when available in browsers. */
  useOpfs?: boolean;
  /** Optional subdirectory inside OPFS root. */
  opfsSubdir?: string;
  /** Initial in-memory files (used when OPFS is not configured). */
  initialFiles?: Record<string, string | Uint8Array> | Map<string, string | Uint8Array>;
}

export interface LocalWorkspaceToolsOptions extends LocalWorkspaceStorageOptions {
  storage?: LocalWorkspaceStorage;
  prefix?: string;
  readOnly?: boolean;
  kestrel?: Kestrel;
}

export declare function normalizeSafePath(rawPath: string): string;

export declare function createLocalWorkspaceStorage(
  options?: LocalWorkspaceStorageOptions,
): Promise<LocalWorkspaceStorage>;

export declare function createLocalWorkspaceTools(
  storage: LocalWorkspaceStorage,
  options?: Pick<LocalWorkspaceToolsOptions, "prefix" | "readOnly" | "kestrel">,
): BoundToolDefinition[];

export declare function registerLocalWorkspaceTools(
  kestrel: Kestrel,
  options?: Omit<LocalWorkspaceToolsOptions, "kestrel">,
): Promise<{
  storage: LocalWorkspaceStorage;
  tools: BoundToolDefinition[];
  unregister(): void;
}>;
