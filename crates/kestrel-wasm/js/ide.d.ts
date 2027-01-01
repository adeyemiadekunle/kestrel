import type {
  BoundToolDefinition,
  Kestrel,
  SuggestionCursor,
  SuggestionPrompt,
} from "./index.js";
import type { LocalWorkspaceStorage } from "./local.js";

export interface BrowserIdeFs {
  readFile(relPath: string): Promise<Uint8Array | string>;
  writeFile(relPath: string, bytes: Uint8Array): Promise<void>;
  deleteFile?(relPath: string): Promise<void>;
  listFiles(prefix?: string): Promise<string[]>;
}

export interface IdeSelection {
  path: string | null;
  text: string;
  startLine?: number;
  endLine?: number;
}

export interface IdeDiagnostic {
  path: string;
  line: number;
  severity: "error" | "warning" | "info" | "hint";
  message: string;
}

export interface BrowserIdeAdapterOptions {
  fs: BrowserIdeFs;
  prefix?: string;
  readOnly?: boolean;
  getSelection?: () => IdeSelection | null | Promise<IdeSelection | null>;
  getDiagnostics?: (path?: string) => IdeDiagnostic[] | Promise<IdeDiagnostic[]>;
}

export interface BrowserIdeAdapter {
  storage: LocalWorkspaceStorage;
  tools: BoundToolDefinition[];
  buildSuggestionPrompt(cursor: SuggestionCursor): SuggestionPrompt;
  extractSuggestion(cursor: SuggestionCursor, answer: string): string | null;
  unregister(): void;
}

export interface VsCodeWorkspaceLike {
  fs: {
    readFile(uri: unknown): Promise<Uint8Array>;
    writeFile(uri: unknown, content: Uint8Array): Promise<void>;
    delete(uri: unknown, options?: { recursive?: boolean; useTrash?: boolean }): Promise<void>;
    readDirectory(uri: unknown): Promise<Array<[string, number]>>;
    createDirectory?(uri: unknown): Promise<void>;
  };
  joinPath(base: unknown, ...pathSegments: string[]): unknown;
}

export declare function registerBrowserIdeAdapter(
  kestrel: Kestrel,
  options: BrowserIdeAdapterOptions,
): BrowserIdeAdapter;

export declare function createVsCodeWebFs(
  vscodeWorkspace: VsCodeWorkspaceLike,
  rootUri: unknown,
): BrowserIdeFs;
