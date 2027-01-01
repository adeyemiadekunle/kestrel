import { KestrelError } from "./index.js";
import { createLocalWorkspaceTools, normalizeSafePath } from "./local.js";

/**
 * Wrap any browser IDE virtual filesystem (`vscode.workspace.fs`, CodeSandbox, StackBlitz,
 * Monaco, Theia) into a {@link import("./local.js").LocalWorkspaceStorage} and register
 * path-confined workspace + editor context tools directly onto `kestrel`.
 *
 * @param {import("./index.js").Kestrel} kestrel
 * @param {object} options
 */
export function registerBrowserIdeAdapter(kestrel, options) {
  const fs = options?.fs;
  if (
    !fs ||
    typeof fs.readFile !== "function" ||
    typeof fs.writeFile !== "function" ||
    typeof fs.listFiles !== "function"
  ) {
    throw new KestrelError(
      "VALIDATION_ERROR",
      "registerBrowserIdeAdapter requires `fs` with readFile, writeFile, and listFiles",
    );
  }

  const encoder = new TextEncoder();
  const decoder = new TextDecoder();

  const storage = {
    async readBytes(rawPath) {
      const clean = normalizeSafePath(rawPath);
      const data = await fs.readFile(clean);
      return data instanceof Uint8Array ? data : encoder.encode(String(data ?? ""));
    },
    async readText(rawPath) {
      const bytes = await this.readBytes(rawPath);
      return decoder.decode(bytes);
    },
    async writeFile(rawPath, content) {
      const clean = normalizeSafePath(rawPath);
      const bytes =
        content instanceof Uint8Array ? content : encoder.encode(String(content ?? ""));
      await fs.writeFile(clean, bytes);
    },
    async deleteFile(rawPath) {
      const clean = normalizeSafePath(rawPath);
      if (typeof fs.deleteFile !== "function") {
        throw new KestrelError("EXECUTION_ERROR", "IDE filesystem does not support deleteFile");
      }
      await fs.deleteFile(clean);
    },
    async listFiles(prefix = "") {
      const cleanPrefix = prefix ? prefix.replace(/\\/g, "/").replace(/^\/+/, "") : "";
      const all = await fs.listFiles(cleanPrefix);
      return [...all].sort();
    },
  };

  const prefix = options.prefix ?? "";
  const tools = createLocalWorkspaceTools(storage, {
    prefix,
    readOnly: options.readOnly,
    kestrel,
  });

  if (typeof options.getSelection === "function") {
    tools.push({
      name: `${prefix}get_editor_selection`,
      kind: "read",
      description: "Read the active editor file path, cursor position, and selected code",
      parameters: { type: "object", properties: {} },
      handler: async () => {
        const sel = await options.getSelection();
        return sel ?? { path: null, text: "" };
      },
    });
  }

  if (typeof options.getDiagnostics === "function") {
    tools.push({
      name: `${prefix}get_diagnostics`,
      kind: "read",
      description: "Read current editor compiler/linter diagnostics for the workspace or a file",
      parameters: {
        type: "object",
        properties: { path: { type: "string", description: "Optional relative file path filter" } },
      },
      handler: async ({ path } = {}) => {
        const clean = path ? normalizeSafePath(String(path)) : undefined;
        return (await options.getDiagnostics(clean)) ?? [];
      },
    });
  }

  for (const tool of tools) {
    kestrel.addTool(tool, tool.handler);
  }

  return {
    storage,
    tools,
    /**
     * Build a cursor completion prompt from the active IDE editor state.
     *
     * @param {{ path?: string, before: string, after: string, others?: Array<{ path: string, text: string }> }} cursor
     */
    buildSuggestionPrompt(cursor) {
      return kestrel.suggestionRequest(cursor);
    },
    /**
     * Extract clean insertable text from a completion model answer.
     */
    extractSuggestion(cursor, answer) {
      return kestrel.readSuggestion(cursor, answer);
    },
    unregister() {
      if (kestrel.disposed) return;
      for (const tool of tools) {
        kestrel.removeTool(tool.name);
      }
    },
  };
}

/**
 * Create an IDE virtual filesystem adapter backed by VS Code's web-safe `vscode.workspace.fs`
 * (works in `vscode.dev`, `github.dev`, and virtual workspaces without `node:fs`).
 *
 * @param {{ fs: any, joinPath: (base: any, ...segs: string[]) => any }} vscodeWorkspace
 * @param {any} rootUri
 */
export function createVsCodeWebFs(vscodeWorkspace, rootUri) {
  const wfs = vscodeWorkspace.fs;
  const joinPath = vscodeWorkspace.joinPath;
  const DIRECTORY_TYPE = 2; // vscode.FileType.Directory

  const resolveUri = (relPath) => {
    const clean = normalizeSafePath(relPath);
    return joinPath(rootUri, ...clean.split("/"));
  };

  return {
    async readFile(relPath) {
      return await wfs.readFile(resolveUri(relPath));
    },
    async writeFile(relPath, bytes) {
      const clean = normalizeSafePath(relPath);
      const parts = clean.split("/");
      parts.pop();
      if (parts.length > 0 && typeof wfs.createDirectory === "function") {
        await wfs.createDirectory(joinPath(rootUri, ...parts));
      }
      await wfs.writeFile(resolveUri(clean), bytes);
    },
    async deleteFile(relPath) {
      await wfs.delete(resolveUri(relPath), { recursive: false, useTrash: false });
    },
    async listFiles(prefix = "") {
      const out = [];
      const skip = new Set([".git", "node_modules", "target", "dist"]);
      async function walk(dirUri, base) {
        const entries = await wfs.readDirectory(dirUri);
        for (const [name, kind] of entries) {
          if (skip.has(name)) continue;
          const rel = base ? `${base}/${name}` : name;
          if ((kind & DIRECTORY_TYPE) !== 0) {
            await walk(joinPath(dirUri, name), rel);
          } else if (!prefix || rel.startsWith(prefix)) {
            out.push(rel);
          }
        }
      }
      await walk(rootUri, "");
      return out.sort();
    },
  };
}
