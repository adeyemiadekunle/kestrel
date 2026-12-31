import { Kestrel, type WasmHarness } from "@kestrel-code/wasm";
import wasmUrl from "@kestrel-code/wasm/kestrel_wasm_bg.wasm?url";
import { Agent, type Listener } from "./agent.ts";
import {
  hasConnectedApi,
  pickDefaultModel,
  starterSuggestions,
  terminalBarState,
  visibleModelSpecs,
  type CatalogModel,
  type ConnectionState,
} from "./connection-ui.ts";
import { demoModel } from "./demo-model.ts";
import { adaptHeroForPlatform, showDownload } from "./download.ts";
import { initHeroPreview } from "./hero-preview.ts";
import { highlightBlock, highlightLine } from "./highlight.ts";
import { providerModel, readyProviders, THINKING_LEVELS, type Model } from "./models.ts";
import * as openRouter from "./openrouter.ts";
import { PROJECT } from "./project.ts";
import { initMobileNav, initThemeToggle } from "./theme.ts";
import { compare, Workspace, type Change, type Files, type ToolResult } from "./workspace.ts";

/** Free with an NVIDIA key, so the page starts with it when there is one. */
const FIRST_CHOICE = "nvidia/nemotron-3.5-super-vl-120b-a12b";

const COMMANDS: Record<string, [usage: string, help: string, run: (rest: string) => unknown]> = {
  "/help": ["/help", "show this list", help],
  "/model": ["/model <name>", `choose a model, such as ${FIRST_CHOICE} or demo`, chooseModel],
  "/key": ["/key", "use your own OpenRouter key", () => keyDialog.showModal()],
  "/models": ["/models", "list the models you can use", listModels],
  "/files": ["/files", "list the files", async () => note([...(await workspace.files()).keys()].join("\n"))],
  "/diff": ["/diff", "show what the last turn changed", showDiff],
  "/undo": [
    "/undo",
    "take back the last turn's changes",
    async () => {
      const ok = await agent.undo();
      note(ok ? "Taken back." : "Nothing to undo.");
      void refreshWorkspacePane();
    },
  ],
  "/rewind": ["/rewind <number>", "go back to before one of your messages, with the files", rewind],
  "/export": ["/export", "save the conversation as a Markdown file", exportConversation],
  "/limit": ["/limit <dollars>", "stop when the replies have cost that much, or off", setLimit],
  "/thinking": ["/thinking <level>", `how much the model thinks: ${THINKING_LEVELS.join(", ")} or default`, setThinking],
  "/script": ["/script <code>", "run a script yourself, e.g. /script return tools.list_files({}).lines()", runScript],
  "/clear": ["/clear", "start a new conversation, and keep the files", clear],
  "/reset": ["/reset", "start again, with the first files", reset],
};

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const log = $("log");
const screen = $("screen");
const input = $<HTMLTextAreaElement>("input");
const keyDialog = $<HTMLDialogElement>("key-dialog");
const keyInput = $<HTMLInputElement>("key-input");
const barTitle = $("bar-title");
const modelSelect = $<HTMLSelectElement>("model-select");
const openKeyButton = $<HTMLButtonElement>("open-key");
const forgetButton = $<HTMLButtonElement>("forget");

// Live Virtual Workspace Inspector elements
const wsFilesEl = document.getElementById("ws-files");
const wsViewerEl = document.getElementById("ws-viewer");
const wsTabFiles = document.getElementById("ws-tab-files") as HTMLButtonElement | null;
const wsTabDiff = document.getElementById("ws-tab-diff") as HTMLButtonElement | null;
const wsRunTests = document.getElementById("ws-run-tests") as HTMLButtonElement | null;
const BASELINE_FILES: Files = new Map(Object.entries(PROJECT));
let activeWsView: "files" | "diff" = "files";
let selectedWsFile = "slug.sh";

let kestrelSdk: Kestrel;
let kestrel: WasmHarness;
let catalog: CatalogModel[] = [];
let openRouterModelsCache: string[] = [];
let ready: string[] = [];
let workspace: Workspace;
let agent: Agent;
let spec = "demo";
/** What Kestrel calls the model. It does not know OpenRouter by name. */
let kestrelSpec = "demo";
let model: Model = demoModel;
let running: AbortController | undefined;
/** Takes the next message as the answer to the model's question. */
let answer: ((text: string) => void) | undefined;
const TITLE = document.title;
/** How long to wait for a model before saying that it is slow. */
const SLOW_MS = 10_000;
const history: string[] = [];
let recalled = 0;
let following = true;

