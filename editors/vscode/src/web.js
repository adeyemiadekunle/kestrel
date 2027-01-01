"use strict";

/**
 * VS Code for the Web (`vscode.dev` / `github.dev`) entrypoint for Kestrel.
 *
 * Uses zero Node.js APIs (`child_process` / `node:fs` are unavailable in browser extension hosts).
 * Pairs `vscode.workspace.fs` with `@kestrel-code/wasm` (loaded lazily when configured or available)
 * so virtual workspaces can run BM25 tool search, Code Mode scripts, and inline suggestions in-browser.
 */

const DIRECTORY_TYPE = 2; // vscode.FileType.Directory

function normalizeRelPath(rawPath) {
  if (typeof rawPath !== "string" || rawPath.trim().length === 0) {
    throw new Error("Path must be a non-empty string");
  }
  const normalized = rawPath.replace(/\\/g, "/").replace(/^\/+/, "");
  const parts = normalized.split("/").filter((s) => s.length > 0 && s !== ".");
  if (parts.length === 0 || parts.includes("..")) {
    throw new Error(`Unsafe workspace path: ${rawPath}`);
  }
  return parts.join("/");
}

/**
 * Create a web-safe virtual filesystem wrapper around `vscode.workspace.fs`.
 *
 * @param {typeof import("vscode")} vscode
 * @param {import("vscode").Uri} rootUri
 */
function createWebWorkspaceFs(vscode, rootUri) {
  const wfs = vscode.workspace.fs;
  const joinPath = vscode.Uri.joinPath;
  const resolveUri = (relPath) => joinPath(rootUri, ...normalizeRelPath(relPath).split("/"));

  return {
    async readFile(relPath) {
      return await wfs.readFile(resolveUri(relPath));
    },
    async writeFile(relPath, bytes) {
      const clean = normalizeRelPath(relPath);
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

/**
 * Activate Kestrel in a VS Code Web extension host (`vscode.dev` / `github.dev`).
 *
 * @param {import("vscode").ExtensionContext} context
 * @param {{ vscode?: any, wasmLoader?: () => Promise<any> }} [deps]
 */
function activate(context, deps = {}) {
  // eslint-disable-next-line global-require
  const vscode = deps.vscode ?? require("vscode");
  let activeKestrel = null;
  let activeIde = null;

  async function ensureWasmRuntime() {
    if (activeKestrel && !activeKestrel.disposed) {
      return { kestrel: activeKestrel, ide: activeIde };
    }
    const loadWasm =
      deps.wasmLoader ??
      (async () => {
        const mod = await import("@kestrel-code/wasm");
        const ideMod = await import("@kestrel-code/wasm/ide");
        return { Kestrel: mod.Kestrel, registerBrowserIdeAdapter: ideMod.registerBrowserIdeAdapter };
      });
    const { Kestrel, registerBrowserIdeAdapter } = await loadWasm();
    const kestrel = await Kestrel.create();
    const folder = vscode.workspace.workspaceFolders?.[0];
    let ide = null;
    if (folder) {
      const fs = createWebWorkspaceFs(vscode, folder.uri);
      ide = registerBrowserIdeAdapter(kestrel, {
        fs,
        getSelection: () => {
          const editor = vscode.window.activeTextEditor;
          if (!editor) return null;
          return {
            path: vscode.workspace.asRelativePath(editor.document.uri, false),
            text: editor.document.getText(editor.selection),
            startLine: editor.selection.start.line + 1,
            endLine: editor.selection.end.line + 1,
          };
        },
      });
    }
    activeKestrel = kestrel;
    activeIde = ide;
    return { kestrel, ide };
  }

  const openCmd = vscode.commands.registerCommand("kestrel.open", async () => {
    try {
      const { kestrel } = await ensureWasmRuntime();
      vscode.window.showInformationMessage(
        `Kestrel WebAssembly runtime ready (${kestrel.listTools().length} workspace tools indexed).`,
      );
    } catch (err) {
      vscode.window.showErrorMessage(
        `Kestrel Web runtime unavailable: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  });

  context.subscriptions.push(openCmd, {
    dispose() {
      activeIde?.unregister?.();
      activeKestrel?.dispose?.();
      activeIde = null;
      activeKestrel = null;
    },
  });

  return { ensureWasmRuntime, createWebWorkspaceFs };
}

function deactivate() {}

module.exports = { activate, deactivate, createWebWorkspaceFs, normalizeRelPath };
