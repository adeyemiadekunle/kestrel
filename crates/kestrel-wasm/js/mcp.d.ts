import type { Kestrel, ToolDefinition } from "./index.js";

export interface McpToolDescriptor {
  name: string;
  description?: string;
  inputSchema?: Record<string, unknown>;
  parameters?: Record<string, unknown>;
}

export interface McpCallResult {
  content: string;
  isError: boolean;
}

export interface McpHttpClientOptions {
  headers?: Record<string, string>;
  fetch?: typeof globalThis.fetch;
  clientInfo?: { name: string; version: string };
  protocolVersion?: string;
}

export declare class McpHttpClient {
  readonly url: string;
  readonly sessionId: string | null;

  constructor(url: string | URL, options?: McpHttpClientOptions);

  initialize(options?: { signal?: AbortSignal }): Promise<Record<string, unknown> | undefined>;
  listTools(options?: { signal?: AbortSignal }): Promise<McpToolDescriptor[]>;
  callTool(
    name: string,
    args?: Record<string, unknown>,
    options?: { signal?: AbortSignal },
  ): Promise<McpCallResult>;
}

export interface ConnectMcpHttpOptions extends McpHttpClientOptions {
  /** Optional prefix added to every imported tool name (e.g. `"github_"`). */
  prefix?: string;
  /** Optional predicate to select a subset of remote MCP tools. */
  filter?: (tool: McpToolDescriptor) => boolean;
  signal?: AbortSignal;
}

export interface ConnectedMcpServer {
  client: McpHttpClient;
  serverInfo: Record<string, unknown> | undefined;
  tools: ToolDefinition[];
  /** Unregisters all tools imported from this MCP server. */
  disconnect(): void;
}

export declare function connectMcpHttp(
  kestrel: Kestrel,
  url: string | URL,
  options?: ConnectMcpHttpOptions,
): Promise<ConnectedMcpServer>;