function connectionState(): ConnectionState {
  return { openRouterKey: Boolean(openRouter.savedKey()), proxyProviders: ready };
}

function syncConnectionUi() {
  const state = connectionState();
  const bar = terminalBarState(state);
  barTitle.textContent = bar.title;
  openKeyButton.textContent = bar.keyButtonLabel;
  openKeyButton.classList.toggle("connected", bar.connected);
  forgetButton.hidden = !state.openRouterKey;
  modelSelect.hidden = !bar.showModelPicker;
  if (bar.showModelPicker) {
    const specs = visibleModelSpecs(state, catalog, {
      openRouterModels: openRouterModelsCache,
      openRouterDefault: openRouter.FREE_MODEL,
    });
    if (spec !== "demo" && !specs.includes(spec)) specs.unshift(spec);
    modelSelect.replaceChildren(
      ...specs.map((name) => {
        const option = document.createElement("option");
        option.value = name;
        option.textContent = name;
        option.selected = name === spec;
        return option;
      }),
    );
    modelSelect.value = spec;
  }
}

async function refreshOpenRouterModels() {
  if (!openRouter.savedKey()) {
    openRouterModelsCache = [];
    syncConnectionUi();
    return;
  }
  try {
    openRouterModelsCache = await openRouter.freeModels();
  } catch {
    openRouterModelsCache = [];
  }
  syncConnectionUi();
}

// ---- Live Virtual Workspace Inspector ----

async function refreshWorkspacePane() {
  if (!workspace || !wsFilesEl || !wsViewerEl) return;
  const current = await workspace.files();
  const changes = compare(BASELINE_FILES, current);
  const modifiedPaths = new Set(changes.map((c) => c.path));
  const paths = [...current.keys()];

  if (paths.length && !current.has(selectedWsFile)) {
    selectedWsFile = paths.includes("slug.sh") ? "slug.sh" : paths[0];
  }

  if (wsTabDiff) {
    wsTabDiff.textContent = changes.length ? `Diff (${changes.length})` : "Diff";
  }

  wsFilesEl.hidden = activeWsView !== "files";
  wsFilesEl.replaceChildren(
    ...paths.map((path) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "workspace-file-btn";
      if (path === selectedWsFile) btn.setAttribute("aria-current", "true");
      const name = document.createElement("span");
      name.textContent = path;
      btn.append(name);
      if (modifiedPaths.has(path)) {
        const status = document.createElement("span");
        status.className = "workspace-file-status";
        status.textContent = "Modified";
        btn.append(status);
      }
      btn.onclick = () => {
        selectedWsFile = path;
        void refreshWorkspacePane();
      };
      return btn;
    }),
  );

  if (activeWsView === "diff") {
    if (!changes.length) {
      const empty = document.createElement("p");
      empty.className = "workspace-empty";
      empty.textContent = 'No changes yet. Click "Fix the failing test" in the terminal to watch Kestrel edit slug.sh and verify the fix live.';
      wsViewerEl.replaceChildren(empty);
      return;
    }
    const blocks = changes.map((change) => {
      const wrap = document.createElement("div");
      wrap.className = "workspace-diff-block";
      const lines = diffLines(change);
      for (const el of lines) {
        if (el.className === "path") el.className = "workspace-diff-file";
        else if (el.className === "add") el.className = "workspace-diff-add";
        else if (el.className === "remove") el.className = "workspace-diff-del";
      }
      wrap.append(...lines);
      return wrap;
    });
    wsViewerEl.replaceChildren(...blocks);
    return;
  }

  const content = current.get(selectedWsFile) ?? "";
  const lang = selectedWsFile.endsWith(".md") ? "md" : "sh";
  const pre = document.createElement("pre");
  const lines = content.split("\n");
  for (let i = 0; i < lines.length; i++) {
    const row = document.createElement("div");
    row.className = "code-line";
    const num = document.createElement("span");
    num.className = "code-line-num";
    num.textContent = String(i + 1);
    const text = document.createElement("span");
    text.className = "code-line-text";
    highlightLine(text, lines[i], lang);
    row.append(num, text);
    pre.append(row);
  }
  wsViewerEl.replaceChildren(pre);
}

wsTabFiles?.addEventListener("click", () => {
  activeWsView = "files";
  wsTabFiles.setAttribute("aria-selected", "true");
  wsTabDiff?.setAttribute("aria-selected", "false");
  void refreshWorkspacePane();
});

