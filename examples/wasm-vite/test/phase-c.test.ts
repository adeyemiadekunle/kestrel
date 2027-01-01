import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { test } from "node:test";
import { Kestrel, KestrelError } from "@kestrel-code/wasm";
import {
  createVsCodeWebFs,
  registerBrowserIdeAdapter,
  type VsCodeWorkspaceLike,
} from "@kestrel-code/wasm/ide";

const wasmBytes = readFileSync(
  createRequire(import.meta.url).resolve("@kestrel-code/wasm/kestrel_wasm_bg.wasm"),
);

function makeMockVsCodeWorkspace(initial: Record<string, string>): {
  workspace: VsCodeWorkspaceLike;
  rootUri: { path: string };
} {
  const encoder = new TextEncoder();
  const store = new Map<string, Uint8Array>();
  for (const [k, v] of Object.entries(initial)) {
    store.set(`/repo/${k}`, encoder.encode(v));
  }
  const toPath = (uri: unknown) => (uri as { path: string }).path;
  const workspace: VsCodeWorkspaceLike = {
    joinPath(base, ...segs) {
      const joined = [toPath(base).replace(/\/+$/, ""), ...segs].join("/");
      return { path: joined };
    },
    fs: {
      async readFile(uri) {
        const bytes = store.get(toPath(uri));
        if (!bytes) throw new Error(`ENOENT: ${toPath(uri)}`);
        return new Uint8Array(bytes);
      },
      async writeFile(uri, content) {
        store.set(toPath(uri), new Uint8Array(content));
      },
      async delete(uri) {
        store.delete(toPath(uri));
      },
      async createDirectory() {},
      async readDirectory(uri) {
        const prefix = `${toPath(uri).replace(/\/+$/, "")}/`;
        const seen = new Map<string, number>();
        for (const key of store.keys()) {
          if (!key.startsWith(prefix)) continue;
          const rest = key.slice(prefix.length);
          const slash = rest.indexOf("/");
          if (slash === -1) {
            seen.set(rest, 1); // File
          } else {
            seen.set(rest.slice(0, slash), 2); // Directory
          }
        }
        return [...seen.entries()];
      },
    },
  };
  return { workspace, rootUri: { path: "/repo" } };
}

test("registerBrowserIdeAdapter mounts vscode.workspace.fs, selection, diagnostics, and suggestions", async () => {
  const kestrel = await Kestrel.create({ wasm: wasmBytes });
  try {
    const { workspace, rootUri } = makeMockVsCodeWorkspace({
      "src/index.ts": "export const answer = 41;\n",
      "node_modules/ignored/pkg.js": "ignored",
    });
    const fs = createVsCodeWebFs(workspace, rootUri);
    const ide = registerBrowserIdeAdapter(kestrel, {
      fs,
      getSelection: () => ({
        path: "src/index.ts",
        text: "const answer = 41;",
        startLine: 1,
        endLine: 1,
      }),
      getDiagnostics: (path) => [
        {
          path: path ?? "src/index.ts",
          line: 1,
          severity: "warning",
          message: "Expected 42",
        },
      ],
    });

    const report = await kestrel.executeCode(`
      const files = tools.list_files({});
      const sel = JSON.parse(tools.get_editor_selection({}).content);
      const diags = JSON.parse(tools.get_diagnostics({ path: "src/index.ts" }).content);
      tools.edit_file({ path: "src/index.ts", find: "41", replace: "42" });
      const updated = tools.read_file({ path: "src/index.ts" });
      return {
        files: files.content,
        selPath: sel.path,
        diagMsg: diags[0].message,
        updated: updated.content.trim(),
      };
    `);

    assert.deepEqual(report.return_value, {
      files: "src/index.ts",
      selPath: "src/index.ts",
      diagMsg: "Expected 42",
      updated: "export const answer = 42;",
    });

    // Traversal outside workspace root is rejected with POLICY_DENIED.
    await assert.rejects(
      () => kestrel.executeCode(`return tools.read_file({ path: "../outside.txt" }).content;`),
      (err: unknown) => err instanceof KestrelError && err.code === "POLICY_DENIED",
    );

    // Inline cursor suggestions work via WASM without a local binary.
    const cursor = { path: "src/index.ts", before: "export const x = ", after: ";\n" };
    const req = ide.buildSuggestionPrompt(cursor);
    assert.equal(req.prompt, "export const x = ");
    assert.equal(ide.extractSuggestion(cursor, "```ts\n99\n```"), "99");

    ide.unregister();
    assert.equal(kestrel.listTools().length, 0);
  } finally {
    kestrel.dispose();
  }
});
