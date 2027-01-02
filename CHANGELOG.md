# Changelog

All notable changes to **Kestrel** (`kestrel`, formerly `coding-agent-harness`) are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.14.1] - 2027-01-02

### Added
- **Known websites**: with `web = true`, Kestrel reads well-known websites about programming without asking, such as docs.rs, GitHub, npm, PyPI and MDN. It still asks about all others, about addresses with a `?`, and before the browser opens one. `known_websites = false` turns this off.
- **Six more skills**: `plan-feature` to ask what is open and agree on a plan before building, `frontend-design` for pages that do not look generic, `simplify-code` to clean up recent changes without changing what they do, `writing-docs` for a README, a guide or a proposal, `mcp-server` to build an MCP server, and `project-instructions` to check and improve `AGENTS.md`. A skill of yours with the same name replaces one.
- **Skills of others**: `kestrel skill install <source>` adds skills from a folder, `owner/repo` on GitHub or another Git address, and `kestrel skill remove` deletes one. Skills made for Claude Code work too.
- **GitLab**: Kestrel opens merge requests with GitLab's program `glab`, and `/review` and `/ci` work there too. `glab` gets `GITLAB_TOKEN` when you allow it to use the network, as `gh` does with its own. A sign-in with `glab auth login` is renewed before it runs out, which the sandbox prevented.
- **Kestrel Desktop** has its own page on the [website](https://kunemi-group.github.io/kestrel/desktop/): installing it, a first task, sessions, permissions, settings and shortcuts.

### Changed
- **Code review** also looks for failures that nobody would notice, such as errors that are caught and dropped.
- **Commands that fail without a network**: Kestrel itself asks whether to run them again with one. Before, this depended on the model, which sometimes gave up instead. If you say no, it does not ask again for that command in the session. A command that changed files, or does something that must not happen twice, such as `git commit -m x && git push`, is still left to the model.
- **Commands that open a port, on a Mac**: Kestrel asks whether that one command may use the ports of this computer, without the internet. `sandbox_localhost = true` still allows it for all commands.
- **A saved rule with network access** now gives a command the network from the start. Before, it only saved the question, and the command still failed if the model did not ask for the network.
- **Background commands that fail without a network or a port**: Kestrel asks about them too, if they fail within the first seconds, and starts them again. If one fails later, the model is told why.

### Fixed
- **The website gave an old Kestrel Desktop**: its download buttons led to version 0.2.2. They now follow the newest release.
- **Skills with a long description**: the model sees all of it, and no longer only the first 240 characters, which often left out when to use the skill. With many skills, long ones are still shortened.
- **Skills made for Claude Code** in any folder, also from `kestrel skill install` or a plugin: the model is told what the tools they name are called here. Before, that was so only in the folders `.claude` and `.agents`.
- **Installing a plugin made for Claude Code** says that Kestrel can only add the skills in it, and how.
- **Your own tools**: what the model gives a tool can no longer become a part of the command around it, such as with one argument that names another, or inside of `"{{quotes}}"`. In `http_url`, arguments cannot lead to another address.
- **Rules that forbid a command, or ask about it** now also find it in loops and conditions, such as `for … do git push`, after `eval`, and before `>`.
- **Hooks with a `matcher` that is not a valid pattern**: Kestrel tells you. With `required = true`, nothing runs until it is corrected. Before, such a hook never ran, without a word.
- **File rules for `task_start`** also look at the folder that the command runs in.

## [0.14.0] - 2027-01-01

### Added
- **Sign In in VS Code**: the menu of the chat has it for all providers. ChatGPT opens in the browser, and a key for the others goes into a hidden field, is checked, and is saved where your computer keeps passwords. Kestrel then uses a model of that provider, so you can start at once. `kestrel auth list --json` gives the list to other editors.
- **Accept edits**: the new mode `accept-edits` changes files in the project without asking, and asks before everything else, such as a command. The apps now call `interactive` Manual and `workspace-write` Auto, and the settings, `--mode` and `/mode` understand `manual` and `auto` too. The help and the editors no longer list `read-only`, which still works. So do the SDKs for Node.js, Python and Rust. `@kestrel-code/wasm` has the same modes: set `policy.mode`, answer in `policy.approve`, and say what your own tools do with `kind`.
- **Interactive Browser Demo Website Upgrade (`examples/wasm-vite`)**: refreshed the Kestrel website and live browser playground with an animated hero CLI preview (`src/hero-preview.ts`), OS quick-install switcher, live Virtual Workspace Inspector (`Files` + `Diff` + `Run ./test.sh`) synced beside the in-browser terminal, interactive sandbox permission-mode preview, zero-dependency syntax highlighting (`src/highlight.ts`) across the homepage and docs subpages, sticky TOC scroll-spy, responsive mobile navigation, theme-aware screenshots, `/api/` route proxy fix, and direct `Kestrel.create({ wasm })` SDK integration in `src/main.ts`.
- **Single-artifact polyglot WASI runtime (`crates/kestrel-wasi`)**: added the `kestrel-wasi` crate (a WASI command for `wasm32-wasip2` / `wasm32-wasip1`, with a draft WIT interface in `wit/kestrel.wit` that it does not export yet) exposing Kestrel's portable core and sandboxed Code Mode VM over NDJSON-RPC 2.0 stdio with bidirectional `host.call_tool` callbacks, `scripts/build-wasi.sh`, CI `wasm32-wasip2` build verification, and zero-FFI host starters for Go (`wazero`), Python (`wasmtime`), C#/.NET (`Wasmtime`), and Java (`Chicory`).
- **Browser IDE WASM runtime (`@kestrel-code/wasm/ide`, Zed WASM/Edge docs) & SDK/website examples**: added `registerBrowserIdeAdapter` and `createVsCodeWebFs` in `@kestrel-code/wasm/ide`, added a prototype of a VS Code Web entrypoint (`editors/vscode/src/web.js`, not part of the extension yet), updated Zed remote Edge MCP/WASM documentation (`editors/zed/README.md`), and refreshed WebAssembly and multi-SDK examples across `README.md`, `sdks/node/README.md`, `sdks/python/README.md`, `crates/kestrel-wasm/README.md`, and the live demo website (`examples/wasm-vite/index.html`, `examples/wasm-vite/site/code.md`).
- **Offline local/OPFS & Mobile WebView WASM adapters (`@kestrel-code/wasm/local`, `@kestrel-code/wasm/bridge`)**: added `createLocalModelAdapter` (Ollama NDJSON, local OpenAI-compatible SSE, and in-browser WebLLM), path-confined OPFS/memory workspace tools (`registerLocalWorkspaceTools` with automatic `.pdf` and `.ipynb` extraction), and bidirectional `postMessage` JSON-RPC bridges (`createWebViewHost`, `createWebViewClient`, `createMemoryBridgePair`) supporting native mobile/desktop tool callbacks, streaming events, and mid-flight `AbortSignal` cancellation for React Native WebView, Capacitor, Electron, and Tauri.
- **TypeScript-first `@kestrel-code/wasm` SDK with async host tools, streaming, cancellation, sandbox policies, external MCP/skills, multi-tenant pooling, and Edge MCP routing**: added the typed `Kestrel` runtime and `KestrelError` class in `crates/kestrel-wasm/js/` (while keeping `init`, `initSync`, and `WasmHarness` re-exported for full backwards compatibility), backed by an uncatchable suspend/replay bridge (`kestrel_core::vm::vm_abort`, `WasmHarness::execute_code_with_options`, `WasmHarness::reset_vm_state`, `upsert_tool`, `remove_tool`, `list_tools`, `remove_skill`) supporting async tool handlers, bound incremental tools (`addTool`/`removeTool`/`listTools`), external URL/batch skills (`registerSkills`/`removeSkill`/`loadSkillFromUrl`), concurrent `parallel([...])` tool batches, `executeStream()` async iteration, `AbortSignal` cancellation, `maxSteps`/`maxToolCalls`/`maxOutputBytes`/`timeoutMs`/`maxStateBytes` enforcement with transactional `state`, tool policies (`allowTools`, `denyTools`, `beforeToolCall`), subpath adapters `@kestrel-code/wasm/mcp` (`McpHttpClient`, `connectMcpHttp`), `@kestrel-code/wasm/sandbox` (`KestrelPool`), and `@kestrel-code/wasm/edge` (`createMcpEdgeHandler`), plus updated docs in `crates/kestrel-wasm/README.md` and `examples/wasm-vite/site/code.md`.
- **One-command Zed & JetBrains ACP installer (`kestrel acp install|uninstall|status`) & editor packages**: added `kestrel acp install zed|jetbrains|all` (which leaves comments and everything else in `settings.json` as they are, and `--idea-mcp` for JetBrains IDE MCP tools), `kestrel acp uninstall`, and `kestrel acp status` in `src/acp_setup.rs`, plus ready-to-use manifests and guides under `editors/zed/`, `editors/jetbrains/`, and `editors/acp-registry/agent.json`.
- **Multi-language LSP & `repo_map` symbol extraction**: expanded built-in lazy LSP server registry to 17 languages (`src/intel/lsp.rs`) and added multi-language symbol extraction across backend, frontend, systems, JVM, mobile, and scripting languages in `src/intel/repo_map.rs`.
- **Sequential multi-question `ask_user` interviews**: `ask_user` now accepts `questions: [{ question, options }]` (1–6 sequential prompts) and returns both the question text and user answer (`Question: ...` / `The user answered: ...`) across CLI, ACP, VS Code, and Desktop.
- **Events of nested subagents say which one started them**: `parent` in the `subagent` events of `--json-events`, the servers and the SDKs. It is absent for those that the main agent started.

### Changed
- **Saved keys on a Mac** are now all in one entry of the Keychain. After an update, macOS asks for it once, and no longer for each key. Each key that is there already is moved when it is needed, for which macOS asks one last time. If you say no, it does not ask again for any of them until you send a message, or sign in to or check an MCP server. Older versions of Kestrel cannot read keys that were moved, so update the terminal version and the desktop app together.
- **An API key for OpenAI and a sign-in with ChatGPT** can both be saved, and the one chosen last is used. `kestrel auth use chatgpt` and `kestrel auth use openai` switch between them, and **Sign In** in VS Code does too. A key was always used first, and is billed.
- **The lists of models** show what you can use, in the terminal, in editors, in `kestrel models`, and in the SDKs (`models.list`, `list_models`): the models that your providers say your account has, with the recommended ones first. Left out are models that do not suit coding, such as those for sound and pictures, models that are retired or soon will be, those older than 18 months, and dated copies. You can still name them. `kestrel models --all`, and `all` in the SDKs, list each that Kestrel knows. ChatGPT does not tell which models an account has, so there a model goes away once it was refused.
- **The first sign-in** with `kestrel auth login` now also chooses a model, if you have none yet. `--default` does so for later ones.
- **Collapsed interleaved streaming across CLI, ACP (Zed / JetBrains), and VS Code**:
  - **CLI (`TerminalEventSink`)**: interactive TTY sessions now collapse tool and subagent noise into quiet interleaved work summary lines (`Worked for 1m 5s · 2/4 steps · 2 files changed`) between assistant summaries while keeping immediate `[err]` alerts and preserving verbose `[tool]` logs for non-TTY/CI runs.
  - **ACP (`src/acp.rs` for Zed, JetBrains IDEs, and VS Code)**: hides bulky raw read/search tool dumps (`read_file`, `list_dir`, `glob_files`, `grep_search`, `repo_map`) on success while preserving native edit diffs and clickable line-accurate `locations` (`start_line` / matched `edit_file` lines); skips duplicate `task_plan` tool cards (including in subagents) in favor of native ACP `plan` updates; formats multi-question `ask_user` titles with `Question N/M:` progress prefixes and `_meta.kestrel.step` metadata, emits per-question `tool_call_update` Q&A summaries, and strips `(Recommended) ` prefixes from returned choices; and attaches `_meta.kestrel.tool` / `_meta.kestrel.durationMs` on tool lifecycle updates.
  - **VS Code Chat UI (`editors/vscode`)**: upgraded the webview with collapsed `Worked for … ›` work groups interleaved with assistant summaries, inline `N/M steps` plan toggles, animated Kestrel bird working indicators, collapsed per-turn `N files changed +A -R` cards with pill-rounded **Review** diff triggers and one-click turn-footer **Undo**, numbered `ChoicePromptCard` prompts with `(Recommended)` pills, `1 of N` multi-question step badges, inline custom answer inputs, and `1`–`9` keyboard shortcuts, collapsible **Backgrounds** and **Queued Messages** stacks (with send-now/edit/remove actions), clickable inline `file:line` references, and zero-dependency syntax highlighting.
- **`--fallback-model` also steps in when the provider refuses the key (401) or no longer has the model (404)**. Before, the turn ended with an error.
- **Chats in VS Code begin in Manual**, where Kestrel asks before it changes a file or runs a command. They began in Auto. A mode that you choose stays with the chat, and `default_mode` in your own settings, or `--mode` in `kestrel.arguments`, still counts for all chats.
- **Earlier chats show their steps again in editors (VS Code, Zed, JetBrains)**: what Kestrel did and changed, and not only what was said. In VS Code, **Undo** is there only if the last turn can still be undone.
- **Words for steps in editors**: one that is over says “Edited a.txt” and no longer “Editing a.txt”.
- **Questions in VS Code** are one quiet list with a line below it for your own words, like in the desktop app. The message field is a single line meanwhile. While Kestrel asks for your approval, a number marks a row and Enter confirms it, so that a message that begins with a number allows nothing.
- **Selected code in VS Code**: its file and lines now show in the message box by themselves, and the code goes with your next message, unless you remove it there. Code of files that hold keys, such as `.env`, or that are not in the project only goes if you add it yourself.
- **Copy and go back in VS Code**: both are below each of your messages. Going back takes the message into the field again, to change it, and can undo what Kestrel did to files since then. The chat as it was stays as a copy.
- **Menus in VS Code**: a long list of models has a field to search in, companies have their usual names, and the levels of thinking are written like the modes. The list of files to add leaves out what Kestrel keeps for itself, and hidden files come last.

### Security
- **Sandbox in WSL**: commands in the sandbox could start programs of Windows, which run outside of it, and read hidden keys and reach the desktop's sockets through `/mnt/wslg`. Neither works any more. Commands that need a program of Windows, such as Git with the Git Credential Manager, need `sandbox_windows_programs = true` in your own settings, which holds for commands that you let use the network. Or run them yourself, with `!` before them.

### Fixed
- **GPT-5 models with an OpenAI key** use the thinking level that you choose. GPT-5.4 and 5.5 ignored it, and GPT-5.6 refused every request. Kestrel now uses OpenAI's Responses API for them, as for GPT-6.
- **Signing in with ChatGPT** now works for requests. OpenAI refused each one with “Store must be set to false”. If your account does not offer a model, Kestrel says so in one sentence.
- **The top line in the terminal** fits into the window, so the cost is no longer cut off.
- **The model of a chat in VS Code** stays when the chat is opened again after a restart. It went back to the default model.
- **Commands on Windows with a `known_hosts` of OpenSSH**: every command failed with “Access is denied. (os error 5)” if the user may change `.ssh\known_hosts` but has no full control over it. Now they run. If the sandbox cannot close another file, the message names it.
- **Not enough credit**: the message is now only “Not enough credit at openrouter for this request.”, also when some credit is left. It said that there was none, and repeated the whole answer of the provider.
- **Slow first command on Windows**: while the sandbox gets a large project ready, Kestrel says so (`preparing_sandbox` in the `status` events).
- **Time of tool calls**: `duration_ms` no longer includes the time in which Kestrel waited for your approval or answer.
- **Stop on Windows**: a model on your computer, or at an address that starts with `http://`, sometimes worked on after you had stopped it. Kestrel now always closes the connection. `kestrel serve` and the browser no longer rely on a copied connection either, which could fail in the same way.
- **Browser on a slow computer**: Kestrel now gives it 60 seconds to start, and no longer 30. The first start after the computer was turned on could take longer than that.
- **The shell on Windows** is no longer taken from the current folder if `PATH` has an empty or relative entry.
- **Editors (ACP)**: a mode chosen during a turn that was then stopped no longer replaces the mode chosen after it, such as `read-only`.
- **`write_file`**: a file that you save while Kestrel asks about it is no longer overwritten.
- **Claude**: the cost of writing to the cache is counted in full when replies are streamed, so `/usage` and `--max-cost` are right.
- **Editor settings keep their comments (`kestrel acp install|uninstall`)**: only Kestrel's own entry is changed; comments, order and formatting stay, as do additions to the entry such as `env`. Settings that cannot be edited safely are left alone.
- **Background commands in VS Code**: the end of a command now counts for that command and not for the newest one, and it failed only if its exit code says so. `_kestrel/task_ended` has new `taskId` and `exitCode` fields.
- **VS Code chat**: an update builds only what changed again, so a selection and the focus stay while a reply comes in, and **Review** shows all files of a turn in one editor.
- **Work summary of the CLI**: counts files changed with `apply_patch`.
- **`@kestrel-code/wasm`**: direct `tools/call` requests of the Edge handler follow the policy of the `Kestrel` instance too (`checkToolPolicy`); scripts that overlap on one instance do not repeat tool calls; `KestrelPool` never evicts a sandbox that runs a script (`busy`), and answers `LIMIT_EXCEEDED` if all do; streamed WebLLM tool calls are not lost; and `readPdf` works over a bridge with `serializeJson`.
- **`kestrel-wasi`**: requests sent while a script waits for a tool are answered afterwards, instead of being taken for the answer of the tool.
- **Refused and empty answers**: a reply that the provider refused or filtered no longer counts as finished work, and its tool calls are not run. An empty reply is asked for once more. If there is still no answer, `kestrel run` exits with code 3 and the outcome is `no_answer`.
- **Spending limit**: a complete answer that crosses the limit is the answer, and not unfinished work.
- **Subagents**: a failed script of a subagent that explores no longer takes back what another one merged.
- **`apply_patch`**: changes nothing if one of its files cannot be written, and `*** Add File` no longer replaces a file that exists.
- **Code Mode**: gives the results of JavaScript for functions made in a `for` loop, `exec` and `test` with `/g`, `split` with a limit, `startsWith` with a position, `flat(Infinity)`, `typeof`, `undefined`, and `\w`, `\d` and `\b` with letters such as `é`. `JSON.parse` and `JSON.stringify` keep the order of keys and the indentation, so a script that changes one line of a JSON file changes one line. New are `indexOf`, `substring`, `padStart`, `repeat` and others.
- **Background commands**: lose no output when a command moves to the background, and very long lines no longer fill the memory.
- **`kestrel serve --mcp`**: a client can cancel a prompt, and gets an answer to `ping` while one runs. The work ends when nobody can read the answer.
- **`kestrel serve --http`**: a streamed prompt stops when its client goes away. `/health` names the model and the session only with the token.
- **SDKs**: scripts (`execCode`, `exec_code`) and worktrees ask your approval handler; leaving `streamPrompt` or `stream_prompt` early stops the turn; and the HTTP clients return the result of a script that failed instead of throwing.
- **Editors (ACP)**: changing the mode during a turn no longer returns an error. Messages that a stopped turn did not read come back in a new `_kestrel/unsent` notification, and VS Code puts them back into the message field. A command such as `/diff` typed during a turn waits for its end instead of going to the model as text.
- **Merging a worktree**: the message no longer recommends `git checkout`, which can also discard your own changes, and names `/undo` only where it works.
- **Sessions and settings**: resuming the session that is open keeps its messages, and settings saved by two copies of Kestrel at the same time are all kept.
- **`@kestrel-code/wasm`**: the Edge handler answers the event stream request of MCP clients with 405, so that they no longer ask again every second; local models report an error or a lost connection in the middle of an answer; the MCP client starts a new session when the server has forgotten the old one; and `matchSkillTriggers` has the right type, `string[]`.
- **Small ones**: variables that are not Unicode no longer stop Kestrel, language servers hear the right language of each file, and a message of an MCP server is limited to 64 MB.
- **MCP servers on the web**: a tool call no longer counts as failed if the connection breaks after its whole answer has arrived.
- **Homebrew release step**: no longer fails because `main` is protected. It pushes the new formula to a branch and links to its pull request.
- **Release**: `scripts/build-wasi.sh` is executable, and `scripts/check-versions.sh` also covers the editor packages, the WIT file, and the versions in `edge.js` and `mcp.js`.
- **Windows hidden child console windows (`CREATE_NO_WINDOW`)**: suppressed visible console window flashes on Windows when spawning child processes across `process.rs`, `llm/transport.rs`, `git.rs`, `windows_sandbox.rs`, `plugins.rs`, `clipboard.rs`, and `images.rs`.
- **Enter no longer approves a command that appears while you type** in the full-screen interface. It sends your message, and pressing it again right away does nothing.
- **Characters that need AltGr**, such as `@`, `\`, `{` and `€` on many keyboards, can be typed in the full-screen interface on Windows.
- **Pasted text on Windows** stays in the input of the full-screen interface until you press Enter. Before, each line was sent as a message of its own, a line that starts with `!` ran as a command, `/quit` ended Kestrel, and an empty line could allow what Kestrel had asked.
- **Several lines pasted into `kestrel repl`** are one message on every system. Lines in it that start with `!` or `/` are no commands, and none of them answers a question of Kestrel on its own.
- **Alt codes and more characters on Windows**: Alt+0233 types `é`, and pasted characters such as `€`, `“`, `–` and `✓` no longer get lost.
- **Projects directly under `C:\`**, such as `C:\dev\app`, work with the sandbox if they are yours. Before, every command was refused.
- **The share of cached tokens** is that of the session you switched to, no longer of the one before.
- **PDF files with a font that claims millions of characters** no longer take half a minute and a gigabyte of memory.
- **`stop_sequences` reach Ollama** when set through the Rust API.
- **`kestrel-wasi` goes on after a line that is not valid text** and answers with a parse error, instead of ending.
- **The Java example for `kestrel-wasi`** compiles again with Chicory 1.5.
- **A question and a request in one message**, such as “Why does this fail? Fix it.”: Kestrel makes the change right away. Before, it held the first one back to make sure that you want it, and some models took it for done. Where it still does so, it says more clearly that nothing has changed yet.
- **VS Code**: the word “null” no longer stands beside each “Worked”. The time there includes the time in which the model was thinking, and not the time in which Kestrel waited for you. A change that failed or was denied no longer counts as a changed file.
- **Edits in the terminal** are shown as “Edited” only once they are made. That was there while Kestrel still asked, and stayed when you denied the edit.
- **The names of the modes** in the terminal are the same everywhere: Manual, Accept edits and Auto. Some messages still said `interactive` and `workspace-write`.
- **Saved keys after an update on a Mac**: if macOS wants your permission first, Kestrel says so, and what to do. It said that your password is not correct. Kestrel asks for one key at a time, and if you said no, your next message asks again. The model list does not.
- **Programs with a window on a Mac**: after `kestrel::credentials::let_system_ask()`, macOS can ask for a saved key. Before, it only could by chance, when several keys were read at once. `kestrel::llm::key_problem` says why a saved key could not be read.

## [0.13.0] - 2026-12-29

### Security
- **Workspace config, worktree, and sandbox hardening**: protected `kestrel.toml`, `.kestrel/local.toml`, and `.mcp.json` across workspace trust, policy, macOS Seatbelt, Linux `bwrap`, and Windows AppContainer ACLs; enforced Windows `file_rules` hidden/read-only rules; added `cwd`-aware `check_command_in` and `WorkspacePolicy::for_worktree`; gated worktree merges with `check_merge_target`, `diff-tree`, and strict preset `auto_merge`; prevented untrusted MCP servers from auto-approving via `readOnlyHint`; and tightened macOS Seatbelt `mach-lookup` denials, VS Code `places.js` symlink confinement, MCP stdio secret-env scrubbing, plugin `git clone` safety, and Windows `curl` temp-file handling.

### Added
- **Interactive Plan Mode and automatic post-edit LSP diagnostics**: added first-class read-only Plan Mode (`exit_plan_mode`, `.kestrel/plans/<session>.md`, `/plan [on|off]`) and automatic post-edit LSP diagnostic injection for `write_file`, `edit_file`, and `apply_patch`.
- **HTTP daemon parity, MCP `roots/list`, `/commit`, and single-file undo**: exposed `POST /v1/steer`, `GET /v1/diff`, `POST /v1/undo`, `POST /v1/redo`, `POST /v1/compact`, and `GET /v1/tasks` on `kestrel serve --http`; added MCP `roots/list` workspace root responses; added `/commit`, `session.undo_file`, top-level `kestrel logout`, SDK `diff(scope)` / `undo_file`, async Python `stream_prompt` image support, and Rust `cargo test` scoring in `kestrel eval`.
- **Provider usage-limit recovery guidance**: rate-limit and out-of-credit error messages now tell CLI/TUI users to wait for reset or switch models (`/model` / `--model`) and type `continue` to resume seamlessly from where the turn stopped.

### Changed
- **No default spending limit unless explicitly set**: changed the GitHub Action `max-cost` input default from `5` to empty so Kestrel never imposes a spending limit anywhere unless explicitly configured.
- **Performance and binary size**: added `.env` parse caching, lightweight subagent `AgentHarness::new_child`, `sha2::Sha256` deduplication, `gpt-6+` vision inference, and WASM `opt-level = "z"` size optimization; added crates.io propagation wait to `publish.yml`.

### Fixed
- **Core harness, ACP, VS Code, and TUI reliability**: fixed `/btw` across `kestrel-core`, `AgentHarness`, TUI, JSON-RPC/HTTP, and SDKs; fixed `/review`, `clear_conversation`, and GitHub Action `review-comments` diff-hunk filtering; completed OpenAI / ChatGPT OAuth 2.1 PKCE + Codex backend wiring; fixed timed-out `bash` promotion output handoff & checkpoints, DeepSeek historical `reasoning_content` spend, live `apply_settings` reload, daemon connection caps/panic recovery, `ApplyPatchTool` staleness checks, and `CheckpointManager::drop` cleanup; fixed ACP `take_unsent()`, mid-turn `session/set_mode`, workspace trust + `_kestrel/trust_workspace`, Code Mode `atomic` `vm_state` rollback, proactive `pre_compact`, HTTP malformed JSON/loopback validation, WASM `normalize_request`, and TUI live `ctx:N%`, responsive pickers, modal paste/scroll/cursor, and `KeyEventKind::Repeat`.

## [0.12.1] - 2026-12-28

### Added
- **Sky & Kestrel Visual System for VS Code Chat (`editors/vscode`)**: upgraded the VS Code chat webview with Kestrel's rufous accent, slate tinting, and restrained yellow waiting signal adapted natively to VS Code Light, Dark, and High Contrast themes, with a framed empty-session welcome canvas, structured idea cards, flight-rail tool/thought guides, hover-revealed reply copy buttons, auto-resetting code-copy buttons, elevated composer with warm focus halo, framed queued-message cards, and floating popovers.
- **Daylight-First Open-Source Website Revamp**: redesigned the Kestrel website (`kunemi-group.github.io/kestrel`) with the Sky & Kestrel visual system, floating frosted navigation with Light/Dark theme toggle across all pages, interactive macOS-framed Studio Showcase, and 6-surface interactive quickstart switcher.
- **Zero-Tracking Public Adoption Stats & Refreshed MIT README**: added build-time aggregation of public package and release downloads across GitHub Releases, crates.io, npm, and PyPI with daily automated refresh and zero cookies or browser tracking.

## [0.12.0] - 2026-12-28

### Security
- **Hardened OS sandboxing and credential isolation**: Linux `bwrap` mounts now mask sensitive credential paths (`~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.config/gcloud`, `.env*`, etc.) and isolate IPC/network namespaces when network is off; child commands and untrusted MCP subprocesses scrub ambient API keys and auth tokens; `kestrel doctor` probes Linux `bwrap`/seccomp availability; and child process resource limits (`RLIMIT_NPROC`/`RLIMIT_NOFILE` on Unix, Job Objects on Windows) bound runaway processes.
- **Authenticated loopback suggestions and `keep_out_of_files` parity**: `kestrel serve --http` requires a session bearer token for `/v1/suggest` and `/v1/completions` (wired into VS Code), and inline suggestions honor `keep_out_of_files` / `[[file_rules]]` across target and neighbor buffers.
- **MCP `readOnlyHint` enforcement and command-family permission scopes**: under `workspace-write` policy, MCP tools without `readOnlyHint = true` require explicit user approval, and "always allow" bash rules scope to the specific command family (e.g. `npm test`, `cargo check`) rather than granting blanket `bash:*`.

### Added
- **OpenAI / ChatGPT OAuth 2.1 sign-in**: `kestrel login openai --oauth` (browser PKCE S256) and `kestrel login openai --device-code` (RFC 8628 headless flow) with OS keychain token storage and automatic silent refresh, while keeping Anthropic and Google strictly API-key based.
- **Deny-with-note approvals and Enter-confirmed TUI prompts**: every surface (TUI, ACP, VS Code, HTTP server, and Rust/Node/Python SDKs) supports `DenyWithNote` so users can decline an action and steer the agent in one step, paired with per-command risk badges and a two-step Enter-confirmed TUI approval widget that prevents stray-keystroke permanent grants.
- **Isolated worktree sessions and whole-session diffs**: `kestrel --worktree [NAME]` creates an isolated `.kestrel/worktrees/<name>` session while keeping session history and project trust anchored in the main repository; file tracking is isolated per `session_id`; `/diff all` and `session.diff` (`scope = "session"`) inspect cumulative session changes; and resuming a session summarizes external Git/file edits (`<repo_changed>`).
- **Unified slash commands, mid-turn ACP steering, and live HTTP SSE**: a single `BUILTIN_COMMANDS` registry powers TUI, `kestrel run`, ACP (`kestrel acp`), and SDKs; `_kestrel/steer` delivers mid-turn steering from VS Code; `kestrel serve --http` streams live SSE token/tool events concurrently and exposes `POST /v1/stop`; and `AgentHarness::apply_settings` updates live sessions in place.
- **Subagent `/review`, `/ci`, `/btw`, and GitHub Action inline PR comments**: `/review` runs a read-only code-review subagent, `/ci` inspects GitHub Actions checks, `/btw <question>` answers ephemeral side-questions against the cached prompt prefix without mutating history, and the GitHub Action supports `review-comments: true` for inline PR annotations.
- **Daily/monthly spend caps, local project overrides, and stress benchmarks**: `max_cost_usd_per_day` and `max_cost_usd_per_month` in `kestrel.toml` and `ManagedRules`, gitignored `.kestrel/local.toml` project overrides, `.env`-safe ambient `workspace_digest`, `task_send_input` with automatic background promotion for stalled interactive commands, `--rollback-on-error`, keyboard-navigable `/model`/`/resume`/`/rewind` TUI pickers, inline `+N -M` file edit lines, and `--suite stress` evals with a `< 4,500`-token first-request CI budget guard.

### Changed
- **Tuned turn limits, inline bash output cap, and model pricing**: default `max_steps` increased from `50` to `80`; inline `bash` output capped at `10 KB` / `200 lines` (spilling full logs to disk); adaptive output reserve scales up to `32k` on `>= 200k`-context models; DeepSeek `estimate_cost_usd_at_utc` applies the 50% off-peak UTC discount (`16:30–00:30 UTC`); and `gemini-3.1-pro-preview` pricing reflects `$2/$12` (`$4/$18` above `200k`).
- **Streamlined CLI `--help` and first-run onboarding**: top-level `kestrel --help` highlights everyday workflows with `kestrel login` / `kestrel logout` aliases, interactive `kestrel run` prints a stdin hint after 500ms, missing API keys show an interactive setup guide before network calls, and the website offers first-class Windows downloads and PowerShell install instructions.

### Fixed
- **Compaction, `apply_patch` anchoring, and turn resilience**: post-compaction turns re-inject active files, rules, and plan summary within budget; proactive mid-turn compaction prevents context overflow on large tool outputs; Anthropic prompt-cache prefixes survive micro-compaction; `apply_patch` enforces `@@` hunk headers and rejects ambiguous duplicate context; default worktree merges use `--no-commit` while keeping `.kestrel` skills visible; sandboxed auto-verify runs without raw Python approval prompts; TUI scroll position stays top-anchored during streaming; and poisoned session mutexes recover without crashing.

### Removed
- **Retired legacy configuration bloat**: removed `plan_before_execute` / `planner_model`, dead `.codex` / `.claude` legacy config readers (retaining `~/.agents/skills`), untrusted root `hooks.json` / `tools.json` auto-loading, and undocumented `KESTREL_MAX_STEPS` / `KESTREL_SANDBOX_MODE` environment overrides.

## [0.11.0] - 2026-12-27

### Added
- **Work in several folders in one session**, such as a website and the service behind it: `kestrel --add-dir ../api`, `/add-dir ../api`, or `folders` in your settings. Kestrel reads, searches, changes and checks files there, runs commands, and takes changes back, with the same permissions as in the project. [How it works](README.md#work-in-several-folders).
  - `/add-dir --project ../api` adds it to every session of the project, and `/remove-dir` takes one away. A session has its folders again when you go on with it.
  - Your home folder and folders with keys cannot be added, and a project cannot add any by itself.
  - VS Code uses all folders of the window. `kestrel acp` takes `additionalDirectories` from other editors.
  - Python and Node.js: `folders`. Rust: `folder`, `add_folder` and `remove_folder`. Python has the last two too, and Node.js `addFolder` and `removeFolder`. The GitHub Action: the input `folders`. `kestrel serve`: `--add-dir`.
- **Keep your sessions in order**: pin one to the top of the list, archive it, delete it for good, or move it to another project. [How it works](README.md#keep-sessions-in-order).
  - The terminal has `/pin` and `/archive`, and `kestrel sessions` also has `pin`, `archive`, `archived`, `delete` and `move`. An archived session is no longer in the list, and the next message in it brings it back.
  - VS Code: buttons in the list of earlier chats, to rename, archive and delete them. Other editors can do this too if they support it, as `kestrel acp` takes `session/set_title`, `session/delete`, and the draft of `session/archive`.
  - Python, Node.js and Rust: `pin_session`, `archive_session`, `delete_session` and `move_session`, with the names of each language. `kestrel serve`: `session.pin`, `session.archive`, `session.delete` and `session.move`.
- **A session remembers how much the model should think**, if you chose that for it with `/thinking`, in an editor, or in a program.
- **Five more events for hooks**: `PermissionRequest`, which can allow or refuse something in your place, `PreCompact`, `SubagentFinished`, `TaskFinished` and `SessionEnd`. [All of them, and how to write a hook](README.md#hooks).
  - They work wherever Kestrel does. A hook cannot allow what an administrator wants you to be asked about.
- **Kestrel tells you when a background command has ended**, also while it waits for your next message. In the terminal, you get a notification if you do something else. The model hears of it with your next message, so this costs nothing.
  - VS Code shows it in the chat. The Agent Client Protocol has nothing for it, so Zed and JetBrains IDEs cannot show it.
  - Python: `on_task_end`. Node.js: `onTaskEnd`. Rust: `on_task_end`. `kestrel serve --stdio`: the notification `task.ended`. Over HTTP, nothing can be told between requests.
- **Suggestions while you type.** Kestrel can suggest code at the cursor, with a model that you choose as `suggestion_model` in your settings or with `--suggestion-model`. Without one, nothing is sent. [How to turn them on](README.md#suggestions-while-you-type).
  - It works with models made for it, from DeepSeek, Mistral, Inception, Ollama and llama.cpp, and more slowly with others. It looks at the code around the cursor and at other open files, but not at `.env` files, and hides the keys it knows.
  - `kestrel usage` shows what they cost, and `max_cost_usd` limits them.
  - VS Code: the setting `kestrel.suggestions`. Zed: through `kestrel serve --http`. JetBrains IDEs would need a plugin of their own.
  - `kestrel serve`: `code.suggest`, `POST /v1/suggest`, and `POST /v1/completions` in the format of OpenAI. Python, Node.js and Rust: `suggest`.
  - WebAssembly: `suggestion_request` and `read_suggestion`, as the page itself asks the model. The demo on the website has no editor to show them in.
- **Your own subagents as Markdown files**, in `.kestrel/agents` for a project, in the folder `agents` next to your settings for all of them, or in a plugin. `/agents` lists them. [How to write one](README.md#subagents).
  - They work wherever Kestrel does: in the terminal, editors, `kestrel serve`, the GitHub Action, and the SDKs. `kestrel serve` has `subagents.list` and `GET /v1/subagents`, and Python, Node.js and Rust have `subagents`.
  - Subagents in the settings have two new fields: `description` and `disallowed_tools`.
- **Projects set up for Claude Code work without changes.** Besides `CLAUDE.md` and skills, Kestrel now reads their subagents (`.claude/agents`), commands (`.claude/commands`) and MCP servers (`.mcp.json`). Those that can start programs or change files stay off until you run `kestrel trust`. [What it reads](README.md#projects-set-up-for-claude-code).
  - This also works in all of the packages above.
- **`/compact <what to keep>`** tells Kestrel what the summary of older messages has to keep.
- **`/tokens` shows what fills the context**: tools, tools of MCP servers, instructions, your messages, tool results and more.
  - Both work in the terminal app, `kestrel repl` and editors. `kestrel serve` has `session.compact` and `session.context`. Python and Node.js: `compact` and `context`. Rust: `compact` and `context_parts`.
- **The chat in VS Code shows how much of the context is left**, below the message. Choose it to see what fills the context, and to compact it now, also with what to keep.
  - `kestrel acp` tells every editor how full the context is and what the session cost, in the way of the Agent Client Protocol. Zed, JetBrains IDEs and others decide themselves whether they show it.
- **Answer questions in your own words in VS Code**, and not only with one of the choices. MCP servers can ask you to type something there too, as in the terminal. Zed and JetBrains IDEs only have choices, and the other packages could do it before.
- **Files that Kestrel leaves alone.** Name them as in a `.gitignore`, with `[[file_rules]]` in your settings or in those of a project, or with `kestrel --keep-out secrets/`. Kestrel then neither reads nor changes them, or with `access = "read-only"` only reads them. [How it works, and what it cannot do on Windows](README.md#files-to-leave-alone).
  - The rules hold for all tools, subagents and suggestions, and for commands and language servers in the sandbox. An administrator can set them for everyone on a computer.
  - They work wherever Kestrel does, also in editors. Python: `keep_out`. Node.js: `keepOut`. Rust: `file_rule`. The GitHub Action: the input `keep-out`. `kestrel serve`: `--keep-out`.
  - WebAssembly reads no files, so a page decides itself what it sends.
- **Colours that suit your terminal.** Kestrel asks the terminal for its background and uses darker colours on a light one. `/theme` chooses another: `light`, `dark`, or `light-colorblind` and `dark-colorblind`, which have blue and orange instead of green and red. [How it works](README.md#keys-and-commands).
  - This is for the terminal app and everything else that Kestrel writes to a terminal. The chat in VS Code follows the theme of VS Code, and the other packages show nothing themselves.
- **Your messages from earlier sessions** come back with `↑` in the terminal app, and `Ctrl+R` searches them. They come from the sessions of the project, so nothing more is kept.
  - VS Code: `↑` goes on to the messages of earlier chats and of the terminal. Zed and JetBrains IDEs decide themselves what `↑` does. Rust: `Session::written_before`. In the other packages, your program has the input box.
- **Reports for the systems of your company**, in the format of OpenTelemetry: the models and tools that Kestrel uses, how long they take, whether they fail, and what they cost. They are off until you set an address, and never have a part of a conversation, a command or a path. [How it works](README.md#reports-for-your-company).
  - An administrator can turn them on for everyone on a computer, and Kestrel says so at each start. A project cannot, unless you trust it.
  - They come from wherever Kestrel does its work: the terminal, editors, `kestrel serve`, the GitHub Action, and the Python, Node.js and Rust SDKs. `harness.info` says where they go, as `reports_to`.
  - A page with the WebAssembly package asks the model itself, so it has to report that itself too.
- WebAssembly has only the suggestions of all these, and the demo on the website has none. They read no files on the computer, run no commands, start no subagents, and leave the conversation to the page.

### Changed
- **Kestrel has moved** to [github.com/kunemi-group/kestrel](https://github.com/kunemi-group/kestrel), and its website to [kunemi-group.github.io/kestrel](https://kunemi-group.github.io/kestrel/). The names of the packages stay the same.
  - In workflows with the GitHub Action, write `uses: kunemi-group/kestrel@v0.11.0`.
  - `kestrel update` of version 0.10.0 does not find the new place. Update once with the command for [your way of installing it](README.md#install).
  - `gh attestation verify` works for downloads from this version on. For older ones, compare `SHA256SUMS.txt` on the page of the release.
- A subagent that you have set up never gets more than you gave it. The model could choose another mode or other tools for it before.
- A `thinking_budget_tokens` of 0 asks GPT, Grok and models with the same kind of API not to think at all. It used to ask for a little.
- **The chat in VS Code has a new design.** The message, its files, the mode and the send button are in one box, with the model below it, and all of it fits a narrow panel. Steps take less room, each change is a card with its file, and an empty chat offers ways to start.
  - What Kestrel asks is in the message box, so that it stays in view. It says in plain words what it is about, with the whole command or address below, and the arrow keys go through the answers.
  - It follows the colours of your theme, as before. Other editors have a chat of their own, so nothing changes in Zed and JetBrains IDEs, and neither in the other packages.

### Fixed
- `kestrel update` still finds new versions after the project has moved on GitHub.
- If a certificate is not trusted, Kestrel says what to do in a [company network](README.md#in-a-company-network). It told you to check your connection before.
- `kestrel sessions rename` no longer moves the session to the top of the list, and says so if the session is open elsewhere, where the name got lost.
- The model was never told which subagents are in your settings, so it only used them by chance.
- On Windows, Stop took effect only once the model had answered, if it runs on your computer (Ollama, llama.cpp, LM Studio) or has an address that starts with `http://`. It now works at once, as on macOS and Linux.
  - On all systems, Stop also no longer waits for a server that cannot be reached. This is fixed in all packages, and for custom tools with such an address too. WebAssembly never had it, as the page itself asks the model.
- On Linux, a background command in the sandbox, such as a development server, was ended as soon as Kestrel had answered, and so was a language server.
  - This happened where each answer has a thread of its own, as in editors, and is fixed in all packages. macOS and Windows never had it.
- In Rust, a subagent that a program adds comes before one of the same name in the settings.
- In VS Code, the number on Kestrel's icon stayed there after you had answered its question.
- In VS Code, a new chat sometimes offered no commands after `/`.
- In editors, `/compact` did nothing until half of the context was full. Everywhere, it now says so if there is nothing to compact yet.

## [0.10.0] - 2026-12-26

Kestrel comes to VS Code and GitHub Actions, tries web apps in a real browser, searches the web, and works with models in your company's cloud. Sessions can be named, searched and rewound, and a spending limit stops them in time.

**Before you update:** if you use `web = true` in scripts that nobody watches, name the websites in `web_hosts`, as Kestrel now asks before it opens one. On Windows, saved keys are encrypted, and an older Kestrel cannot use them any more. Programs in Rust need a few changes, which are listed under Changed.

### Added
- **An extension for VS Code**, and editors made from it, with a chat beside your code: approvals, changes that you can compare, selections, files and images, the model and the mode, and earlier chats. [How to install it](README.md#in-your-editor).
  - It uses the Kestrel on your computer, so all of your settings, rules and sessions count there too.
  - It is a package of its own. The terminal, the SDKs, WebAssembly and the demo on the website stay as they are.
- **Rules for everyone on a computer.** An administrator can limit the mode, the sandbox, the cost of a session, models and their addresses, commands, websites, the browser, MCP servers and plugins, in a file that users cannot change. The rules can only make things stricter, and `kestrel doctor` shows them. [How it works](README.md#rules-for-everyone-on-a-computer).
  - They hold wherever Kestrel runs: in the terminal, editors, `kestrel serve`, the GitHub Action, and programs with the Python, Node.js and Rust SDKs. `harness.info` lists them as `administrator_rules`, and so does `administrator_rules()` in Rust.
  - WebAssembly and the demo on the website cannot read files on the computer, so there are none.
- **`kestrel usage` shows what Kestrel has used and cost** in the last 30 days, by model, project and day, with subagents and searches. It comes from a new log on your computer that is sent to nobody. `usage_log = false` turns it off. [How it works](README.md#settings).
  - `/usage` in the terminal app, `kestrel repl` and editors. `usage.report` and `GET /v1/usage` in `kestrel serve`.
  - Python: `usage_report`. Node.js: `usageReport`. Rust: `usage_report`, and `note_usage(true)` to add what your own program uses.
  - WebAssembly keeps no log. `estimate_cost` tells what a reply cost.
- **Answers as JSON for your scripts.** `kestrel run "…" --schema risk.json` prints only JSON that fits your JSON Schema. The model can use its tools first, and corrects an answer that does not fit. It works with every model. [How it works](https://kunemi-group.github.io/kestrel/api/#answers-as-json).
  - Python and Node.js: `schema` in `prompt`, `stream_prompt` or `streamPrompt`, and the HTTP client, with the result in `answer`. Rust: `prompt_for_json` and `TurnResult::answer`.
  - `kestrel serve`: `schema` in `session.prompt`, `POST /v1/prompt` and `agent_prompt`. The GitHub Action: the input `schema`.
  - WebAssembly: `check_json` tells whether a value fits a schema, and what is wrong. Editors have no way to ask for such an answer, and the demo on the website has nobody to give it to.
- **`kestrel update` looks for a newer version** and shows the command to install it. With `update_check = true` in your settings, Kestrel tells you about a new version when you open it in a terminal, and asks GitHub at most once a day. It never installs anything itself. [How it works](README.md#updates).
  - This is for the program in a terminal only. Editors, `kestrel serve`, scripts and the SDKs never look by themselves, as `pip`, `npm` and `cargo` bring their updates. In Python and Node.js, `info` tells the version. WebAssembly and the demo on the website are part of a page.
- **Your shell completes commands, flags, models and MCP servers with Tab**, in zsh, bash, fish and PowerShell: `kestrel completions <shell>`. Homebrew sets it up. [How to turn it on](README.md#complete-commands-with-tab). The other packages have no command line.
- **MCP servers can ask you something while they work**, such as which account to use, or that you sign in on a page. You see which server asks and can always decline. The time you take does not count as time of the tool.
  - It works in the terminal app, `kestrel repl` and `kestrel run` in a terminal. Editors only show choices, so there a server cannot ask you to type something.
  - Your programs get these questions like those of the model, with the new fields `server` and `url`: in Python, Node.js, Rust and `kestrel serve --stdio`.
  - In Rust, `connect_mcp_for(true)` tells the servers that they may ask. WebAssembly and the demo on the website connect to no MCP servers.
- **Kestrel notices when the tools or prompts of an MCP server change**, without a restart. You and the model are told what is new, gone or different. It works wherever Kestrel uses MCP servers.
- **Go back to an earlier message** with `/rewind`, and send it again in other words. Later changes to files are taken back too, unless you say `keep-files`, and the conversation as it was stays as a copy. `/fork` keeps a copy at any time.
- **Sessions have names and can be found**: `/rename <name>`, `/sessions <words>` for what was said, and `/resume` also takes a name. `/export` writes the conversation to a Markdown file. On the command line: `kestrel sessions search`, `rename` and `export`.
  - Editors have `/rewind`, `/fork`, `/rename` and `/export`. They list the sessions themselves.
  - `kestrel serve --stdio`: `session.messages`, `session.rewind`, `session.fork`, `session.save`, `session.list`, `session.resume` and `session.export`.
  - Python and Node.js: `messages`, `rewind`, `fork`, `save`, `sessions`, `resume`, and `export_markdown` or `exportMarkdown`. Rust: `earlier_messages`, `rewind`, `fork`, `save_session`, `sessions`, `search_sessions`, `resume_session` and `export_markdown`.
  - WebAssembly: `export_markdown`. The demo on the website has `/rewind` and `/export`.
- **`!<command>` runs a command yourself**, in the terminal app and in `kestrel repl`. The model sees it and its output with your next message, without the keys that Kestrel knows. Editors have a terminal of their own for this, and the demo on the website had it before, without telling the model.
- **Write a message in your editor** with Ctrl+G or `/edit` in the terminal app, and `/edit` in `kestrel repl`. It opens what `$VISUAL` or `$EDITOR` names.
- **`/init` writes an `AGENTS.md`** with what someone new to the project has to know. It works wherever `/review` does.
- **You choose how much the model thinks**: `low`, `medium`, `high`, `xhigh` or `max`, with `thinking_level` in the settings or in a profile, `--thinking`, or `/thinking` in a session. More takes longer and costs more. A model that does not have a level gets the nearest one below it, and Kestrel tells you.
  - It works with Claude, GPT, Gemini, Grok, OpenRouter, Ollama and others, in the terminal, editors (as a menu, or `/thinking`), the GitHub Action (`thinking`), and in `kestrel serve` as `session.set_thinking`.
  - Python: `thinking` and `set_thinking`. Node.js: `thinking` and `setThinking`. Rust: `thinking_level` and `set_thinking_level`.
  - WebAssembly: `inspect_model` lists the levels of a model as `thinking_levels`, and `normalize_request` takes `thinking_level`. The demo on the website has `/thinking`.
- **Folders can have rules of their own.** The model gets the `AGENTS.md`, `CLAUDE.md` or `KESTREL.md` of a folder in your project when it first opens or changes a file there.
- **`@path` in these files adds another file**, as in Claude Code, also over up to four files in a row. Files outside of your repository are not read, and Kestrel tells you so.
  - Both work wherever Kestrel reads your project: the terminal, editors, `kestrel serve`, the GitHub Action, and the Rust, Python and Node.js SDKs. WebAssembly reads no files, so your page gives the model its instructions.
- **A notification on the desktop** when Kestrel is done or needs an answer while you do something else. It works in the terminal app, `kestrel repl` and `kestrel run`, on macOS, on Linux, and in several terminals also over SSH. On Windows there is only the sound of the terminal, which `kestrel repl` and `kestrel run` make now too. `notify = "bell"` or `"off"` changes that. [How it works](README.md#settings).
  - Editors show their own. Your programs get the event `turn_finished` and the questions. The demo on the website marks its tab.
- **A sandbox on Windows.** Commands and language servers can change files only in your project and in temporary folders, not the settings and hooks of its Git repositories, and cannot read your keys in places such as `~/.ssh`. It needs no administrator, only Git for Windows. [What is different there](README.md#the-sandbox-on-windows).
  - **Commands now ask before they use the network on Windows too**, as on macOS and Linux. Scripts that nobody watches need a rule, such as `kestrel rules add "npm install *" --network`. Most programs have no network until then, but Windows lets some get around that.
  - `sandbox_mode = "env-scrub"` runs commands as before.
  - It works in the terminal, editors, `kestrel serve`, and the Python and Node.js SDKs. A program with the Rust SDK has to call `confine_if_asked()` first in its `main`. WebAssembly runs no commands on a computer.
- With `web = true`, Claude, GPT and Gemini search the web with the search of their own company, so you need no account at Brave. Brave Search stays as an option: for other models, if the company's search fails, or for all searches with `web_search = "brave"`. [How it works](README.md#settings).
  - **This can cost more:** if you have set `web = true`, these models now search for a few cents each time, also if you have a key for Brave. It counts toward `max_cost_usd`. `web_search = "off"` leaves the search out.
  - It works in the terminal, editors, `kestrel serve`, the GitHub Action, and the Rust, Python and Node.js SDKs. WebAssembly has no web tools, as your page brings its own.
  - In Rust, `LlmClient::web_search` searches directly. `ToolContext` has the new field `model`, `Tool` the new method `works_with`, and `WebSearchTool::api_key` is now an `Option`.
- The model can try the web app it works on in a real browser: open it, click, type, take screenshots, use the size of a phone, and read console errors and failed requests. It uses the Chrome, Edge, Chromium or Brave on your computer, without a window and with an empty profile. Pages only reach your project's files, `localhost` if you allow it, and websites you allow. [How it works](README.md#trying-web-apps).
  - It works in the terminal, editors, `kestrel serve`, the GitHub Action, and the Rust, Python and Node.js SDKs. WebAssembly runs inside of a page and can start no program, so it has none.
  - `browser = false` turns it off, and `browser_path` chooses the browser. In Rust, `ToolContext` has the new field `browser`; `ToolContext::new` fills it in.
- Claude, GPT, Gemini and others through your company's account at Amazon Bedrock, Google Vertex AI or Microsoft Azure, such as `bedrock/global.anthropic.claude-sonnet-5-6`, `vertex/gemini-4-neon` and `azure/gpt-6.2-sol`. Kestrel uses your sign-in from `aws`, `gcloud` or `az`, or a key. [How to set it up](README.md#models-in-your-companys-cloud).
  - It works in the terminal, editors, `kestrel serve`, the GitHub Action, and the Rust, Python and Node.js SDKs, without changes to your programs.
  - WebAssembly knows the names, abilities and prices of these models. It connects to no model itself, so your page brings the connection and the sign-in.
- A GitHub Action, `kunemi-group/kestrel`, for workflows on Linux and macOS, such as [reviewing pull requests](https://kunemi-group.github.io/kestrel/code/#github-actions). It only reads unless you allow more, and stops at $5 unless you choose another limit.
- The model can ask you to decide something while it works, such as which of two behaviours you want. You choose an answer, or write your own in the terminal. It works in the terminal app, `kestrel repl`, `kestrel run` in a terminal, editors and your own programs. Without anybody to answer, as in a script, the model does not get this tool.
- A spending limit: `max_cost_usd` in the settings, `--max-cost` or `/limit` stop a session, with its subagents, when it has cost that much. The model is told shortly before, so it can leave the code in a working state. `kestrel run` then ends with code 3, and the `outcome` of `turn_finished` is `spending_limit`.
- Questions and the spending limit in every package:
  - Python and Node.js: `on_question`/`onQuestion`, `max_cost_usd`/`maxCostUsd`, `set_max_cost`/`setMaxCost`, and the `outcome` of a prompt.
  - Rust: `on_question`, `max_cost_usd`, `set_max_cost` and `TurnResult::outcome` in the SDK, and `ApprovalHandler::ask`, `AnswerHandler` and `ChannelApprovalHandler::with_questions` for your own interface.
  - `kestrel serve --stdio`: `questions` in `session.prompt`, the request `question.ask`, and `session.set_max_cost`.
  - WebAssembly: `estimate_cost` tells what a reply cost.
  - The demo on the website: the model can ask you, and `/limit` stops it when an OpenRouter model has cost that much.
- The model can read PDFs: `read_file` gives the text of each page, in any script, and `grep_search` finds text in them if you name them. This happens on your computer and works with every model. A scanned page is shown as a picture, if the model can see pictures. If the fonts of a page don't say which characters they show, Kestrel says so.
- The model works on Jupyter notebooks as cells instead of JSON. It sees the code with its outputs and plots, and can change, add, move and remove cells. The rest of the file stays exactly as it was. When Kestrel asks you to allow a change, you see the cells too.
- PDFs and notebooks work in every package. The Rust, Python and Node.js SDKs, `kestrel serve` and editors need no changes. WebAssembly has `read_pdf`, `read_notebook` and `edit_notebook`, which make the file about 1 MB larger (0.4 MB compressed).
- `/redo` brings back what `/undo` took back last. It works in the terminal app, `kestrel repl`, editors, the Rust and Python SDKs, and as `session.redo` in `kestrel serve`.
- The terminal app keeps every command and script that the model runs in the conversation, also those of subagents. Each shows its start, its result, and the end of its output if it failed. Ctrl+O shows all of them in full. Until now a command was replaced by one line of its output.
- Kestrel can remember what you correct: lasting rules and preferences, for this project or for all of them. It tells you each time it does, and does not save passwords or keys. What you want in all projects, and the newest or most important rules of this one, now reach the model whatever you ask.
- `/memory` shows what Kestrel remembers, and `/memory delete <number>` removes some of it.
- The terminal app lays out the Markdown of replies: headings, lists, tables, code, bold text and links, which show where they lead.
- `/copy` puts the last reply into the clipboard, and `/copy code` its last block of code. Over SSH it asks your terminal to do so.
- `/undo`, `/redo` and `/diff` work after you close Kestrel and go on with a session, for its last 20 turns that changed files. The old contents are kept outside of the project, where commands in the sandbox cannot change them, for 30 days. Programs that use `AgentHarness` can set `undo_dir` for this.
- If the output of a command or of your own tool is too long to show, the model gets the place of a file with all of it, so it can search there instead of running the command again. Kestrel keeps the last 50 in `.kestrel/output/`, without the API keys it knows.
- `copies = 4` lets an MCP server on your computer that can only do one thing at a time run up to four times, so that one slow call no longer holds up the others. It is off by default, as each copy has a memory of its own.
- `/models remove <alias>` works in the terminal app too.
- `kestrel mcp add` and `kestrel mcp remove` change your MCP servers, and `add` tries the new one. A problem with a server shows in the terminal app too.
- `/plan`, `/diff`, `/tokens` and `/mode` work while Kestrel does. `/tasks` lists what runs in the background, and `/tasks stop <number>` ends it.
- The model can wait for a background task to end, and is told when one has.
- `kestrel run` ends with code 3 if the steps ran out. The event `turn_finished` says how the turn ended (`outcome`), what it cost and its session, and the new event `notice` has things you should know.
- New settings for the sandbox: `sandbox_writable` and `sandbox_readable` for folders, and `sandbox_localhost` for tests that start a server on macOS. Only your own settings, or a project that you trust, can have them.
- `long_cache = true` keeps the conversation in Claude's cache for an hour, for work with long pauses.
- `line_numbers = "short"` shows files to the model with fewer tokens, about 11% in a test with this repository. It is off by default, as whole tasks did not get measurably cheaper.
- `required = true` for a hook: if the hook itself fails, the call does not go through.
- `timeout_secs` for MCP servers, and `cached_input_cost_per_m` for models of your own.
- A page with [all methods, events and addresses](https://kunemi-group.github.io/kestrel/api/) of `kestrel serve`, for programs in any language.
- `redo()` in the Node.js SDK.
- `kestrel eval --suite long` has seven tasks for long and unusual work, such as a conversation that is compacted, going on after a restart, and work for subagents. `--jobs` runs several tasks at a time, and `--only` those you name.
- `kestrel eval` gives each run a score, the share of the checks it passed, and shows failed calls, compactions and subagents. `--compare` uses the scores, and also compares time, tokens, cost and steps.
- `NO_COLOR` turns colors off.
- For Rust programs: `ToolContext::new`, `HookConfig::new` and `CompletionResponse::new`, and a `Default` for `ToolDefinition`, `ToolOutput`, `ToolCall`, `ToolResultData`, `LspServerConfig` and `PlanStep`.
- For Rust programs: a `Default` for `McpPromptSpec`, `McpPromptArg`, `OAuthTokenBundle`, `VmToolOutput` and `VmToolSearchHit`, and `ApprovalRequest::new`, `WebFetchTool::new` and `WebSearchTool::new`.
- `handle_jsonrpc_line` of the Rust SDK answers the same requests as `kestrel serve`, except `tools.register`, `session.stop` and `session.steer`. It knew only four of them, and did not expand `/commands`.

### Changed
- `thinking_budget_tokens` now changes how much Claude 4.6 and later think, which it did not before: up to 2,048 is `low`, up to 8,192 `medium`, and more `high`.
- In Rust, `ToolContext` has the new field `folders`, which `ToolContext::new` fills in, `CompletionRequest` the new field `thinking_level`, and `ClientOptions` and `AgentConfig` have both ways to say how much a model thinks.
- The list of suggested models is up to date: new are Gemini 4 Hydrogen, Nemotron 3.5 Lightning, and, with OpenRouter, GLM 5.4, a free GLM 5.3, Kimi K3.1 Pro, Qwen4 Max, MiniMax M4 and Mistral Large 4.
- When a long conversation has to be summarized, Kestrel asks for the summary inside of it if that is cheaper, as most providers charge much less for what they have in their cache. The model then also sees all of the conversation, not a shortened text. `cached_summaries = false` turns it off.
- **Instructions for the model count from the whole repository**: if you start in a subfolder, `AGENTS.md` and the like in the folders above are read too. Up to 32,000 bytes are used, not 8,000, and Kestrel tells you if there is more. The same text in two files is sent once.
- `a` allows something for this session everywhere, and `s` saves a rule. In `kestrel repl` and `kestrel run`, `a` used to save one.
- Subagents that change files get as many steps as you allow for a turn, not 12. If one runs out of steps, its unfinished work is not merged.
- A session that goes on keeps its mode if that is the stricter one, and one that is open in another Kestrel goes on as a copy, so that neither overwrites the other.
- Git ignores the conversations and logs in `.kestrel/`, without a change to your `.gitignore`.
- After a short rate limit, Kestrel waits and stays with its model, instead of sending the whole conversation to the fallback model.
- The terminal app uses the text color of your terminal, so it can be read on a light one. A narrow window shows the conversation in its whole width.
- `kestrel exec-code` follows `default_mode`.
- A model or provider that does not exist is refused, with a suggestion. It used to be looked for on your own computer.
- For Rust programs: Kestrel needs Rust 1.91 or newer, and says so.
- For Rust programs: `HarnessConfig`, `McpServerConfig`, `HookConfig`, `ModelProfile`, `TurnFinished` and `WorkspacePolicy` have new fields. `PluginManager::expand_plugin_command` is gone; use `CommandRegistry`.
- **For Rust programs, new versions will break less.** Most enums, and the types that Kestrel hands to you, can now get new variants and fields without breaking your program. For that, a `match` on such an enum now needs a `_ =>` arm, a pattern for a `HarnessEvent` or a result type needs `..`, and you can no longer build result types yourself. End types that you fill in with `..Default::default()`.
- For Rust programs: the modules of `kestrel-code` that only serve the program are no longer in its documentation, and can change at any time.
- For Rust programs: `McpServerConfig` has a new field, `copies`.
- For Rust programs: `ToolCallCompleted` has a new field, `output`, with all that the model gets to see of a result.
- Commands may run for 120 seconds, not 60, unless the model sets another limit.
- `session.undo` of `kestrel serve` also names the files that changed while a command ran, and the folder with copies of them.
- The answers of `/v1/prompt` say whether the turn was stopped, as `stopped`.
- `/skills`, `/plugins`, `/undo`, `/save` and `/sessions` say the same in the terminal app and in `kestrel repl`.

### Security
- **On Windows, commands in the sandbox cannot read the keys that you saved in Kestrel.** They are encrypted now, also those that you saved before. An older Kestrel cannot use them any more: if you go back to one, log in again.
  - This holds for the terminal, editors, `kestrel serve`, and the Rust, Python and Node.js SDKs. WebAssembly saves no keys.
- **Kestrel asks before it opens a website** if you use `web = true`. You can allow it once, for this session or from now on. **Scripts that nobody watches need `web_hosts = ["docs.rs"]`** with the websites they use, or `["*"]` for all.
- **Commands in the sandbox cannot use the macOS Keychain.** `git`, `gh`, `docker` and the signing tools still can once you allow the network. To sign Mac apps without that, set `sandbox_readable = ["~/Library/Keychains"]`.
- On Linux, commands in the sandbox cannot reach Docker Desktop, Colima, Lima, Rancher Desktop, containerd, LXD, Incus or libvirt, nor what `DOCKER_HOST` names. Until now this was only so for the usual places of Docker and Podman.
- **Commands in the sandbox cannot read your keys** in `~/.ssh`, `~/.aws`, `~/.azure`, `~/.config/gcloud`, `~/.kube` and `~/.gnupg`. Programs that need them, such as `git push`, still can once you allow the network. To sign commits with an SSH key, set `sandbox_readable = ["~/.ssh"]`.
- More variables that hold keys and passwords are hidden from commands.
- The sandbox also protects the Git settings and hooks of submodules, other worktrees, and repositories inside of your project. Until now it only did so for the project's own.
- The log of a background task is never written through a link that a command left in its place.
- GitHub can confirm that a downloaded program was built from this repository: `gh attestation verify <file> --repo kunemi-group/kestrel`.

### Fixed
- `thinking_budget_tokens` in a profile had no effect.
- `ANTHROPIC_BASE_URL=https://api.anthropic.com`, the way Anthropic's own tools write it, now works. Kestrel left out the `/v1` and got an error.
- **When the sandbox is why a command failed, the model is told so**, and what to do. That was missing or wrong for programs that open a port, for Swift packages, and for failures that `| tail` hides.
- If a command needs a variable that Kestrel hides, such as `DATABASE_URL`, the model is told that it exists, and how you can allow it.
- On macOS, Python's `multiprocessing` and programs with OpenMP, such as NumPy, work in the sandbox.
- Without a network, `npm install` fails at once. It used to try again until its time limit.
- **`gh`, GitHub's own program, works better in the sandbox.** If it has no network, the model is told to ask you for it. If you sign in with `GH_TOKEN` or `GITHUB_TOKEN`, a command that only runs `gh` gets that token once you allow it to use the network. Other commands still do not see it.
- `kestrel eval` no longer reads or changes what Kestrel remembers about you, and uses your settings for thinking and compaction.
- Costs of Meta models count cached text at its lower price, and those of older OpenAI models use their own prices.
- Kestrel no longer sends NVIDIA's Nemotron 3.5 models more than they accept, if you set a very high limit for compaction.
- **Costs of OpenAI, Gemini and DeepSeek models are right.** The cheaper price of cached text was not known, so they were shown several times too high. Summaries count now too.
- **The answers of a provider's errors are readable**, and say what to do: a wrong key, no credit left, or a model that does not exist. They were shown as raw JSON.
- A file is replaced in one step, so that a full disk or a crash cannot leave it half written. `apply_patch` keeps the line endings of each line.
- With OpenAI models, the model keeps its reasoning between tool calls.
- After you change to another session with `/resume`, `/undo` takes back the changes of that one.
- After `/clear` and `/resume`, the model knows its skills again. After `/undo`, it knows what was taken back.
- Going on with a session on a model of another provider works. Some refused the reasoning of the first one.
- A model that you add during a session also works for subagents.
- MCP servers: a web server that ended its session is asked for a new one, slow tools are not cut off after 60 seconds, and a line that is not JSON no longer ends a local server.
- `kestrel serve` answers a line that is not JSON with an error. It used to end.
- A hook that fails is reported. It used to be skipped without a word.
- `kestrel rules` recognizes more ways to write the same command.
- On Windows, stopping a command ends all that it started. Some programs went on.
- **On Windows, language servers and MCP servers from npm start**, such as `typescript-language-server`, `pyright-langserver` and `npx`. Kestrel did not find them. This is so in every package that starts such servers, which WebAssembly does not.
- `kestrel doctor` says if `curl` is missing.
- In a program with several agents of the Rust SDK, each one uses the keys of its own project.
- The search for tools finds words in all scripts, such as Cyrillic and Japanese. In the browser package, it also finds tools by name.
- The types of the Node.js SDK match what Kestrel sends.
- **`/undo` no longer loses what you wrote while a command ran.** Kestrel cannot tell your changes from those of the command, so it undid both without a word. Now it names these files, keeps a copy of each in `.kestrel/undone/`, and `/redo` brings them back. The same goes for scripts that are rolled back.
- **The model can commit when you start Kestrel in a subfolder of a repository, in a linked worktree or in a submodule.** The sandbox did not let commands write to the repository there. They still cannot change its settings and hooks, nor files outside of the folder you started in.
- A reply that breaks off is tried again with every provider. With Gemini, Ollama and the Responses API of OpenAI, it was taken for the whole answer.
- When a command reaches its time limit, the model is told how to give it more time. It was told that the network may be missing, and asked you for access that did not help.
- When a long output or file is shortened, the model is told the right number of missing lines, and for a file which ones to read next.
- An MCP server on your computer that has crashed, or that is still stuck in a call after you stopped the turn, is started again at the next call. It used to stay unusable until you restarted Kestrel.
- When Kestrel ends an MCP server, it also ends the programs that the server started.

## [0.9.2] - 2026-12-25

Commands can use the network when you allow it, Kestrel works inside your editor, and long tasks no longer lose work.

### Added
- **Commands can use the network when you allow it**, such as `npm install`. Kestrel asks first, and the sandbox still keeps them from changing files elsewhere. They used to have no network at all.
- **Rules for individual commands**: `kestrel rules add "npm install *" --network` allows a command, and `--ask` and `--deny` restrict one. When Kestrel asks about a command, you can also answer that it is always allowed in this project.
- **Kestrel in your editor**: `kestrel acp` works in Zed, JetBrains IDEs and other editors that speak the Agent Client Protocol.
- **Images in the terminal app**: press Ctrl+V, drop an image file on the terminal, or type `/image <file>`.
- A ready-made program for Linux on ARM, such as a Raspberry Pi or AWS Graviton.
- `kestrel eval --repeat 5` runs each task several times, and `--compare before.json` says whether a version is better than an earlier one, or whether the difference may be chance.
- `kestrel --continue` (`-c`) goes on with the last session of the project, and `--resume` with an earlier one. `kestrel sessions` lists them with their number, date and first message. Both keep the model of the session.
- Approvals show what changes in a file, line by line, before you allow it.
- The terminal app has `/diff`, `/compact`, `/tokens`, `/plan`, `/sessions`, `/resume` and `/save`. `/model <model> --default` keeps the model for the next start.
- Writing messages in the terminal app is easier: several lines (Ctrl+J or Alt+Enter), Home, End, Delete, moving and deleting by word, and suggestions for `/` commands and `@` files. The terminal rings when Kestrel needs your approval, or is done after a longer turn.
- Pipe text into `kestrel run`: `cargo test 2>&1 | kestrel run "Explain these errors"`.
- You can choose Ollama when Kestrel starts for the first time, and need no API key.
- `kestrel eval --suite polyglot` has a harder task, the engine of a spreadsheet.
- A session that goes on shows the earlier conversation. The screen used to stay empty.
- Kestrel names settings that it does not know, and what you probably meant: ``defualt_model (did you mean `default_model`?)``. They used to be ignored without a word.

### Changed
- Ctrl+C in the terminal app stops the turn first, then clears the input. Only a second press leaves Kestrel. It used to quit at once.
- `kestrel run --image` refuses a damaged or too large image, instead of sending it to the model.
- The downloads for Linux run on older systems, from Ubuntu 22.04 and Debian 12 on.
- `kestrel repl` saves the conversation after each turn. Before, only `/save` did.
- `/clear` starts a new session. The earlier conversation stays saved, and `--continue` does not bring it back.
- `--json-events` has a new event, `reply_discarded`: the text of the current reply is void, as it starts again.
- For Rust programs: `HarnessConfig` has a new field, `unknown_settings`, and `Session` has `after_clear` and `commands`. `HarnessEvent::ReplyDiscarded` and `StreamEvent::Restarted` are new.
- For Rust programs: `ApprovalDecision` has a new variant, `AlwaysSave`, `WorkspacePolicy` has `rules` and `rules_file`, and the reports of `eval` have new fields.
- For Rust programs: `AgentHarness` has a new field, `save_each_step`, and `compact_now` and `compact_conversation` fail if the model cannot make a summary.
- For Rust programs: `TokenUsage` has a new field, `cache_write_tokens`, and `FileSnapshot` and `TurnCheckpoint` have new fields too, and so has `ToolGate`.

### Security
- Keys from the `.env` file of one project are no longer used for another that the same program has open.
- A project that you do not trust can no longer choose a model that only its own key works for.
- Web pages are read from the address that was checked. A server could answer with another one the second time.
- Commands in the sandbox cannot reach the clipboard on macOS, or the SSH agent and other programs' sockets in `/tmp` on Linux.
- The terminal library no longer brings a package with known problems. Dependencies are checked every night, and the tools that build Kestrel are pinned to exact versions.
- A session is always saved in its own project, whatever its file says. A file that came with a project could make Kestrel write elsewhere.
- The model can no longer choose a command (`cmd://…`) as the model of a subagent. Such a command runs outside of the sandbox. Those that you set up yourself, as a profile or preset, still work.
- The file tools no longer change anything in `.git`, such as hooks and settings. The sandbox already kept commands from doing so.
- Undoing, or rolling back a script that failed, no longer writes outside of the project when a command has put a link in place of a file or folder.

### Fixed
- An MCP server that is slow to answer no longer holds up other calls to it. Kestrel tells the server when a call is stopped.
- Background tasks keep running when they print something other than text, and what a finished task left running is stopped with Kestrel.
- `kestrel serve --stdio` stops working when the program that uses it is gone. It could go on for as long as the turn took. The Node.js and Python packages end it cleanly.
- An answer that breaks off without an error is asked for again. The part that had arrived used to pass as the whole answer.
- A complete answer counts even if the server hangs up right after it. On Linux, Kestrel used to ask for it again.
- On Windows, stopping a command also stops the programs it started, and Kestrel says so when Git for Windows, whose shell it needs, is missing.
- A search that finds nothing no longer reads the whole project twice.
- Commands such as `rm -rf /tmp/build` are no longer mistaken for `rm -rf /`.
- The terminal app uses no processor time while it waits for you, and stays quick in long sessions.
- In long conversations, loading another tool no longer makes the provider read everything again at the full price. OpenAI is told which requests belong together, so that its cache is used more often.
- `repo_map` covers projects with more than 400 files, and says what it left out.
- In a project too large to see what commands change, Kestrel says that `/undo` does not cover them. The limit is higher too.
- Errors of compilers that print in color, as with `CARGO_TERM_COLOR=always`, are found when Kestrel checks its edits. The edits used to pass as fine.
- The terminal app no longer shows an answer twice when the model said something before using a tool, when a reply broke off and started again, or when it reached the output limit. If a fallback model takes over in the middle of an answer, only its own answer is shown.
- The lists of models and commands scroll with the selection. PgUp and PgDn move ten rows.
- Messages and tool descriptions name `kestrel.toml` and `.kestrel` instead of the old `harness.toml` and `.harness`. The old files still work.
- The conversation is saved after each step, so that closing the terminal, or a crash, during a turn no longer loses it. Go on with `kestrel --continue`.
- If the conversation cannot be summarized, because the provider is overloaded or you stop it, it stays as it is. It used to be replaced by a crude list. Only a full context still makes that necessary.
- A damaged image that the model reads no longer makes every later request fail. An earlier session that has this problem works again when you go on with it.
- `/undo` takes back a whole turn, also when subagents worked on it.
- `/undo` leaves files alone that you changed after the turn, and says which. Undo again to put them back anyway. It used to overwrite them.
- Files that could not be restored can be undone again once the problem is solved. The only copy used to be thrown away.
- The terminal app shows when it waits for an overloaded provider, for how long and why. It looked as if it hung.
- The types of the Node package name the sandbox settings that exist: `env-scrub` and `os-enforced`.
- A `kestrel run` that fails saves its conversation, and prints the command to go on with. It used to be lost.
- Kestrel waits as long as a provider asks, up to five minutes, and longer than before when it is overloaded. A limit of one minute used to end a long task. If the fallback models fail too, you see why your own model failed, and subagents use the fallback models as well.
- `/undo` takes back what shell commands and custom tools changed. It used to skip such changes, and could undo an older turn instead. It says what it cannot take back: large files, files that Git ignores, and files that a command moved into the project. Background tasks are not covered.
- File search understands patterns such as `*.{ts,tsx}`, finds files in dot folders when the pattern names one, and says when only dotfiles match.
- When the context fills up, results that the model has not seen yet are kept. They could be cut to a few lines before the model had read them.
- Edited Rust code is checked together with its tests, and TypeScript projects that are split into several configs are really checked. A command only counts as a check for the code it looked at.
- Changing a setting with a command keeps the comments and order of `kestrel.toml`.
- Keys saved at the same moment are all kept.
- With an Anthropic key, the conversation is cached between steps, which makes long tasks cheaper. The cost shown counts what caching costs.

## [0.9.1] - 2026-12-24

**Please update.** This version closes ways in which a project you open, or a command of the model, could reach further than it should. Sign-in, resources and prompts of MCP servers are new too.

### Added
- **Sign in to MCP servers in your browser**: `kestrel mcp login <server>` now does this for servers with OAuth, and Kestrel renews the sign-in by itself. `--no-browser` only prints the link, and `--token` asks for a key instead. A server that gives sign-in details of another server is refused.
- **Resources and prompts of MCP servers**: the model can list and read a server's resources (`mcp_list_resources`, `mcp_read_resource`), with your approval like any other tool of a server. A server's prompts are commands, `/mcp:<server>:<prompt>`. `kestrel mcp list` counts both.
- Images in the answers of MCP servers reach the model, after Kestrel has checked that they are whole and not too large. Hints such as "destructive" are shown when Kestrel asks for approval.
- `kestrel doctor` shows whether commands run in a sandbox, and Kestrel says so at the start if yours cannot. On Linux this needs `bubblewrap`; Windows has no sandbox yet.

### Changed
- A model has to be chosen. Without one, `kestrel run` used an offline demo that claimed to have fixed a bug. Now it fails and says what to do. `--model mock://demo` still starts the demo, which says that it is one.
- "Always allow" for a command allows that exact command. It used to allow every command until you closed Kestrel. For a tool of an MCP server, the question also shows what the tool is called with.
- The box that asks for approval shows the whole command, and long ones scroll.
- For Rust programs: `LlmError` has a new variant, `NoModel`.

### Security
- The Git settings of a project can no longer start programs when Kestrel looks at the project. This happened even in `read-only` mode. Where Kestrel needs such a program, for a worktree or a merge, it runs in the sandbox.
- Language servers run in the sandbox, because they run code of the project. In `read-only` mode they cannot change the project, and do not start where there is no sandbox. In `interactive` mode without a sandbox, Kestrel asks first.
- Links in a project can no longer make Kestrel write outside of it, or send a file from elsewhere to the model as instructions.
- An API key in the `.env` of a project that you do not trust no longer replaces your own.
- Sandboxed commands could read the environment that Kestrel was started with, and with it API keys. Now those are kept where only Kestrel can read them.
- Sandboxed commands cannot change a repository's Git settings or hooks, which could start programs the next time you use Git. On Linux they no longer see other programs, or reach your desktop session or Docker.
- Questions show control characters, which could hide a part of a command.

### Fixed
- `kestrel mcp list` and `login` say that a server is off until you run `kestrel trust`. They used to say that there is no such server.

## [0.9.0] - 2026-12-24

One OpenRouter key now gives Kestrel hundreds of models from many companies, and a live status shows what Kestrel is doing while you wait. You can also try Kestrel in your browser.

### Added
- [Kestrel in your browser](https://kunemi-group.github.io/kestrel/): the example in `examples/wasm-vite` is a coding agent on a web page, with files and a shell in memory. Visitors can use their own OpenRouter key.
- **OpenRouter is built in**: `kestrel auth login openrouter`, then `--model openrouter/<company>/<model>`. Kestrel reads each model's size and abilities from OpenRouter's list, shows what each request really cost, sends a model's reasoning back to it between tool calls, and turns on prompt caching for Claude.
- **Live status**: while Kestrel works, the terminal and the TUI show what it is doing and for how long, such as `Waiting for glm-5.3… 4s`, `Thinking… 12s` or `Reading src/main.rs…`. JSON output has `status` events. Output that does not go to a terminal, and `kestrel repl`, get a line after 10 seconds instead.

### Changed
- For Rust programs: `ProviderKind` has a new variant, `OpenRouter`, and `TokenUsage` a new field, `cost_usd`, and is no longer `Eq`. `HarnessEvent` has a new variant, `Status`.

### Fixed
- Asked why something fails, Kestrel often fixed it without being told to. Now it answers, and offers the fix: when your message has a question in it, the first edit is held back until the model confirms that you asked for a change. A model can still get this wrong; `--mode read-only` rules out every change.
- `@kestrel-code/wasm`: `stream_filter_push` and `stream_filter_finish` return the filtered text. They always returned an empty list.
- The install instructions name the packages on crates.io, npm and PyPI, and the Homebrew commands work.

## [0.8.0] - 2026-12-24

Kestrel now checks its own edits before it finishes, and you can steer, queue or stop its work while it runs. API keys are kept in your system's credential store. Eight skills are built in, and there is one way of working instead of three modes. Projects can no longer run programs or change permissions through their own settings until you trust them.

### Added
- **Checked edits**: before finishing, Kestrel checks edited Rust, TypeScript, Go and Python code and sends errors back to the model. Set `verify_command` to use your own command, or `verify = false` to turn it off.
- **Web access**: `web = true` lets the model read public web pages, and search with a Brave Search key. It is off by default.
- `kestrel eval --suite polyglot` has harder Python, TypeScript and Go tasks. Eval reports show steps, and the cost of each task.
- `kestrel auth login|list|logout` saves API keys in the macOS Keychain, Windows Credential Manager or Linux Secret Service, with an owner-only file as fallback. Keys are typed at a hidden prompt and checked with the provider first.
- Kestrel asks for a provider and key on first run, and for a missing key at startup, with `/login`, and in the TUI when you switch to a model without one. `kestrel doctor` shows where each key comes from.
- `compact_at_tokens` in `kestrel.toml`, `--compact-at` and the Rust SDK's `compact_at_tokens()` set the context size at which a conversation is compacted.
- **Code Mode** runs much more everyday JavaScript: `async` functions, `Promise.all`, `new Error`, `Set`, `Map`, `switch`, default, rest and destructured parameters, and more array and `Math` methods.
- **Subagents** show their steps while they run, in the terminal, the TUI and as `subagent` events in JSON output. Their tokens and cost count towards the session.
- **Steer, queue and stop**: while the model works, you can send it a message for its next step, queue one for afterwards, stop the turn, or choose the model to use next. This works in the TUI, the REPL (macOS and Linux), JSON-RPC and both SDKs. In the REPL, `Ctrl+C` now stops the turn, and a second one quits.
- **Built-in skills**: Kestrel comes with eight, for debugging, code review, tests, large changes, security, commits, writing skills and setting up Kestrel. A skill of yours with the same name replaces one. `builtin_skills = false` or `disabled_skills` in `kestrel.toml`, or `kestrel skill disable`, turns them off.
- **Skills from MCP servers**, as in the MCP Skills extension (SEP-2640). Kestrel asks before it uses one; after `kestrel skill trust` it does not ask again until the skill changes. They cannot replace other skills or give themselves tools, and changed files are refused.
- **Keys for MCP servers on the web**: `kestrel mcp login <server>` saves one in the system's credential store, or `api_key_env` or `headers` in `kestrel.toml` take it from a variable. A key goes only to the address it is for, and never unencrypted to another computer. `kestrel mcp list` shows whether each server works, and why not.
- **The Rust SDK connects to MCP servers** in the settings, which it ignored before. `.mcp_server(...)` adds one, and `.connect_mcp(false)` turns this off.
- MCP servers that only speak the newest protocol (2026-07-28), or answer over HTTP with a stream, work. Servers start at the same time, and Kestrel says why one could not be used.

### Security
- A subagent with a mistyped `mode` or `isolation`, such as `exploer`, is refused. Before, it got write access to the workspace.
- `KESTREL_API_KEY` and `KESTREL_BASE_URL` now apply only to the main model and to other models from the same provider. Before, planner, fast, fallback and subagent models from other providers received that key too. Switching models over JSON-RPC no longer carries a key to a different provider.
- `compatible/` models no longer receive `OPENAI_API_KEY`. If your server needs it, set `api_key_env = "OPENAI_API_KEY"` in a profile.
- API keys in `.env` files, and those Kestrel uses, are hidden from the model in file, search and shell tool output. Sandboxed commands cannot read Kestrel's own key files.
- The audit log no longer stores those keys when they are in the arguments of a tool call. Logs written before are not changed.
- A workspace's own config can no longer run commands, redirect API traffic or loosen permissions until you approve it with `kestrel trust`. Approval lapses when the config changes.
- `kestrel serve --http` requires a bearer token (`KESTREL_HTTP_TOKEN`, or one generated at startup) and refuses foreign `Origin` and `Host` headers.
- Hooks, approvals and the audit log now cover tools called from Code Mode, and custom shell tools and the diagnostics command respect the permission mode.
- Plugin subagents that use a `cmd://` model need plugin trust, and plugin content behind symbolic links counts towards the trusted digest.
- Session ids can no longer point outside the sessions directory, language servers no longer receive API keys, and control characters in model output are not sent to the terminal by the REPL.

### Changed
- **Code Mode**: `read_file` gives scripts the exact text of a file, without line numbers. Tool calls that fail are listed in the result even if the script ignores them, and time spent in tools no longer counts towards a script's 30 seconds. A wrong field on a tool result, such as `.stdout`, is an error.
- **The `yolo` permission mode is gone**, because it did the same as `workspace-write`. Config files that name it still load, as `workspace-write`; `--mode yolo` and `/mode yolo` do not work any more.
- **One way of working instead of execution modes**: `code`, `hybrid` and `classic` are gone. Every model starts with the same few tools to read, write, edit, search and run commands, plus scripts, and loads all others with `tool_search`. In our tests with a cloud model this got as much done as `classic` with about 40% fewer tokens, and slightly more than `code` with about as many. `/exec-mode`, `/codemode`, `F5`, and the mode options of the SDKs are gone too. Config files, `--execution-mode` and JSON-RPC calls that still set a mode work, but it has no effect.
- **Instructions for the model** are new: they cover how to look, edit, check and finish, and tell it to change its approach after two failures.
- **Skills** can be used right away. The model gets a skill's folder, its files, and the tools it asks for; skills written for Claude Code have their tool names translated. `skill_load` also reads the files of a skill.
- `tool_search` loads tools by exact name, and loads 5 instead of 8 for a keyword search.
- Several failed commands in a row get a hint, and an edit that is already in the file says so.
- The model learns sooner that something went wrong: scripts report which lines they changed, writes that change nothing say so, broken Python is reported right after the edit, and a call that gives the same result three times gets a hint.
- **Pointless repeats are refused**: after four identical calls with the same result and nothing changed in between, Kestrel does not run the call again and tells the model to try another way. Commands that wait for something are never refused.
- **Shell commands** report which project files they changed, or that none did when they look meant to edit. Such changes count as edits, so they are checked like any other.
- **Long tasks**: a turn can take 50 steps (was 24). The model is told when 5 are left, and reports what is done and what is left at the limit.
- The system prompt no longer changes with the Git status and memories, which now come with your message. Providers can reuse more of their cached prompt, and signed reasoning stays valid between turns.
- **Compaction** keeps your own messages word for word, shortening only very long ones, and loads up to five recently used files again. Summaries are written from more of each tool result, including its end, where errors usually are.
- File searches, listings and the repo map leave out what `.gitignore` covers, unless the model asks for it, and say when they stop early.
- The `diagnostics` tool also checks Go, no longer reports broken Python as clean, and never downloads a TypeScript compiler.
- **Package names**: the crates are now `kestrel-code` and `kestrel-code-core`, and the Python package is `kestrel-code-sdk`, because the old names belong to other projects. The `kestrel` command and all imports are unchanged. To install from source, use `cargo install --git https://github.com/kunemi-group/kestrel kestrel-code`.
- **Suggested models** are now each provider's current coding models, and models that are shut down or superseded are gone from the list: GPT-5, `o3`, `o4-mini`, `gpt-5-codex`, `deepseek-chat`, `deepseek-reasoner`, Grok 3 and 4, Llama 3.3 and 4, and Gemini 3. Other models still work by name.
- **Meta** now uses the Meta Model API (`api.meta.ai`) and its Muse models, with `META_API_KEY` or `MODEL_API_KEY`. For the old Llama API set `META_BASE_URL`; `LLAMA_API_KEY` is no longer read.
- **GPT-6** models use OpenAI's Responses API, which several of them need for tool calls.
- Models that think before answering may use 32,000 tokens per reply (was 8,192 for most), and cost estimates use each provider's current prices.
- **SDKs and JSON-RPC**: host tools are no longer read-only by default. Pass `read_only=True` / `readOnly: true` for tools that change nothing; others need approval.
- **SDKs**: `KestrelHttpClient` takes a `token`. Prompts and Code Mode runs have no default time limit in Python.
- **TUI**: approving a request takes `y`; Enter no longer approves.
- Claude 4.6 and later use adaptive thinking, and the model catalog lists current Claude models. Anthropic input token counts now include cache reads.
- **Context windows** follow the providers' documentation: Claude 4.6 and later 1M (was 200K), GPT-5.4 and later 922K of input, DeepSeek and several NVIDIA-hosted models 1M.
- **Compaction** starts at 200,000 tokens, or at 80% of the window if that is less, instead of always at 80%. Above that size several providers charge more per token. It uses the token counts the provider reports, and counts tool definitions.
- **Ollama** is asked for the whole `context_window` you configure. It was silently limited to 131,072 tokens.

### Fixed
- A tool call that Ollama cannot read no longer ends the turn. The model is asked to make it again.
- Answering an approval question in the REPL no longer hangs Kestrel.
- Quitting the TUI during a turn keeps the conversation of that turn.
- A reply cut off at the output limit no longer ends the task. The model is asked to go on, up to three times in a row, and a long answer is put together from its parts.
- A tool call that the provider cannot read, which Ollama reports as "XML syntax error", no longer ends the task. The model hears what was wrong and tries again.
- **Code Mode**: `tools.write_file(path="a.txt", content="x")`, as written in Python, works. Other calls without an object say which fields to use, instead of calling them missing. A script in Python is told that scripts are JavaScript.
- **Code Mode**: `let a = 1, b = 2` and loops without braces work.
- **Subagents** in a worktree start with your uncommitted work, including new files that are not ignored. Before, they silently worked from the last commit. Their changes then come back as uncommitted changes, which `/undo` can revert.
- **Subagents** say why they failed, such as a missing API key, and an unknown preset is an error instead of being ignored. A failed one no longer leaves an empty worktree behind.
- **Code Mode**: `parallel()` runs shell commands and subagents at the same time, up to eight at once. Commands that need approval still run one after another.
- The TUI counted the tokens of earlier turns again with each turn.
- **Code Mode**: a script that read a file and wrote it back put line numbers into it, and cut out the middle of files over 500 lines.
- **Code Mode**: errors name the line and keep what the script logged, `e.message` works in `catch`, and images a script reads reach the model.
- A tool that the model calls directly instead of from a script now runs, with the usual permission checks, instead of failing as unknown.
- Numbers, booleans, lists and objects that a model sends as text, such as `"replace_all": "True"`, are no longer ignored or called missing.
- `write_file` no longer overwrites a file that something else changed after the model read it.
- The hint about a repeated failing call also covers calls that alternate, and leaves out retries after an edit.
- `edit_file` could not replace several lines at once in files with Windows line endings, and left mixed endings when it added lines. It now keeps the file's own endings.
- **Windows**: scripts bundled with plugins, Git worktrees and language servers get plain paths (`C:\...`) instead of the `\\?\` form they cannot open.
- A request the provider refuses as too long is compacted and sent again instead of ending the turn. Compaction no longer runs on every step when it cannot shrink the conversation, and what it summarizes always fits the summarizing model.
- With `--no-stream`, `kestrel run` and the REPL never printed the model's answer.
- **Code Mode**: scripts could crash the process (cyclic values, deep nesting, self-mutating methods, runaway strings). These are now errors, and scripts cannot catch their own resource limits. Compound assignment to elements, `finally`, escapes, number literals, `parseInt` and regular expression replacement follow JavaScript.
- **Providers**: errors sent inside a stream, cut-off streams and malformed tool arguments are reported instead of being treated as complete answers. Claude's signed and redacted thinking is sent back unchanged.
- **Shell commands**: timeouts apply to child processes too. Multi-file patches apply completely or not at all.
- **TUI**: non-ASCII input no longer crashes, long conversations scroll to the end, multi-line pastes are kept whole, and the terminal is restored after a crash.
- **Language servers**: a crashed server fails at once and is restarted, rather than timing out on every request.
- **Subagents**: an explicit `explore` mode is no longer overridden by a preset.
- Memory saved by several processes at once is no longer lost, memory search works for non-Latin text, session files are replaced in one step, and undo restores every file it can.
- **Python SDK**: a harness that writes a lot to stderr no longer hangs the client. **Node SDK**: a harness that exits no longer crashes the host process.
- Install instructions no longer name packages that belong to other projects or are not published.

## [0.7.0] - 2026-12-22

### Added
- **Portable `SKILL.md` Skills System (`crates/kestrel-core/src/skills.rs`, `src/skills.rs`, `src/tools/skill_tools.rs`, `kestrel skill`)**:
  - Zero-filesystem YAML frontmatter + Markdown parser and recursive glob matcher in `kestrel-core` (native + `wasm32`).
  - Multi-root discovery with strict precedence across `.kestrel/skills/`, read-only `.agents/skills/` & `.claude/skills/`, enabled plugins, and user config directories.
  - Progressive disclosure (`<available_skills>` compact index), hybrid frontmatter `globs`/`triggers` auto-activation (deduplicated per session), read-only `skill_list` / `skill_load` / `skill_read_resource` tools with strict symlink-escape protection, and `kestrel skill list|show|new` CLI.
- **Unified Plugin Bundles & Tiered SHA-256 Trust Model (`src/plugins.rs`, `kestrel plugin`)**:
  - `kestrel-plugin.toml` bundles `skills/`, `commands/`, `[[custom_tools]]`, `[[hooks]]`, `[[subagents]]`, `[[mcp_servers]]`, and `[[lsp_servers]]` with `<plugin>:<name>` namespacing and enable/disable state (`plugins-state.json`).
  - Pure-Rust FIPS 180-4 SHA-256 manifest trust store (`trusted-plugins.json`): prompt-only components auto-load while executable capabilities require explicit trust and auto-invalidate on manifest modification.
  - Local path, Git URL (`@ref` + `#subdir` with commit SHA pinned in `plugins-lock.json`), and static JSON/TOML catalog search (`plugin_catalogs` / `kestrel plugin search`).
- **Custom `/commands`, 4 Overridable Built-in Starters & TUI `F3` Palette (`src/commands.rs`, `src/tui.rs`, `src/repl.rs`, `kestrel-sdk`, `kestrel-wasm`)**:
  - Discovers Markdown slash commands (`$ARGUMENTS` / `$1..$N` expansion) across workspace, plugins, user config, and 4 built-in overridable starters (`/review`, `/fix`, `/test`, `/refactor`), with `/<skill>` fallback.
  - Added interactive `F3` / `Ctrl+K` Skills & Commands Palette to `TuiApp`, `/skills` / `/plugins` / `/commands` in TUI & REPL, `skill_dir`/`plugin_dir` builders in `kestrel-sdk`, and portable skill methods on `WasmHarness`.
- **Official Node.js/TypeScript (`@kestrel-code/sdk`) & Python (`kestrel-sdk`) SDKs (`sdks/node`, `sdks/python`, `src/server.rs`)**:
  - Upgraded `kestrel serve --stdio` to a full bidirectional JSON-RPC 2.0 control plane supporting live `harness/event` streaming, `tools.register` -> `tool.invoke` reverse-RPC host callbacks, and `skills.*`, `plugins.*`, `commands.*`, `memory.*`, `worktree.*`, `models.*` RPC & HTTP endpoints.
  - Shipped zero-dependency `@kestrel-code/sdk` (Node 18+, ESM + CommonJS + TypeScript `.d.ts`) and zero-dependency `kestrel-sdk` (Python 3.9+, sync `KestrelClient` + async `AsyncKestrelClient` + `KestrelHttpClient`, `py.typed`), verified end-to-end in CI (`sdk-node-and-python`) with optional secret-gated npm/PyPI publish jobs in `.github/workflows/release.yml`.

## [0.6.0] - 2026-12-22

### Added
- **Multi-Channel Release & Distribution Pipeline (`.github/workflows/release.yml`, `scripts/`, `Formula/kestrel.rb`, `crates/kestrel-wasm/package.json`)**:
  - Added tag-driven (`v*.*.*`) and dry-run (`workflow_dispatch`) release workflow building 4 prebuilt binary targets (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`), packaging `@kestrel-code/wasm` with a `< 3.5 MiB` size gate, generating `SHA256SUMS.txt`, publishing GitHub Releases, and running optional secret-gated `crates.io` (`CARGO_REGISTRY_TOKEN`) and `npm` (`NPM_TOKEN`) publish jobs.
  - Added POSIX `sh` SHA-256 verified one-line installer (`scripts/install.sh`).
  - Added Homebrew formula (`Formula/kestrel.rb` with `--HEAD` source build support) and automated `update-homebrew-formula` job in `.github/workflows/release.yml` (`scripts/update-formula.sh`) that stamps verified release SHA-256 hashes on every `v*.*.*` tag.
  - Added npm-ready `@kestrel-code/wasm` package metadata (`crates/kestrel-wasm/package.json`) and `wasm-pack` bundler script (`scripts/build-wasm-npm.sh`).

### Changed
- **Rebrand to Kestrel (`kestrel` v0.6.0) with Automatic Legacy Fallback**:
  - Renamed Cargo workspace crates and binary from `coding-agent-harness` / `harness` / `harness-core` / `harness-sdk` / `harness-wasm` to `kestrel`, `kestrel-core`, `kestrel-sdk`, and `kestrel-wasm` (`version = "0.6.0"`), with crates.io publish metadata across all four manifests.
  - Switched primary config, storage, and environment conventions to `kestrel.toml`, `~/.config/kestrel/`, `.kestrel/` (sessions, memory, worktrees on `kestrel/<id>` branches, background task logs, `audit.jsonl`), `KESTREL.md`, `KESTREL_MODEL`, `KESTREL_BASE_URL`, `KESTREL_API_KEY`, and `KESTREL_ARG_*` / `KESTREL_TOOL_ARGS_JSON`, while keeping **automatic backward-compatible fallback** to legacy `harness.toml`, `~/.config/coding-agent-harness/`, `.harness/`, and `HARNESS_*`.
  - Added idiomatic Kestrel SDK/library aliases (`kestrel::KestrelAgent`, `kestrel::KestrelConfig`, `kestrel_sdk::KestrelClient`, `kestrel_sdk::KestrelClientBuilder`), updated TUI header (`KESTREL TUI`), `kestrel doctor`, MCP client/server identity, and `.github/workflows/ci.yml`.
- **Optimized Parallel CI Pipeline & Combined Gate (`.github/workflows/ci.yml`, `.github/workflows/cross-platform.yml`)**:
  - Replaced the single serial `verify` job with 5 parallel, independently cached Ubuntu jobs (`lint-and-docs` with `rustfmt`/`clippy`/`RUSTDOCFLAGS="-D warnings"`/examples, `unit-and-doctests`, `integration-tests`, `wasm-target` with a `< 3.5 MiB` bundle size budget, and `bench-and-eval` with single release build + GitHub Step Summary leaderboard) gated by a single combined `ci-gate` (`CI / All Checks`) job, and moved the `macos-latest`/`windows-latest` matrix to a nightly/manual `.github/workflows/cross-platform.yml` workflow.

### Added
- **Comprehensive Rust & Coding Agent Harness Security, CLI, Concurrency & Doc-Test Suite (`tests/cli_and_security_suite.rs`, `crates/harness-core/src/vm.rs`)**:
  - Added binary CLI end-to-end tests invoking `CARGO_BIN_EXE_harness` across `doctor`, `models`, `memory`, `tools`, `exec-code --dry-run`, and `serve --stdio` JSON-RPC.
  - Added Unix symlink escape & path traversal security tests across `read_file`, `write_file`, `edit_file`, and `list_dir`.
  - Added `MAX_CALL_DEPTH` (`64`) recursion stack-overflow protection to `CodeModeVm` (`crates/harness-core/src/vm.rs`) plus adversarial syntax, recursion, and UTF-8/emoji resilience tests.
  - Added multi-file `apply_patch` (`*** Begin Patch` + unified diff), `edit_file` ambiguity, `Session` persistence + corrupted JSON resilience, 8-thread concurrent `MemoryStore` atomic stress tests, and runnable Rust doc-tests across `harness-core` and `coding-agent-harness`.
- **Real-Repo Multi-File Eval Pack, Hidden Grading Tests & Leaderboard Export (`src/eval.rs`, `src/cli.rs`, `src/main.rs`)**:
  - Added `--suite real-repo` (and `--suite all`) featuring 4 deterministic multi-file git repositories (`repo_rate_limiter_token_bucket`, `repo_http_router_params`, `repo_config_overlay_merge`, `repo_semver_range_matcher`) with **hidden post-run grading tests** applied only after the agent finishes.
  - Added SWE-bench-compatible `.jsonl` / `.ndjson` eval suite loading alongside `.toml`.
  - Added `--attempts <k>` Pass@k scoring, per-task `EvalTaskOutcome` telemetry, and `--report-md <path>` GitHub-Flavored Markdown leaderboard export.
- **Managed Background Tasks (`src/tasks.rs`, `src/tools/task_tools.rs`, `src/tui.rs`)**:
  - Added `BackgroundTaskManager` supporting multiple concurrent sandboxed background shells with ring-buffered + `.harness/tasks/<id>.log` output and automatic process-group `SIGTERM` -> `SIGKILL` cleanup on drop/exit (zero orphan processes).
  - Added deferred tools `task_start`, `task_status`, `task_output`, `task_list`, and `task_stop`, plus a live `bg:N` badge in the TUI header bar and `HeadlessHarness::background_tasks()`.
- **Lifecycle Hooks, TUI Interactive Approval Modal & Audit Trail (`src/hooks.rs`, `src/policy.rs`, `src/tui.rs`, `src/agent.rs`)**:
  - Added declarative `[[hooks]]` in `harness.toml` for `PreToolUse`, `PostToolUse`, `PrePrompt`, `TurnFinished`, and `SessionStart` with regex/exact/pipe `matcher`, JSON stdin payload, exit-`2` blocking with stderr feedback, and optional JSON stdout `updatedInput`/`additionalContext` rewriting.
  - Added `ChannelApprovalHandler` and a full interactive **TUI Approval Modal** (`[y]` Allow once / `[a]` Always allow category / `[n / Esc]` Deny) so `PermissionMode::Interactive` never deadlocks or corrupts raw terminal mode.
  - Added append-only structured `.harness/audit.jsonl` logging (`AuditLogger`) recording tool calls, latencies, and hook blocks.
- **Lazy On-Demand LSP Code Intelligence (`src/intel/lsp.rs`)**:
  - Added zero-cold-start stdio JSON-RPC `LspManager` auto-detecting `rust-analyzer`, `typescript-language-server`, `pyright-langserver`, `gopls`, and `clangd`, plus `[[lsp_servers]]` overrides in `harness.toml`.
  - Added read-only deferred tools `lsp_definition`, `lsp_references`, `lsp_hover`, `lsp_symbols`, and `lsp_diagnostics` with automatic `didOpen`/`didChange` document synchronization, server-to-client request handling, `publishDiagnostics` collection, and graceful fallback to `repo_map` / `diagnostics` when a language server binary is not installed.
  - Updated `harness doctor` to report detected language servers.
- **Isolated Git Worktrees & Parallel Write Subagents (`src/worktree.rs`, `src/tools/worktree_tools.rs`, `harness worktree`)**:
  - Added `WorktreeManager` managing ephemeral isolated worktrees under `<workspace>/.harness/worktrees/<id>` on branches `harness/<id>` (automatically excluded via `.git/info/exclude` so parent `git status` stays clean).
  - Added built-in `worktree_list`, `worktree_diff`, `worktree_create`, `worktree_merge`, and `worktree_remove` tools plus `harness worktree` CLI subcommands and `HeadlessHarness` SDK methods.
  - Added `isolation: "worktree"` and opt-in `auto_merge: bool` to `subagent` and `subagents_parallel` so multiple write-capable `worker` subagents execute concurrently on OS threads, serializing conflict-free merges and cleanly aborting & preserving branches on merge conflicts.
- **Durable Cross-Session Memory (`src/memory.rs`, `src/tools/memory_tools.rs`, `harness memory`)**:
  - Added atomic JSON-backed durable storage at workspace scope (`<workspace>/.harness/memory.json`) and global scope (`~/.config/coding-agent-harness/memory.json`) with key-based upsert, tags, and importance (`1..5`).
  - Added Okapi BM25 + importance recall with automatic top-memory injection into `AgentHarness` system prompts across sessions.
  - Added built-in `memory_save`, `memory_search`, and `memory_delete` tools, `harness memory list|save|search|delete` CLI subcommands, and `HeadlessHarness` SDK memory methods.
- **Fully Dynamic & Parallel Subagents (`src/tools/subagent_tool.rs`, `src/agent.rs`)**:
  - Upgraded `subagent` to accept runtime custom `role`, `system_prompt`, `preset` (from `[[subagents]]` in `harness.toml` or SDK), `mode` (`explore` | `worker`), `model`, `allowed_tools` (dynamic per-child `ToolCatalog` filtering), and `max_steps`.
  - Added `subagents_parallel` for concurrent `std::thread::scope` fan-out across read-only `explore` subagents (with automatic sequential fallback when any task requests `worker` write access), sharing the parent's durable `MemoryStore` and `CheckpointManager`.
- **Declarative User Custom Tools (`src/tools/custom_tools.rs`, `src/config.rs`, `harness tools`)**:
  - Added `[[custom_tools]]` configuration in `harness.toml` and `harness tools list|add|remove` CLI commands for registering sandboxed shell tools (with single-quote-escaped `{{arg}}` interpolation + `HARNESS_TOOL_ARGS_JSON` / `HARNESS_ARG_*` env vars) or HTTP(S) webhook tools directly alongside built-in tools.
  - Automatically merges user declarative tools, MCP tools, and SDK closure tools into `ToolCatalog` for Code Mode (`tool_search` + `code_execute`), Classic Mode, TUI, REPL, and `HeadlessHarness`.
- **Full-Screen Interactive TUI (`src/tui.rs`)**:
  - Built a full-screen `ratatui` + `crossterm` TUI (default on interactive TTYs and via `harness tui`, with classic line-based `harness repl` preserved for pipes/scripts).
  - Includes top status bar (active model, execution/permission mode, token & cost telemetry, live spinner), scrollable conversation/thinking pane, live Code Mode & Tool Activity sidebar, command history, slash commands, and an interactive searchable Model Picker modal (`F2` / `Ctrl+P`).
- **WebAssembly Support (`crates/harness-core`, `crates/harness-wasm`)**:
  - Split `harness-core` as a 100% `wasm32-unknown-unknown`-clean crate containing the provider capabilities, curated 7-provider model catalog, request normalizer, live `XmlStreamFilter`, inverted-index BM25 `PortableToolCatalog`, and full TypeScript-tolerant `CodeModeVm` behind a portable `VmHost` trait.
  - Added `harness-wasm` (`wasm-bindgen` JS/TS `WasmHarness`) plus a browser playground at `crates/harness-wasm/web/index.html`, verified against `wasm32-unknown-unknown` in CI.
- **Headless SDK (`crates/harness-sdk`)**:
  - Added `HeadlessHarnessBuilder` and `HeadlessHarness` with closure-based `register_fn_tool`, streaming `prompt_with_callback`, structured `TurnResult` (reply, usage, cost, events), direct `execute_code`, `repo_map`, `undo`, and embedded JSON-RPC / HTTP+SSE handlers, plus `examples/headless_embed.rs`.

### Changed
- **Streamlined 7 Core Providers + Curated Model Catalog + User Custom Model Management** (`src/llm/capabilities.rs`, `src/config.rs`, `src/cli.rs`, `src/main.rs`, `src/repl.rs`):
  - Focused first-class providers on **Gemini, OpenAI (`openai/` & `openai-responses/`), Anthropic, Grok/xAI (`grok/`), NVIDIA NIM (`nvidia/`), Meta Llama API (`meta/`), and DeepSeek (`deepseek/`)**, plus local/custom backends (`ollama/`, `compatible/`, `cmd://`, `mock://`).
  - Added curated coding-ready model catalog across all 7 core providers with context-window metadata (`harness models [--provider <name>]`).
  - Added user custom model registration and persistence via `harness models add <alias> --spec <provider/model> [--base-url ...] [--api-key-env ...] [--local]`, `harness models remove <alias>`, and REPL `/models add` / `/models remove`.

### Added
- **Zero Hardcoded Models — Live `/models` Discovery, `.env` Loading & Self-Healing Protocol** (`src/llm/capabilities.rs`, `src/llm/mod.rs`, `src/config.rs`, `src/llm/providers/`):
  - Added first-class `ProviderKind::Nvidia` (`nvidia/<org>/<model>`, `nim/<org>/<model>`) routing to `https://integrate.api.nvidia.com/v1` with `NVIDIA_API_KEY` / `NGC_API_KEY` and smart `<org>/<model>` preservation.
  - Added thread-safe automatic `.env` loading (`~/.config/coding-agent-harness/.env` and `<workspace>/.env`) into `HarnessConfig::load` without mutating process-wide OS environment variables.
  - Added live provider discovery via `list_provider_models` (`harness models --live [provider]`, REPL `/models live [provider]`, HTTP `GET /v1/models?live=true`) with modality-based coding-suitability filtering by default (`--all` / `all=true` to include TTS/image/music/embedding/guard models) and dynamic credential reporting in `harness doctor`.
  - Removed version-gated capability lockouts (`claude-4`, `2.5`, `gemini-3`, `gpt-4`) in `ModelCapabilities::infer` and replaced pinned model names in `builtin_model_catalog()` with dynamic `<provider>/<model>` patterns.
  - Added self-healing runtime parameter adaptation on HTTP 400/422 in `OpenAiChatProvider` (`max_completion_tokens`, `temperature`, `stream_options`, `reasoning_effort`, `developer` role), `GeminiProvider` (`thinkingBudget` -> `thinkingLevel` -> strip), and `AnthropicProvider` (`thinking` fallback), plus configurable `[profiles.*]` capability and cost overrides.
  - Updated `harness doctor` to report credentials across all `ProviderKind::all()` providers dynamically.

## [0.4.0] - 2026-12-21

### Added
- **Expanded Universal LLM Provider Support** (`src/llm/capabilities.rs`, `src/llm/mod.rs`, `src/llm/providers/`):
  - Added 8 provider kinds: `AzureOpenAi` (`azure/<deployment>` with `/openai/deployments/{deployment}/chat/completions?api-version=` & `api-key` header), `Bedrock` (`bedrock/`), `Fireworks` (`fireworks/`), `Cerebras` (`cerebras/`), `SambaNova` (`sambanova/`), `Perplexity` (`perplexity/`), `Cohere` (`cohere/`), and `HuggingFace` (`hf/`).
  - Added OpenAI Chat & Responses `reasoning_effort` (`low`/`medium`/`high`) derived from `thinking_budget_tokens`.
  - Added Anthropic ephemeral `cache_control` prompt caching on `system` and last tool definition, plus `cache_creation_input_tokens` accounting.
  - Added live `XmlStreamFilter` state machine in `LlmClient::complete` to strip `<think>`, `<tool_call>`, and `<code_mode>` tags from streamed `TextDelta` events and emit `ThinkingDelta` in real time.
- **Hardened `CodeModeVm` TypeScript Subset & Builtins** (`src/codemode/vm.rs`):
  - Added optional chaining (`?.prop`, `?.[idx]`, `?.()`), destructuring in `for..of`/`for..in` (`for (const [k, v] of Object.entries(obj))`, `for (const { a } of items)`), anonymous `function(...) { ... }` expressions, `*=`/`/=` compound assignments, and `/pat/gim` regex flags with global `.match(/.../g)`.
  - Added `.forEach()`, `.concat()`, `Object.fromEntries()`, `parseInt()`, `parseFloat()`, and `isNaN()`.
- **Config, Harness & Eval/Benchmark Upgrades** (`src/config.rs`, `src/agent.rs`, `src/bench.rs`, `src/eval.rs`, `.github/workflows/ci.yml`, `LICENSE`):
  - Implemented `PartialHarnessConfig` for clean layered TOML merging without clobbering unspecified defaults, and propagated profile `extra_headers` to `ClientOptions`.
  - Persisted `extra_deferred_tools` across `AgentHarness` mode/permission switches and subagent spawns.
  - Fixed `bench_large_log_triage` hybrid benchmark, added `enterprise_250_mcp` hybrid row (9 paradigm rows total) and disk assertions, expanded `harness eval` from 4 to 6 real `rustc --test` / JSON tasks (`dag_cycle_detector`, `env_template_expander`), and added MIT `LICENSE` + GitHub Actions CI workflow.

## [0.3.0] - 2026-12-21

### Added
- **TypeScript-Tolerant `CodeModeVm` & Persistent Session State** (`src/codemode/vm.rs`, `src/session.rs`):
  - Strips TypeScript `interface` and `type` declarations, `: Type` / `?: Type` annotations, return type annotations, and `as Type` casts.
  - Added object/array destructuring (`let { a, b: alias } = obj;`, `let [x, y] = arr;`), array/object spread (`...expr`), context-sensitive `/regex/flags` literals (`.test()`, `.exec()`), `.reduce()`, `.sort()`, `.reverse()`, and `Object.assign()`.
  - Added persistent `state` global object synchronized across turns in `Session.vm_state` (rolled back on `dry_run` or unhandled error).
- **Native MCP Client Bridge** (`src/mcp/mod.rs`, `src/config.rs`):
  - Added `McpClient::connect_stdio` and `McpClient::connect_http` supporting JSON-RPC 2.0 `initialize`, `tools/list`, and `tools/call` (both newline-delimited and `Content-Length:` framing).
  - Configured `[[mcp_servers]]` are automatically bridged into `ToolCatalog` with `defer_loading: true` for zero-bloat discovery via `tool_search` and execution inside `code_execute`.
- **Role-Based Multi-Model Router & Automatic Failover** (`src/router.rs`, `src/agent.rs`):
  - Added `ModelRouter` supporting optional `Planner` (`--planner-model`), primary `Executor`, and `Fast` (`--fast-model` for context compaction & `explore` subagents) tiers, plus `--fallback-model` failover chains on rate-limit, 5xx, transport, or auth errors.
- **Codebase Intelligence** (`src/intel/repo_map.rs`, `src/intel/diagnostics.rs`):
  - Added `repo_map`: reference-ranked, token-budgeted multi-language symbol indexer (Rust, TypeScript/JavaScript, Python, Go, C/C++, Java).
  - Added `diagnostics`: auto-detects Cargo, TypeScript, or Python compiler checks (or custom command) and returns structured JSON diagnostics.
- **Secret Environment Scrubbing & OS Kernel Sandboxing** (`src/sandbox.rs`, `src/policy.rs`):
  - Added `SandboxMode` (`auto` | `env-scrub` | `os-enforced` | `none`) to scrub API keys/tokens from child `bash` and MCP environments and optionally enforce macOS `sandbox-exec` or Linux `bwrap` isolation with nested-sandbox auto-detection.
- **Headless Daemon** (`src/server.rs`, `src/cli.rs`):
  - Added `harness serve` supporting `--stdio` (JSON-RPC 2.0 control plane), `--mcp` (MCP `2024-11-05` tool server), and `--http <addr>` (REST + SSE streaming).
- **Executable Multi-Model Eval Matrix & Memory/Cost Telemetry** (`src/eval.rs`, `src/bench.rs`, `src/llm/capabilities.rs`):
  - Added `harness eval` running real `rustc --test` and JSON verification tasks across models and execution modes with Pass@1, TTFT, wall time, tokens/sec, USD cost (`estimate_cost_usd`), and Peak RSS (`libc::getrusage`).
  - Added `ColdInit` (µs), `PeakRSS` (MiB), `Hybrid` paradigm row, `repo_map_index_50_files`, and `ts_codemode_vm_typed_script` benchmarks to `harness bench`.

## [0.2.0] - 2026-12-21

### Added
- **Code Mode Execution Paradigm** (`src/codemode/mod.rs`, `src/codemode/tool_search.rs`, `src/codemode/tool.rs`):
  - Added `--execution-mode code | hybrid | classic` (default `code`), exposing only `tool_search` (Okapi BM25 + Regex) and `code_execute` (~268 schema tokens per turn).
  - Added `<code_mode>...</code_mode>` and ```` ```codemode ... ``` ```` extraction in `src/llm/react_xml.rs` for non-tool text models.
- **Transactional Savepoints** (`src/checkpoint.rs`):
  - Added nested `begin_savepoint`, `commit_savepoint`, `rollback_savepoint`, and `savepoint_diff_preview` for `atomic: true` rollback on script error and `dry_run: true` diff previews.
- **Speed & Paradigm Benchmark Suite** (`src/bench.rs`, `harness exec-code`):
  - Added `harness bench` comparing `Classic` vs `Hybrid` vs `Code` across multi-file refactoring, 120 KB log triage, and 250-tool enterprise discovery, plus Rust engine micro-benchmarks (`p50`/`p95`/`p99`).

## [0.1.0] - 2026-12-21

### Added
- **Core Agent Harness & Session Engine** (`src/agent.rs`, `src/context.rs`, `src/session.rs`, `src/checkpoint.rs`):
  - Built synchronous multi-threaded `AgentHarness` loop with parallel read-only tool execution (`std::thread::scope`), loop-breaker detection, exponential backoff retries, turn-safe context compaction, `/diff` & `/undo` checkpoints, and `.harness/sessions/` JSON persistence.
- **Universal LLM Adapter & Hybrid Transport** (`src/llm/`):
  - Implemented OpenAI Chat (plus OpenRouter, DeepSeek, Groq, Together, Mistral, xAI, vLLM/llama.cpp/LM Studio), OpenAI Responses, Anthropic Messages (extended thinking + signatures), Google Gemini (`thoughtSignature` + schema sanitization), Ollama Native (NDJSON), `cmd://` subprocess models, and `mock://` offline models.
  - Added automatic `ToolCallMode::Auto` XML/ReAct fallback on HTTP 400/404/422 tool rejections, Gemma `MergeFirstUser` normalization, and hybrid `TcpStream` (`http://`) + streaming `curl --config -` (`https://`) transport.
- **10-Tool Coding Suite, Policy, CLI & REPL** (`src/tools/`, `src/policy.rs`, `src/cli.rs`, `src/repl.rs`):
  - Implemented `read_file`, `write_file`, `edit_file`, `apply_patch`, `list_dir`, `glob_files`, `grep_search`, `bash`, `task_plan`, and bounded `subagent`, plus workspace confinement (`read-only`, `workspace-write`, `interactive`, `yolo`), CLI, and interactive REPL.