wsTabDiff?.addEventListener("click", () => {
  activeWsView = "diff";
  wsTabDiff.setAttribute("aria-selected", "true");
  wsTabFiles?.setAttribute("aria-selected", "false");
  void refreshWorkspacePane();
});

wsRunTests?.addEventListener("click", () => {
  if (!input.disabled && !running) {
    void submit("!./test.sh");
  }
});

const toggleFilesBtn = document.getElementById("toggle-files") as HTMLButtonElement | null;
const workspacePane = document.getElementById("workspace-pane");
const browserGrid = document.getElementById("browser-grid");
toggleFilesBtn?.addEventListener("click", () => {
  if (!workspacePane || !browserGrid) return;
  const open = Boolean(workspacePane.hidden);
  workspacePane.hidden = !open;
  browserGrid.classList.toggle("has-files", open);
  toggleFilesBtn.setAttribute("aria-pressed", String(open));
  if (open) void refreshWorkspacePane();
});

// ---- Commands ----

function help() {
  const connected = hasConnectedApi(connectionState());
  const rows = Object.entries(COMMANDS).map(([cmd, [usage, text]]) => {
    const description = cmd === "/model" && connected ? "choose a connected model" : text;
    return `${usage.padEnd(18)}${description}`;
  });
  note([...rows, `${"!<command>".padEnd(18)}run a shell command yourself, such as !./test.sh`, `${"Esc".padEnd(18)}stop`].join("\n"));
}

function chooseModel(name: string) {
  if (!name) return note(`Using ${spec}. /models lists the others.`);
  if (name === "demo" && hasConnectedApi(connectionState())) {
    return problem("An API key is connected, so demo mode is hidden. Pick a live model with /models.");
  }
  if (!useModel(name)) return problem("There is no key for that model. /key lets you use your own.");
  agent.clear();
  syncConnectionUi();
  showStatus();
  note(`Using ${spec}, in a new conversation.`);
}

function useModel(name: string): boolean {
  if (name === "demo") {
    [spec, kestrelSpec, model] = [name, name, demoModel];
  } else if (name.startsWith("openrouter/")) {
    const key = openRouter.savedKey();
    if (!key) return false;
    spec = name;
    kestrelSpec = `compatible/${name.slice("openrouter/".length)}`;
    model = openRouter.openRouterModel(name, key);
  } else {
    const info = kestrelSdk.inspectModel(name);
    if (!ready.includes(info.provider)) return false;
    spec = kestrelSpec = name;
    model = providerModel(
      info.provider,
      info.spec.slice(info.spec.indexOf("/") + 1),
      Number(info.capabilities.default_max_tokens ?? 8192),
    );
  }
  return true;
}

async function listModels() {
  const state = connectionState();
  if (state.openRouterKey) {
    openRouterModelsCache = await openRouter.freeModels();
    syncConnectionUi();
  }
  const specs = visibleModelSpecs(state, catalog, {
    openRouterModels: openRouterModelsCache,
    openRouterDefault: openRouter.FREE_MODEL,
  });
  const lines = specs.map((name) => (name === "demo" ? "demo   (replies written in advance)" : name));
  note(lines.join("\n"));
  if (!state.openRouterKey && !hasConnectedApi(state)) {
    note("With an OpenRouter key there are more, some of them free: /key");
  }
}

function setLimit(amount: string) {
  if (amount === "off") {
    agent.maxCost = undefined;
    return note("There is no limit any more.");
  }
  const limit = Number(amount.replace("$", ""));
  if (amount && !(limit > 0)) return problem("Give an amount in US dollars, such as /limit 0.50, or off.");
  if (amount) agent.maxCost = limit;
  const { cost, maxCost } = agent;
  note(`${maxCost ? `The limit is $${maxCost}` : "There is no limit"}, and the replies have cost ${dollars(cost)}.`);
  if (!spec.startsWith("openrouter/")) note("Only OpenRouter says what a reply costs, so other models do not count.");
}

function setThinking(level: string) {
  const chosen = THINKING_LEVELS.find((known) => known === level);
  if (level && !chosen && level !== "default") {
    return problem(`Give one of these: ${THINKING_LEVELS.join(", ")} or default.`);
  }
  if (level) agent.thinking = chosen;
  note(agent.thinking ? `The model thinks at the level ${agent.thinking}, if it has that.` : "The model decides how much it thinks.");
}

