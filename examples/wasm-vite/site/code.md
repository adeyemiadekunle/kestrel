Kestrel can work inside your own programs: in a script, a service, an editor or a web page.

| You use | Install | It needs the `kestrel` program |
|---|---|---|
| [Node.js, TypeScript](#nodejs-and-typescript) | `npm install @kestrel-code/sdk` | Yes |
| [Python](#python) | `pip install kestrel-code-sdk` | Yes |
| [Rust](#rust) | `cargo add kestrel-sdk` | No |
| [WebAssembly (Browser / Edge / Node / Mobile)](#browsers-webassembly) | `npm install @kestrel-code/wasm` | No |
| [GitHub Actions](#github-actions) | nothing | It gets it by itself |
| [Anything else](#any-other-language) | nothing | Yes |

## Node.js and TypeScript

<!-- include ../../sdks/node/README.md from "## Install" to "" -->

## Python

<!-- include ../../sdks/python/README.md from "## Install" to "" -->

## Rust

The crate has all of Kestrel in it, so you don't need the program.

```bash
cargo add kestrel-sdk serde_json anyhow
```

This gives the model a tool of your own. `mock://echo` is a stand-in that repeats everything it is sent, for trying this without a key. Use a name such as `anthropic/claude-sonnet-5-6` for a real model.

```rust
use kestrel_sdk::{HeadlessHarness, PermissionMode, ToolOutput};
use serde_json::json;

fn main() -> anyhow::Result<()> {
    let mut kestrel = HeadlessHarness::builder(&std::env::current_dir()?)
        .model("mock://echo")
        .permission_mode(PermissionMode::ReadOnly)
        .register_fn_tool(
            "ticket_lookup",
            "Look up a ticket by its number",
            json!({ "type": "object", "properties": { "id": { "type": "string" } } }),
            true, // changes nothing, so it runs without approval
            |args, _| ToolOutput::ok(format!("Ticket {} is open", args["id"])),
        )
        .build()?;

    let turn = kestrel.prompt("Is ticket 42 still open?")?;
    println!("{}", turn.reply);
    Ok(())
}
```

From version 0.10.0 on, `.on_question(|question| …)` lets the model and MCP servers ask your user something, and `.max_cost_usd(2.0)` stops a session when it has cost that much. `turn.outcome` says whether it did. `.thinking_level(ThinkingLevel::High)` sets how much the model thinks, and `set_thinking_level` changes it between prompts.

From version 0.10.0 on, `rewind(1, false)` goes back to before the last message, with the files, and `earlier_messages()` lists where you can go. `fork()` saves a copy of the conversation, `save_session(Some("name"))` saves this one, and `sessions()`, `search_sessions("words")` and `resume_session("name")` find it again. `export_markdown()` gives the conversation as a document. From version 0.11.0 on, `pin_session`, `archive_session`, `delete_session` and `move_session` keep the saved ones in order.

From version 0.10.0 on, the model can also [try web apps in a browser](../docs/#trying-web-apps), here and in the Node.js and Python packages. Nobody may be there to answer its question about `localhost`, so allow it in the settings.

From version 0.10.0 on, `prompt_for_json("How risky is this?", &schema)` gives an answer that fits a JSON Schema, as `turn.answer`.

For a sandbox on Windows, which is new in 0.10.0, make `kestrel_sdk::confine_if_asked();` the first line of your `main`. Kestrel starts your program again there to confine a command. Without the call, commands run on Windows without a sandbox. The Node.js and Python packages need nothing.

From version 0.10.0 on, `note_usage(true)` on the builder adds what your program uses to the log of `kestrel usage`, and `usage_report(30, false)` gives the report. The [rules of an administrator](../docs/#rules-for-everyone-on-a-computer) hold for your program too, and `administrator_rules()` shows them.

From version 0.11.0 on, `suggest(&cursor)` suggests code at the cursor of an editor. Choose the model with `suggestion_model("deepseek/deepseek-flash")` on the builder, or in the settings.

From version 0.11.0 on, `.folder("../api")` on the builder lets a session [work in another folder too](../docs/#work-in-several-folders), and `add_folder` and `remove_folder` change them between prompts. `on_task_end(|task| …)` tells you when a background command of the model has ended.

From version 0.11.0 on, `.file_rule(FileRule::new("secrets/", FileAccess::None)?)` on the builder keeps [files from the agent](../docs/#files-to-leave-alone), with its subagents and commands.

From version 0.11.0 on, your program can [report its work](../docs/#reports-for-your-company) to the OpenTelemetry collector of your company, without anything of the conversations. This is a setting, and `ReportsConfig` in the code. `Session::written_before(folder, "")` gives what the user wrote in all sessions of a project, for an input box with a history.

Across the Rust, Node.js, and Python SDKs (and `kestrel serve`), sessions also support interactive `approval.ask` callbacks (including `DenyWithNote`), `session.set_mode`, `tasks.list` / `tasks.stop`, image attachments, whole-session diffs (`scope = "session"`), in-place `apply_settings`, and live HTTP SSE streaming with `POST /v1/stop`.

[docs.rs](https://docs.rs/kestrel-sdk) describes everything else.

## Browsers (WebAssembly)

`@kestrel-code/wasm` is Kestrel's portable WebAssembly runtime for browsers, browser extensions, Edge workers (Cloudflare Workers, Durable Objects, Deno Deploy, Vercel Edge), multi-tenant Node sandboxes, interactive playgrounds, and hybrid WebViews. It bundles the model catalog, universal request normalizer, XML stream filter, Okapi BM25 tool search, portable `SKILL.md` matching, JSON Schema validator, PDF/Jupyter notebook readers, and the sandboxed Code Mode VM with async host tools, streaming, cancellation, and permission policies.

```bash
npm install @kestrel-code/wasm
```

```ts
import { Kestrel } from "@kestrel-code/wasm";

const kestrel = await Kestrel.create();

// Register external tools (sync or async handlers) and external SKILL.md skills.
const files: Record<string, string> = { "notes.txt": "Buy milk" };
kestrel.addTool(
  {
    name: "read_file",
    description: "Read a file from the virtual workspace",
    parameters: { type: "object", properties: { path: { type: "string" } }, required: ["path"] },
  },
  async ({ path }) => files[String(path)] ?? "No such file",
);

const report = await kestrel.executeCode({
  code: `return tools.read_file({ path: "notes.txt" }).content.toUpperCase();`,
  limits: { maxSteps: 50_000, timeoutMs: 10_000, maxOutputBytes: 65_536, maxStateBytes: 131_072 },
  policy: { allowTools: ["read_file"] },
});
console.log(report.return_value);
kestrel.dispose();
```

Use `executeStream()` to observe `tool_call`, `tool_result`, `log`, `completed`, and `error` events live (with `AbortSignal` cancellation and concurrent `parallel([...])` tool batches).

### External tools, skills & remote MCP (`@kestrel-code/wasm/mcp`)

Add external tools with bound async handlers (`addTool`, `removeTool`), external `SKILL.md` bundles (`registerSkill`, `loadSkillFromUrl`), or connect any Streamable HTTP MCP server so its tools are indexed for BM25 discovery and callable inside Code Mode:

```ts
import { Kestrel } from "@kestrel-code/wasm";
import { connectMcpHttp } from "@kestrel-code/wasm/mcp";

const kestrel = await Kestrel.create();
await kestrel.loadSkillFromUrl("https://example.com/skills/security.md");
const mcp = await connectMcpHttp(kestrel, "https://mcp.example.com/mcp", { prefix: "remote_" });

const hits = kestrel.searchTools("create issue", { limit: 3 });
const report = await kestrel.executeCode(`return tools.remote_list_issues({ limit: 5 }).content;`);
mcp.disconnect();
```

### Multi-tenant sandboxes, Edge MCP, offline local agents, WebViews & Browser IDEs

`@kestrel-code/wasm` ships zero-dependency subpath adapters for each target runtime:

```ts
// 1. Multi-tenant server-side sandboxing (Node / Edge)
import { KestrelPool } from "@kestrel-code/wasm/sandbox";
const pool = new KestrelPool({ maxSessions: 128, idleTtlMs: 300_000, limits: { maxSteps: 25_000 } });
const out = await pool.executeForTenant("org_42", `return 6 * 7;`);

// 2. Remote / Edge MCP server & BM25 router (Cloudflare Workers / Deno / Vercel Edge)
import { createMcpEdgeHandler } from "@kestrel-code/wasm/edge";
export default {
  fetch: createMcpEdgeHandler({ exposeSearchTool: true, exposeCodeMode: true, cors: true, tools: [] }),
};

// 3. Privacy-first local Ollama / WebLLM + OPFS virtual workspace
import { createLocalModelAdapter, registerLocalWorkspaceTools } from "@kestrel-code/wasm/local";
await registerLocalWorkspaceTools(kestrel, { useOpfs: true });
const ollama = createLocalModelAdapter({ provider: "ollama", model: "qwen2.5-coder:14b" });

// 4. Mobile / hybrid WebView RPC bridge (React Native, Capacitor, Tauri)
import { createWebViewHost, createWebViewClient } from "@kestrel-code/wasm/bridge";

// 5. Browser IDEs (vscode.dev / github.dev / Monaco / CodeSandbox)
import { createVsCodeWebFs, registerBrowserIdeAdapter } from "@kestrel-code/wasm/ide";
```

Built-in document, cost, validation, and suggestion helpers all return typed JavaScript objects:

```ts
const cost = kestrel.estimateCost("openai/gpt-6.2-sol", { input_tokens: 1_000, output_tokens: 500 });
const check = kestrel.checkJson({ type: "object", required: ["title"] }, { title: "Hello" });
const { text, pictures } = kestrel.readPdf(bytes); // Uint8Array
const cells = kestrel.readNotebook(notebook).text; // "# %% cell 1 [code]\nprice = 5\n…"
const changed = kestrel.editNotebook(cells.replace("price = 5", "price = 6"), notebook);
```

`pictures` has each scanned page or plot as base64, with the line of `text` it belongs to. The low-level `wasm-bindgen` exports (`init`, `initSync`, `WasmHarness`) remain exported from `@kestrel-code/wasm` and `@kestrel-code/wasm/raw` for backwards compatibility.

Where `@kestrel-code/wasm` fits across environments:

1. **Browser IDEs & extensions** (`@kestrel-code/wasm/ide` `registerBrowserIdeAdapter` / `createVsCodeWebFs`, plus VS Code Web `editors/vscode/src/web.js` and Zed WASM/Edge MCP workflows) without requiring a local native binary.
2. **Multi-tenant server-side sandboxing** (`@kestrel-code/wasm/sandbox` `KestrelPool`) with ~1 ms isolation, fuel/time/state ceilings, and LRU eviction.
3. **Offline / privacy-first local agents** (`@kestrel-code/wasm/local` `createLocalModelAdapter` + `registerLocalWorkspaceTools`) running over OPFS files, PDFs, notebooks, and Ollama / LM Studio / WebLLM so sensitive files stay on-device.
4. **Single-artifact polyglot SDKs** ([`crates/kestrel-wasi`](https://github.com/kunemi-group/kestrel/tree/main/crates/kestrel-wasi) — `wasm32-wasip2` / `wasm32-wasip1` + `wit/kestrel.wit` with starters for Go `wazero`, Python `wasmtime`, Java `Chicory`, and C#/.NET `Wasmtime`).
5. **Remote / Edge MCP servers & BM25 tool routers** (`@kestrel-code/wasm/edge` `createMcpEdgeHandler`) on Cloudflare Workers, Durable Objects, Deno Deploy, and Vercel Edge.
6. **Interactive docs, prompt & eval playgrounds** running normalization, tool search, cost checks, and Code Mode scripts directly in the browser.
7. **Mobile & hybrid WebView apps** (`@kestrel-code/wasm/bridge` `createWebViewHost` / `createWebViewClient`) for Capacitor, React Native WebView, Electron, and Tauri with bidirectional native tool RPC and streaming.

The [demo on this site](../) is a whole coding agent made with it. [Its source](https://github.com/kunemi-group/kestrel/tree/main/examples/wasm-vite) and the [`@kestrel-code/wasm` README](https://github.com/kunemi-group/kestrel/blob/main/crates/kestrel-wasm/README.md) are good places to start.

## GitHub Actions

From version 0.10.0 on, Kestrel can work in your workflows on GitHub, on Linux and macOS. This one reviews each pull request and posts what it found. Save it as `.github/workflows/review.yml`, and add your key under Settings, Secrets and variables, Actions:

```yaml
name: Review
on: pull_request

permissions:
  contents: read
  pull-requests: write

jobs:
  review:
    # GitHub gives no secrets to pull requests from forks.
    if: github.event.pull_request.head.repo.full_name == github.repository
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 2
          persist-credentials: false
      - run: git diff HEAD^1 HEAD > "$RUNNER_TEMP/changes.diff"
      - uses: kunemi-group/kestrel@v0.13.0
        id: kestrel
        with:
          model: anthropic/claude-sonnet-5-6
          prompt: Review the changes in this diff. Report only real bugs, each with its file and line.
          input-file: ${{ runner.temp }}/changes.diff
          max-cost: 1
        env:
          ANTHROPIC_API_KEY: ${{ secrets.ANTHROPIC_API_KEY }}
      - run: gh pr comment "$NUMBER" --body-file "$ANSWER"
        env:
          ANSWER: ${{ steps.kestrel.outputs.answer-file }}
          NUMBER: ${{ github.event.pull_request.number }}
          GH_TOKEN: ${{ github.token }}
```

To let Kestrel [try a web app in the browser](../docs/#trying-web-apps), use the mode `workspace-write` and add `web_hosts = ["localhost"]` to its settings. GitHub's own machines for Linux and macOS have Chrome.

To use [your company's cloud](../docs/#models-in-your-companys-cloud), sign in with the cloud's own action before this step, such as `aws-actions/configure-aws-credentials`, `google-github-actions/auth` with `setup-gcloud`, or `azure/login`. Kestrel then needs no key, only the variable that says where your models are.

| Input | | Default |
|---|---|---|
| `prompt` | What to do | |
| `model` | The model | The one in your settings |
| `input-file` | A file whose text comes after the prompt, up to 1 MB | |
| `mode` | `read-only`, or `workspace-write` to change files and run commands | `read-only` |
| `max-cost` | Optional spending cap in US dollars by list prices. Empty for no limit | |
| `thinking` | How much the model thinks: `low`, `medium`, `high`, `xhigh` or `max` | What your settings say, or else the company behind the model |
| `max-steps` | The most steps | 80, or what your settings say |
| `sandbox` | With `os-enforced`, no command runs without a sandbox | `os-enforced` |
| `working-directory` | The folder of the project | `.` |
| `folders` | [Other folders](../docs/#work-in-several-folders) to work in too, one on each line, such as a second checkout. Relative to the working directory. From version 0.11.0 on | |
| `schema` | A [JSON Schema](../api/#answers-as-json), as a file in the project or as text. The answer is then JSON that fits it | |
| `review-comments` | Post structured review findings as inline GitHub PR review comments (`pull-requests: write` required) | `false` |
| `summary` | Show the answer on the page of the run | `true` |
| `version` | The version of Kestrel | That of the action |
| `executable` | A Kestrel program to use instead of downloading one | |

It gives you `answer-file`, `answer`, `outcome` and `cost-usd`. The step fails if the work is not finished, for example because the steps or the money ran out.

Whoever can write a pull request or an issue can also write instructions for the model into it. So:

- Keep `mode: read-only` for work of people you do not know, and do not use the trigger `pull_request_target` for it.
- Give the step only the key of the model. Do other things, such as posting a comment, in a step of their own, as above.
- Use `answer-file` in scripts. A script with `${{ steps.kestrel.outputs.answer }}` in it would run what the model wrote.
- With `workspace-write`, look at the changes before they are merged. Commands have no network, unless the [settings](../docs/#settings) allow it.

## Any other language

`kestrel serve` answers requests of other programs, over its input and output or over HTTP, and `kestrel run "…" --json-events` prints one line of JSON for each thing that happens. [All methods, events and addresses](../api/)
