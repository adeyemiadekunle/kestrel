"use strict";

const assert = require("node:assert/strict");
const { test } = require("node:test");
const { activate, createWebWorkspaceFs, normalizeRelPath } = require("../src/web.js");

test("normalizeRelPath blocks directory traversal and normalizes slashes", () => {
  assert.equal(normalizeRelPath("/src\\app.ts"), "src/app.ts");
  assert.throws(() => normalizeRelPath("../secret.env"), /Unsafe workspace path/);
  assert.throws(() => normalizeRelPath(""), /non-empty string/);
});

test("VS Code web entrypoint mounts vscode.workspace.fs and activates cleanly", async () => {
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const store = new Map([["/ws/README.md", encoder.encode("# Hello Web")]]);

  const mockVscode = {
    Uri: {
      joinPath(base, ...segs) {
        return { path: [base.path.replace(/\/+$/, ""), ...segs].join("/") };
      },
    },
    workspace: {
      workspaceFolders: [{ uri: { path: "/ws" } }],
      asRelativePath: (uri) => uri.path.replace(/^\/ws\//, ""),
      fs: {
        async readFile(uri) {
          const bytes = store.get(uri.path);
          if (!bytes) throw new Error(`Missing: ${uri.path}`);
          return bytes;
        },
        async writeFile(uri, bytes) {
          store.set(uri.path, new Uint8Array(bytes));
        },
        async delete(uri) {
          store.delete(uri.path);
        },
        async createDirectory() {},
        async readDirectory(uri) {
          const prefix = `${uri.path.replace(/\/+$/, "")}/`;
          const entries = [];
          for (const key of store.keys()) {
            if (key.startsWith(prefix)) {
              entries.push([key.slice(prefix.length), 1]);
            }
          }
          return entries;
        },
      },
    },
    window: {
      activeTextEditor: null,
      showInformationMessage: () => {},
      showErrorMessage: () => {},
    },
    commands: {
      registerCommand(_name, cb) {
        return { dispose() {}, run: cb };
      },
    },
  };

  const fs = createWebWorkspaceFs(mockVscode, { path: "/ws" });
  assert.equal(decoder.decode(await fs.readFile("README.md")), "# Hello Web");
  await fs.writeFile("notes.txt", encoder.encode("web-ok"));
  assert.deepEqual(await fs.listFiles(), ["README.md", "notes.txt"]);
  await fs.deleteFile("notes.txt");
  assert.deepEqual(await fs.listFiles(), ["README.md"]);

  let disposed = false;
  const context = { subscriptions: [] };
  const handle = activate(context, {
    vscode: mockVscode,
    wasmLoader: async () => ({
      Kestrel: {
        async create() {
          return {
            disposed: false,
            listTools: () => [{ name: "read_file" }],
            dispose() {
              disposed = true;
            },
          };
        },
      },
      registerBrowserIdeAdapter: () => ({ unregister() {} }),
    }),
  });

  const { kestrel } = await handle.ensureWasmRuntime();
  assert.equal(kestrel.listTools().length, 1);
  for (const sub of context.subscriptions) sub.dispose();
  assert.equal(disposed, true);
});