async function rewind(number: string) {
  const prompts = agent.prompts;
  if (!prompts.length) return note("There is no message to go back to.");
  if (!number) {
    const lines = prompts.map((prompt, i) => `${i + 1}. ${prompt.replace(/\s+/g, " ").slice(0, 90)}`);
    return note(["Your messages, the last one first:", ...lines, "Go back to before one: /rewind <number>"].join("\n"));
  }
  const prompt = await agent.rewind(Number(number));
  if (prompt === undefined) return problem(`Give a number from 1 to ${prompts.length}.`);
  note("The conversation and the files are back to before that message, which you can change and send again.");
  input.value = prompt;
  void refreshWorkspacePane();
}

function exportConversation() {
  if (!agent.prompts.length) return note("There is nothing in this conversation yet.");
  const link = document.createElement("a");
  link.href = URL.createObjectURL(new Blob([agent.markdown()], { type: "text/markdown" }));
  link.download = "kestrel-conversation.md";
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 1000);
  note("Saved as kestrel-conversation.md.");
}

async function showDiff() {
  const before = agent.previousFiles;
  const changes = before ? compare(before, await workspace.files()) : [];
  if (!changes.length) return note("No changes.");
  for (const change of changes) add("div", "diff").append(...diffLines(change));
}

async function runScript(code: string) {
  if (!code) return note("Give a script, for example: /script return tools.list_files({}).lines()");
  const card = toolCard("script", code);
  card.finish(await agent.script(code));
  void refreshWorkspacePane();
}

function clear() {
  agent.clear();
  log.replaceChildren();
}

function reset() {
  workspace = new Workspace(PROJECT);
  const { cost, maxCost, thinking } = agent ?? {};
  agent = new Agent(kestrel, workspace);
  Object.assign(agent, { cost: cost ?? 0, maxCost, thinking });
  log.replaceChildren();
  const state = connectionState();
  const bar = terminalBarState(state);
  note("A small project with a failing test is ready. Type /help for commands.");
  if (bar.showDemoBanner) {
    note("Replies are written in advance until you choose a real model. Some are free: /key");
  }
  suggest(...starterSuggestions(state));
  syncConnectionUi();
  void refreshWorkspacePane();
}

// ---- Turns ----

async function submit(line: string) {
  if (line && answer) return answer(line);
  if (!line || running) return;
  history.push(line);
  recalled = history.length;
  input.value = "";
  hint();
  suggest();
  add("div", "user", line);
  running = new AbortController();
  document.body.classList.add("working");
  following = true;
  showStatus();
  try {
    const [name] = line.split(/\s/, 1);
    if (line.startsWith("!")) {
      const command = line.slice(1).trim();
      const card = toolCard("bash", command, true);
      card.finish(await workspace.run(command, running.signal));
      void refreshWorkspacePane();
    } else if (Object.hasOwn(COMMANDS, name)) {
      await COMMANDS[name][2](line.slice(name.length).trim());
    } else if (line.startsWith("/")) {
      problem(`There is no command ${name}. /help lists them.`);
    } else {
      const start = performance.now();
      let first = 0;
      const slow = setTimeout(() => {
        note("No answer yet. The model may be busy: wait, or press Esc and choose another with /models.");
      }, SLOW_MS);
      const onOutput = () => {
        first ||= performance.now();
        clearTimeout(slow);
      };
      try {
        await agent.run(line, kestrelSpec, model, listener(onOutput), running.signal);
      } finally {
        clearTimeout(slow);
      }
      // The demo model has a set speed, which would say nothing.
      if (spec !== "demo" && first) {
        note(`${seconds(performance.now() - start)}, first output after ${seconds(first - start)}`);
      }
    }
  } catch (error) {
    if (running.signal.aborted) note("Stopped. Finished changes stay; /undo takes them back.");
    else problem(error instanceof Error ? error.message : String(error));
  } finally {
    for (const card of log.querySelectorAll(".running")) card.classList.replace("running", "failed");
    running = undefined;
    document.body.classList.remove("working");
    tell("Done");
    showStatus();
    void refreshWorkspacePane();
    scroll();
  }
}

function listener(onOutput: () => void): Listener {
  let block: HTMLElement | undefined;
  let shown = "";
  let card: ReturnType<typeof toolCard> | undefined;
  const append = (kind: string, delta: string) => {
    onOutput();
    if (kind !== shown) {
      delta = delta.trimStart();
      if (!delta) return;
      block = kind === "thinking" ? thinkingBlock() : add("div", kind);
      shown = kind;
    }
    block?.append(delta);
    scroll();
  };
  return {
    text: (delta) => append("reply", delta),
    thinking: (delta) => append("thinking", delta),
    toolStart: ({ name, arguments: args }) => {
      onOutput();
      shown = "";
      card = undefined;
      if (name === "ask_user") return;
      card = toolCard(name, String(args.command ?? args.code ?? args.path ?? args.pattern ?? ""));
    },
    toolEnd: (result) => {
      card?.finish(result);
      void refreshWorkspacePane();
    },
    ask: askUser,
  };
}

/** Marks the tab until the visitor comes back to it. */
function tell(what: string) {
  if (!document.hidden) return;
  document.title = `${what} · Kestrel`;
  document.addEventListener("visibilitychange", () => (document.title = TITLE), { once: true });
}

/** The options become buttons. Their numbers work too, and so do other words. */
async function askUser(question: string, options: string[], signal: AbortSignal): Promise<string> {
  add("div", "reply", [question, ...options.map((option, i) => `${i + 1}. ${option}`)].join("\n"));
  suggest(...options);
  const said = await new Promise<string>((resolve) => {
    answer = resolve;
    tell("Question for you");
    signal.addEventListener("abort", () => resolve(""), { once: true });
    showStatus();
  });
  answer = undefined;
  suggest();
  showStatus();
  input.value = "";
  const choice = /^\d+$/.test(said) ? (options[Number(said) - 1] ?? said) : said;
  if (choice) add("div", "user", choice);
  return choice;
}

// ---- What is on screen ----

function add(tag: string, className: string, text = ""): HTMLElement {
  const element = document.createElement(tag);
  element.className = className;
  element.textContent = text;
  log.append(element);
  scroll();
  return element;
}
const note = (text: string) => void add("div", "note", text);
const problem = (text: string) => void add("div", "error", text);

/** What the model thinks is long and not meant for you, so it stays folded until you click it. */
function thinkingBlock(): HTMLElement {
  const block = add("details", "thinking");
  const [summary, text] = [document.createElement("summary"), document.createElement("div")];
  summary.textContent = "thinking";
  block.append(summary, text);
  return text;
}

/** One line for the call. A click shows all of the call and its result. */
function toolCard(name: string, detail: string, open = false) {
  const card = add("details", "tool running") as HTMLDetailsElement;
  const [first, ...rest] = detail.split("\n");
  const [title, argument] = [document.createElement("b"), document.createElement("span")];
  title.textContent = name;
  argument.textContent = ` ${first}${rest.length ? " …" : ""}`;
  const summary = document.createElement("summary");
  summary.append(title, argument);
  card.append(summary);
  return {
    finish({ is_error, content }: ToolResult) {
      const output = document.createElement("pre");
      output.textContent = rest.length ? `${detail}\n\n${content}` : content;
      card.append(output);
      card.className = is_error ? "tool failed" : "tool done";
      // Your own commands show their output, and so do failures, unless it is long.
      card.open = (open || is_error) && output.textContent.split("\n").length <= 30;
      scroll();
    },
  };
}

function diffLines({ path, before, after }: Change): HTMLElement[] {
  const line = (className: string, text: string) => {
    const element = document.createElement("div");
    element.className = className;
    element.textContent = text;
    return element;
  };
  const old = before?.split("\n") ?? [];
  const now = after?.split("\n") ?? [];
  // Shows the part between the first and the last line that differ.
  let start = 0;
  while (start < Math.min(old.length, now.length) && old[start] === now[start]) start++;
  let end = 0;
  while (end < Math.min(old.length, now.length) - start && old.at(-1 - end) === now.at(-1 - end)) end++;
  const label = before === undefined ? " (new)" : after === undefined ? " (deleted)" : `, line ${start + 1}`;
  return [
    line("path", path + label),
    ...old.slice(start, old.length - end).map((text) => line("remove", `- ${text}`)),
    ...now.slice(start, now.length - end).map((text) => line("add", `+ ${text}`)),
  ];
}

function suggest(...lines: string[]) {
  $("suggestions").replaceChildren(
    ...lines.map((text) => {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = text;
      button.onclick = () => {
        input.focus();
        void submit(text);
      };
      return button;
    }),
  );
}

function showStatus() {
  const { input: sent, output: received } = agent.tokens;
  const doing = answer ? "waiting for your answer" : running ? "working, Esc stops" : "ready";
  const parts = [doing, spec === "demo" ? "demo model" : spec];
  if (sent + received) parts.push(`${sent.toLocaleString("en")} tokens in, ${received.toLocaleString("en")} out`);
  if (agent.cost) parts.push(dollars(agent.cost));
  $("status").textContent = parts.join(" · ");
}

const dollars = (usd: number) => `$${usd.toFixed(usd < 0.1 ? 4 : 2)}`;

const seconds = (ms: number) => `${(ms / 1000).toFixed(1)} s`;

const matching = () =>
  /^\/\w*$/.test(input.value) ? Object.keys(COMMANDS).filter((name) => name.startsWith(input.value)) : [];

function hint() {
  $("hints").textContent = matching().map((name) => `${COMMANDS[name][0].padEnd(16)}${COMMANDS[name][1]}`).join("\n");
  scroll();
}

/** Follows new output, unless you scrolled up to read something. */
function scroll() {
  if (following) screen.scrollTop = screen.scrollHeight;
}
const screenSize = () => `${screen.clientWidth}x${screen.clientHeight}`;
let size = screenSize();
new ResizeObserver(() => {
  size = screenSize();
  scroll();
}).observe(screen);
screen.addEventListener("scroll", () => {
  // A new size, as when a phone is turned, also moves the text. That is not you scrolling.
  if (size !== screenSize()) return;
  following = screen.scrollHeight - screen.scrollTop - screen.clientHeight < 40;
});
function setTerminalExpanded(expanded: boolean) {
  const container = browserGrid ?? $("terminal");
  container.classList.toggle("expanded", expanded);
  document.body.classList.toggle("terminal-expanded", expanded);
  $("expand").textContent = expanded ? "Shrink" : "Expand";
  $("expand").setAttribute("aria-pressed", String(expanded));
  scroll();
}

$("expand").addEventListener("click", () => {
  const container = browserGrid ?? $("terminal");
  setTerminalExpanded(!container.classList.contains("expanded"));
  input.focus({ preventScroll: true });
});

// ---- Keys ----

$("form").addEventListener("submit", (event) => {
  event.preventDefault();
  void submit(input.value.trim());
});
input.addEventListener("input", hint);
input.addEventListener("keydown", (event) => {
  if (event.isComposing) return;
  const oneLine = !input.value.includes("\n");
  if (event.key === "Enter" && !event.shiftKey) {
    event.preventDefault();
    void submit(input.value.trim());
  } else if (event.key === "Tab" && matching().length) {
    event.preventDefault();
    input.value = `${matching()[0]} `;
    hint();
  } else if ((event.key === "ArrowUp" || event.key === "ArrowDown") && oneLine && history.length) {
    event.preventDefault();
    recalled = Math.min(history.length, Math.max(0, recalled + (event.key === "ArrowUp" ? -1 : 1)));
    input.value = history[recalled] ?? "";
    hint();
  }
});
addEventListener("keydown", (event) => {
  if (event.key !== "Escape") return;
  if (running) {
    running.abort();
  } else if (!keyDialog.open && (browserGrid ?? $("terminal")).classList.contains("expanded")) {
    setTerminalExpanded(false);
  }
});
$("terminal").addEventListener("click", (event) => {
  const selecting = getSelection()?.toString();
  if (!selecting && !(event.target as Element).closest("a, button, select, summary")) input.focus();
});

initThemeToggle(document.getElementById("theme-toggle") as HTMLButtonElement | null);
initMobileNav();
initHeroPreview();

function wireTabList(selector: string) {
  const tabs = [...document.querySelectorAll<HTMLButtonElement>(`${selector} [role="tab"]`)];
  const select = (target: HTMLButtonElement) => {
    for (const tab of tabs) {
      const active = tab === target;
      tab.setAttribute("aria-selected", String(active));
      const panelId = tab.getAttribute("aria-controls");
      const panel = panelId ? document.getElementById(panelId) : null;
      if (panel) panel.hidden = !active;
    }
  };
  for (const tab of tabs) {
    tab.addEventListener("click", () => select(tab));
    tab.addEventListener("keydown", (event) => {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      const idx = tabs.indexOf(tab);
      const next = tabs[(idx + (event.key === "ArrowRight" ? 1 : tabs.length - 1)) % tabs.length];
      select(next);
      next.focus();
    });
  }
  return { select };
}

const studioTabs = wireTabList(".studio-tabs");
wireTabList(".surface-tabs");

// Hero Quick Install OS Switcher
const heroInstallTabs = [...document.querySelectorAll<HTMLButtonElement>(".install-switcher [role='tab']")];
const heroInstallCode = document.getElementById("hero-install-code");
const heroInstallNote = document.getElementById("hero-install-note");
if (heroInstallTabs.length && heroInstallCode && heroInstallNote) {
  const selectInstallTab = (target: HTMLButtonElement) => {
    for (const tab of heroInstallTabs) {
      tab.setAttribute("aria-selected", String(tab === target));
    }
    const cmd = target.dataset.installCmd;
    const noteText = target.dataset.installNote;
    if (cmd) {
      heroInstallCode.textContent = cmd;
      highlightBlock(heroInstallCode, "sh");
    }
    if (noteText) {
      heroInstallNote.textContent = "";
      heroInstallNote.append(`${noteText} See `);
      const link = document.createElement("a");
      link.href = "#install";
      link.textContent = "all install options";
      heroInstallNote.append(link, ".");
    }
  };
  for (const tab of heroInstallTabs) {
    tab.addEventListener("click", () => selectInstallTab(tab));
    tab.addEventListener("keydown", (event) => {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      const idx = heroInstallTabs.indexOf(tab);
      const next = heroInstallTabs[(idx + (event.key === "ArrowRight" ? 1 : heroInstallTabs.length - 1)) % heroInstallTabs.length];
      selectInstallTab(next);
      next.focus();
    });
  }
}

// Interactive Sandbox Mode Preview in Bento Card 02
const SANDBOX_MODES: Record<string, [label: string, text: string, tone: string][]> = {
  interactive: [
    ["File edits", "Ask before write", "state-ask"],
    ["Shell commands", "Ask + deny-steer", "state-ask"],
    ["Network & .env", "Blocked & masked", "state-block"],
  ],
  "accept-edits": [
    ["File edits", "Allowed in project", "state-allow"],
    ["Shell commands", "Ask + deny-steer", "state-ask"],
    ["Network & .env", "Blocked & masked", "state-block"],
  ],
  "workspace-write": [
    ["File edits", "Allowed in project", "state-allow"],
    ["Shell commands", "Confined to sandbox", "state-allow"],
    ["Network & .env", "Blocked & masked", "state-block"],
  ],
  "read-only": [
    ["File edits", "Blocked", "state-block"],
    ["Shell commands", "Read-only inspection", "state-allow"],
    ["Network & .env", "Blocked & masked", "state-block"],
  ],
};

const modeTabs = [...document.querySelectorAll<HTMLButtonElement>(".mode-tabs [role='tab']")];
const modeRulesEl = document.getElementById("mode-rules");
if (modeTabs.length && modeRulesEl) {
  const selectMode = (target: HTMLButtonElement) => {
    for (const tab of modeTabs) tab.setAttribute("aria-selected", String(tab === target));
    const rows = SANDBOX_MODES[target.dataset.mode ?? "interactive"] ?? SANDBOX_MODES.interactive;
    modeRulesEl.replaceChildren(
      ...rows.map(([label, text, tone]) => {
        const div = document.createElement("div");
        div.className = "mode-rule";
        const strong = document.createElement("strong");
        strong.textContent = label;
        const span = document.createElement("span");
        span.className = tone;
        span.textContent = text;
        div.append(strong, span);
        return div;
      }),
    );
  };
  for (const tab of modeTabs) {
    tab.addEventListener("click", () => selectMode(tab));
    tab.addEventListener("keydown", (event) => {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      const idx = modeTabs.indexOf(tab);
      const next = modeTabs[(idx + (event.key === "ArrowRight" ? 1 : modeTabs.length - 1)) % modeTabs.length];
      selectMode(next);
      next.focus();
    });
  }
}

const desktopTab = document.getElementById("tab-desktop") as HTMLButtonElement | null;
if (desktopTab) {
  const openDesktopTab = () => studioTabs.select(desktopTab);
  document.getElementById("hero-desktop-jump")?.addEventListener("click", openDesktopTab);
  if (location.hash === "#desktop") openDesktopTab();
  addEventListener("hashchange", () => {
    if (location.hash === "#desktop") openDesktopTab();
  });
}

const surfaceCopy = document.getElementById("surface-copy");
surfaceCopy?.addEventListener("click", async () => {
  const activeCode = document.querySelector<HTMLElement>(".surface-panel:not([hidden]) pre code");
  if (!activeCode) return;
  try {
    await navigator.clipboard.writeText(activeCode.innerText.trim());
    surfaceCopy.textContent = "Copied";
  } catch {
    getSelection()?.selectAllChildren(activeCode);
  }
  setTimeout(() => (surfaceCopy.textContent = "Copy"), 1500);
});

void showDownload($("download"), $("other-files"));
adaptHeroForPlatform(document.querySelector(".opening .command"), document.querySelector(".opening .aside"));
for (const codeEl of document.querySelectorAll<HTMLElement>(".command code")) {
  if (!codeEl.querySelector("span")) highlightBlock(codeEl, "sh");
}
for (const button of document.querySelectorAll<HTMLElement>(".copy")) {
  const command = button.previousElementSibling as HTMLElement;
  button.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(command.innerText.trim());
      button.textContent = "Copied";
    } catch {
      // The browser does not allow it, so the text is marked to be copied by hand.
      getSelection()?.selectAllChildren(command);
    }
    setTimeout(() => (button.textContent = "Copy"), 1500);
  });
}

// ---- The visitor's own key ----

openKeyButton.addEventListener("click", () => {
  syncConnectionUi();
  keyDialog.showModal();
});
modelSelect.addEventListener("change", () => {
  const next = modelSelect.value;
  if (!next || next === spec) return;
  if (running) {
    modelSelect.value = spec;
    return note("Wait for this turn to finish (or press Esc) before switching models.");
  }
  chooseModel(next);
  input.focus({ preventScroll: true });
});
$("sign-in").addEventListener("click", () => void openRouter.signIn());
$("key-close").addEventListener("click", () => keyDialog.close());
keyDialog.addEventListener("close", () => {
  // The key never stays in the page's fields.
  keyInput.value = "";
  $("key-error").textContent = "";
  input.focus({ preventScroll: true });
});
forgetButton.addEventListener("click", () => {
  openRouter.forgetKey();
  openRouterModelsCache = [];
  if (spec.startsWith("openrouter/")) {
    running?.abort();
    const fallback = pickDefaultModel(connectionState(), catalog, {
      firstProxyChoice: FIRST_CHOICE,
      openRouterDefault: openRouter.FREE_MODEL,
    });
    if (!useModel(fallback)) useModel("demo");
    agent.clear();
  }
  keyDialog.close();
  syncConnectionUi();
  suggest(...starterSuggestions(connectionState()));
  note(`This page has no OpenRouter key now. Using ${spec}.`);
  showStatus();
});
$("key-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const key = keyInput.value.trim();
  if (!key) return;
  $("key-error").textContent = "Checking…";
  try {
    await openRouter.useKey(key);
  } catch (error) {
    $("key-error").textContent = error instanceof Error ? error.message : String(error);
    return;
  }
  keyDialog.close();
  void refreshOpenRouterModels();
  if (running) {
    syncConnectionUi();
    return note("The key is saved. Choose a model from the switcher or /models when this turn is done.");
  }
  chooseModel(openRouter.FREE_MODEL);
  suggest(...starterSuggestions(connectionState()));
  showStatus();
});

// ---- Start ----

try {
  const start = performance.now();
  const wasm = await (await fetch(wasmUrl)).arrayBuffer();
  kestrelSdk = await Kestrel.create({ wasm });
  kestrel = kestrelSdk.raw;
  catalog = kestrelSdk.listModels() as CatalogModel[];
  const [size, time] = [wasm.byteLength / 1024 ** 2, Math.ceil(performance.now() - start)];
  $("loaded").textContent = `WASM core: ${size.toFixed(1)} MiB · ready in ${time} ms`;
  ready = await readyProviders();
  let signInError = "";
  const signedIn = await openRouter.finishSignIn().catch((error) => {
    signInError = String(error.message);
    return false;
  });
  // Prefer a connected key/provider over the scripted demo model.
  const initial = pickDefaultModel(connectionState(), catalog, {
    firstProxyChoice: FIRST_CHOICE,
    openRouterDefault: openRouter.FREE_MODEL,
  });
  if (!useModel(initial)) useModel("demo");
  reset();
  if (openRouter.savedKey()) void refreshOpenRouterModels();
  if (signedIn) note(`Signed in with OpenRouter. Using ${spec}.`);
  if (signInError) problem(signInError);
  showStatus();
  input.disabled = false;
  // Whoever comes back from OpenRouter wants to go on here. Others may only want to read.
  if (signedIn || signInError) $("terminal").scrollIntoView();
} catch (error) {
  $("status").textContent = `Could not start: ${error}`;
}
