"use strict";

const fs = require("node:fs");
const path = require("node:path");
const vscode = require("vscode");
const { Chat } = require("./chat.js");
const { chooseChat } = require("./chats.js");
const { Connection } = require("./connection.js");
const { placeIn, readLink, toChoose } = require("./places.js");
const { findProgram } = require("./program.js");
const { signIn } = require("./signin.js");
const { Selected, selectionIn } = require("./selected.js");
const { Suggestions, linesAround } = require("./suggestions.js");

const VIEW = "kestrel.chat";
/** The texts of a change that VS Code compares. */
const COMPARED = "kestrel-change";
const INSTALL = "https://github.com/kunemi-group/kestrel#install";
const SUGGESTIONS = "https://github.com/kunemi-group/kestrel/blob/main/editors/vscode/README.md#suggestions";
const LAST = "lastSession";
const NO_MODEL = "No model is chosen yet";
const SIGN_IN = { name: "Sign in", does: "signIn" };
/** Text of a model comes in many small pieces, which are shown together. */
const PAUSE_MS = 40;

const settings = () => vscode.workspace.getConfiguration("kestrel");

class ChatView {
  constructor(context) {
    this.context = context;
    this.log = vscode.window.createOutputChannel("Kestrel", { log: true });
    this.view = undefined;
    this.connection = undefined;
    this.chat = undefined;
    /** What is shown if there is no chat. */
    this.problem = undefined;
    /** Files, selections and images for the next message. */
    this.attached = [];
    this.selected = new Selected();
    this.shownSelection = undefined;
    this.compared = new Map();
    this.changed = new Set();
    this.stateChanged = false;
    this.timer = undefined;
    /** Only one chat is opened at a time. */
    this.opening = undefined;
  }

  dispose() {
    clearTimeout(this.timer);
    this.connection?.close();
    this.log.dispose();
  }

  /* The view */

  resolveWebviewView(view) {
    this.view = view;
    const media = vscode.Uri.joinPath(this.context.extensionUri, "media");
    view.webview.options = { enableScripts: true, localResourceRoots: [media] };
    view.webview.onDidReceiveMessage((message) => this.receive(message));
    view.onDidDispose(() => {
      this.view = undefined;
    });
    view.onDidChangeVisibility(() => this.showBadge());
    const file = (name) => view.webview.asWebviewUri(vscode.Uri.joinPath(media, name));
    view.webview.html = page(view.webview.cspSource, file("view.css"), file("view.js"));
  }

  post(message) {
    this.view?.webview.postMessage(message);
  }

  async receive({ type, text, queue, number, choice, words, target, id, value, image, media }) {
    switch (type) {
      case "ready":
        this.showAll();
        if (!this.chat && !this.problem) await this.open({ last: true });
        else await this.showEarlier();
        break;
      case "send":
        await this.send(text, { queue: Boolean(queue) });
        break;
      case "openFolder":
        await vscode.commands.executeCommand("workbench.action.files.openFolder");
        break;
      case "stop":
        this.stop();
        break;
      case "answer":
        this.chat?.answer(number, choice, words);
        break;
      case "option":
        await this.chat?.setOption(id, value);
        this.remember();
        break;
      case "drop":
        this.chat?.dropQueued(number);
        break;
      case "editQueued": {
        const item = this.chat?.editQueued(number);
        if (item) {
          if (item.attached?.length) this.attached.push(...item.attached);
          this.post({ type: "restore", text: item.text });
          this.showSoon();
        }
        break;
      }
      case "steerQueued":
        await this.chat?.steerQueued(number);
        break;
      case "image":
        this.attach({ image, type: media });
        break;
      case "attach":
        await this.chooseFiles();
        break;
      case "detach":
        this.attached.splice(number, 1);
        this.showSoon();
        break;
      case "detachSelection": {
        const selection = this.selection();
        if (selection) this.selected.finish(selection);
        this.showSoon();
        break;
      }
      case "compare":
        await this.compare(number);
        break;
      case "compareMany":
        await this.compareMany(number);
        break;
      case "undo":
        await this.send("/undo");
        break;
      case "goBack":
        await this.goBack(number);
        break;
      case "open":
        await this.openTarget(target);
        break;
      case "restart":
        await this.restart();
        break;
      case "signIn":
        await this.signIn();
        break;
      case "terminal":
        this.openTerminal();
        break;
      case "install":
        vscode.env.openExternal(vscode.Uri.parse(INSTALL));
        break;
      case "settings":
        vscode.commands.executeCommand("workbench.action.openSettings", "kestrel.path");
        break;
    }
  }

  itemFor(item) {
    if (item.kind !== "tool") return item;
    // The whole texts stay here. They can be long.
    const { change, ...shown } = item;
    if (item.path) shown.name = placeIn(this.chat, item.path)?.name;
    return shown;
  }

  /** For the arrow keys in the input. */
  async showEarlier() {
    const messages = await this.chat?.writtenBefore();
    if (messages) this.post({ type: "earlier", messages });
  }

  state() {
    const {
      items = [],
      plan = [],
      options = [],
      commands = [],
      queue = [],
      backgrounds = [],
      isBusy = false,
      canUndo = true,
      context,
    } = this.chat ?? {};
    const selection = this.selection();
    this.shownSelection = labelOf(selection);
    return {
      items: this.chat ? items.length : Number(Boolean(this.problem)),
      hasFolder: openFolders().length > 0,
      plan,
      options,
      commands,
      backgrounds,
      isBusy,
      canUndo,
      context,
      queue: queue.map(({ text }) => text),
      attached: this.attached.map(labelOf),
      selected: this.shownSelection,
    };
  }

  /** The selected code that goes with the next message, if there is some. */
  selection() {
    const [cwd, ...folders] = openFolders();
    const place = this.chat ?? { cwd, folders };
    const isOurs = (file) => Boolean(place.cwd && placeIn(place, file));
    return this.selected.now(vscode.window.activeTextEditor, this.attached, isOurs);
  }

  /** What is selected, or where, has changed. `isUser` is unset if an edit moved it. */
  showSelection({ document } = {}, isUser = false) {
    if (isUser) this.selected.renew(document.uri.fsPath);
    if (this.view && labelOf(this.selection()) !== this.shownSelection) this.showSoon();
  }

  showAll() {
    this.changed.clear();
    const items = this.chat ? this.chat.items.map((item) => this.itemFor(item)) : [this.problem].filter(Boolean);
    this.post({ type: "all", items, state: this.state() });
    this.showTitle();
  }

  showSoon() {
    this.stateChanged = true;
    this.timer ??= setTimeout(() => this.showChanges(), PAUSE_MS);
  }

  showChanges() {
    this.timer = undefined;
    const numbers = [...this.changed].sort((a, b) => a - b);
    this.changed.clear();
    if (this.chat) {
      const items = numbers.map((number) => [number, this.itemFor(this.chat.items[number])]);
      this.post({ type: "change", items, state: this.stateChanged ? this.state() : undefined });
    } else {
      this.showAll();
    }
    this.stateChanged = false;
    this.showTitle();
  }

  showTitle() {
    if (this.view) this.view.title = this.chat?.title || "Chat";
    this.showBadge();
  }

  showBadge() {
    if (!this.view) return;
    // VS Code keeps showing the old number if there is none, but hides a zero.
    this.view.badge = this.chat?.isAsking ? { value: 1, tooltip: "Kestrel asks something" } : { value: 0, tooltip: "" };
  }

  /** Tells the user about something while the chat is out of sight. */
  async tell(text) {
    if (this.view?.visible) return;
    if ((await vscode.window.showInformationMessage(text, "Show")) === "Show") await this.focus();
  }

  async focus() {
    await vscode.commands.executeCommand(`${VIEW}.focus`);
    this.post({ type: "focus" });
  }

  /* Kestrel */

  /** Opens a chat: a new one, the one with an `id`, or the `last` one of this project. */
  open(which = {}) {
    this.opening ??= this.openNow(which).finally(() => {
      this.opening = undefined;
    });
    return this.opening;
  }

  async openNow({ id, title, last, folder }) {
    const cwd = folder ?? this.chat?.cwd ?? (await chooseFolder());
    if (!cwd) {
      this.showAll();
      return;
    }
    this.leave();
    this.problem = undefined;
    this.showAll();
    try {
      const connection = await this.connect();
      const chat = await this.start(connection, cwd, id, title, last);
      this.chat = chat;
      this.remember();
      this.showEarlier();
    } catch (error) {
      // What Kestrel says more is for a terminal.
      const text = error.message.startsWith(NO_MODEL) ? `${NO_MODEL}. Sign in, and Kestrel starts with a good one.` : error.message;
      this.problem = { kind: "error", text, actions: error.actions ?? this.helpActions() };
    }
    this.showAll();
  }

  async start(connection, cwd, id, title, last) {
    const make = () => {
      const chat = new Chat(connection, cwd, openFolders().filter((folder) => folder !== cwd));
      chat.on("item", (number) => {
        if (this.chat !== chat) return;
        this.changed.add(number);
        this.timer ??= setTimeout(() => this.showChanges(), PAUSE_MS);
      });
      chat.on("state", () => {
        if (this.chat === chat) this.showSoon();
      });
      chat.on("ask", (question) => this.tell(`Kestrel asks: ${question}`));
      chat.on("done", () => this.tell("Kestrel is done"));
      chat.on("news", () => this.tell("A background command of Kestrel has ended"));
      return chat;
    };
    const known = last ? this.context.workspaceState.get(LAST) : undefined;
    if (known?.cwd === cwd) {
      const chat = make();
      try {
        await chat.load(known.id, known.title);
        // The file of a chat can come with the project, so Kestrel does not take a mode from it that
        // asks less. This is what the user chose here.
        for (const name of ["mode", "model"]) {
          const isOffered = chat.options.find(({ id }) => id === name)?.choices.some(({ value }) => value === known[name]);
          if (isOffered && known[name] !== chat[name]) await chat.setOption(name, known[name]);
        }
        return chat;
      } catch (error) {
        // It can be deleted, or open in another window.
        chat.close();
        this.log.info(`The last chat was not opened: ${error.message}`);
      }
    }
    const chat = make();
    await (id ? chat.load(id, title) : chat.start());
    return chat;
  }

  async connect() {
    if (this.connection) return this.connection;
    const chosen = settings().get("path", "").trim();
    const program = findProgram(chosen);
    if (!program) {
      const text = chosen
        ? `There is no program at ${chosen}, the path of Kestrel in your settings.`
        : "Kestrel is not installed on this computer, or not found. Install it, or set its path.";
      throw withActions(text, [
        { name: "How to install it", does: "install" },
        { name: "Set the path", does: "settings" },
        { name: "Try again", does: "restart" },
      ]);
    }
    const { ELECTRON_RUN_AS_NODE, ...env } = process.env;
    const connection = new Connection(program, {
      args: settings().get("arguments", []),
      env,
      ask: (params) => (params.sessionId === this.chat?.id ? this.chat.ask(params) : undefined),
    });
    this.connection = connection;
    connection.on("log", (line) => this.log.info(line));
    connection.on("end", (reason) => {
      this.log.info(reason);
      if (this.connection === connection) this.connection = undefined;
    });
    const { version } = await connection.initialize(this.context.extension.packageJSON.version);
    this.log.info(`Kestrel ${version} at ${program}`);
    return connection;
  }

  helpActions() {
    return [
      SIGN_IN,
      { name: "Open Kestrel in a terminal", does: "terminal" },
      { name: "Try again", does: "restart" },
    ];
  }

  leave() {
    const { chat } = this;
    this.chat = undefined;
    chat?.close();
    this.compared.clear();
  }

  remember() {
    const { id, cwd, title, mode, model } = this.chat ?? {};
    if (id) this.context.workspaceState.update(LAST, { id, cwd, title, mode, model });
  }

  async restart() {
    const folder = this.chat?.cwd;
    this.leave();
    this.connection?.close();
    this.connection = undefined;
    await this.open({ last: true, folder });
  }

  /** Whether a running turn may be ended. */
  async mayLeave() {
    if (!this.chat?.isBusy) return true;
    const stop = "Stop It";
    return (await vscode.window.showWarningMessage("Kestrel is still working.", { modal: true }, stop)) === stop;
  }

  async newChat() {
    if (!(await this.mayLeave())) return;
    const isAlone = (vscode.workspace.workspaceFolders ?? []).length < 2;
    const folder = isAlone ? undefined : await chooseFolder(true);
    if (!isAlone && !folder) return;
    await this.context.workspaceState.update(LAST, undefined);
    await this.open({ folder });
    await this.focus();
  }

  async history() {
    if (!this.chat) await this.open({ last: true });
    if (!this.chat || !this.connection) {
      await this.focus();
      return;
    }
    const { cwd, id } = this.chat;
    const pick = await chooseChat(vscode, this.connection, cwd, id);
    if (!pick || pick.sessionId === id || !(await this.mayLeave())) return;
    await this.open({ id: pick.sessionId, title: pick.label, folder: cwd });
    await this.focus();
  }

  /* What the user does */

  async send(text, { queue = false } = {}) {
    const selection = this.selection();
    await this.opening;
    if (!this.chat || !this.connection) await this.restart();
    const { chat } = this;
    if (!chat) {
      this.post({ type: "restore", text });
      return;
    }
    if (settings().get("saveFiles", true)) await saveFiles(chat);
    const attached = this.attached.splice(0);
    // A command, and a message that steers the running turn, go without the code. It stays for the next.
    const takesCode = !text.trimStart().startsWith("/") && (!chat.isBusy || queue || attached.length > 0);
    if (selection && takesCode) {
      attached.push(selection);
      this.selected.finish(selection);
    }
    const sent = chat.send(text, attached, { queue });
    this.showSoon();
    await sent;
    if (this.chat !== chat) return;
    this.remember();
    // After an error, they would wait for ever.
    if (!chat.isBusy && chat.queue.length) this.stop();
    const last = chat.items.length - 1;
    const needsKey = chat.items[last].kind === "error" && chat.items[last].text.includes("kestrel auth login");
    if (!this.connection || needsKey) {
      const action = this.connection ? SIGN_IN : { name: "Start it again", does: "restart" };
      chat.items[last] = { ...chat.items[last], actions: [action] };
      this.changed.add(last);
      this.showSoon();
    }
  }

  /** Takes the chat back to before a message, which comes back to be changed and sent again. */
  async goBack(number) {
    const { chat } = this;
    if (!chat || chat.isBusy) return;
    try {
      const message = await chat.findMessage(number);
      if (!message) {
        vscode.window.showInformationMessage("Kestrel can no longer go back to this message.");
        return;
      }
      const [undo, keep] = ["Go Back and Undo Changes", "Go Back, Keep Files"];
      const detail =
        "You can change the message and send it again. The chat as it is now stays in Earlier Chats as a " +
        "copy. Kestrel can also undo what it changed in files since then.";
      const choice = await vscode.window.showWarningMessage(
        "Go back to before this message?", { modal: true, detail }, undo, keep,
      );
      if (!choice || this.chat !== chat || chat.isBusy) return;
      const { text, attached } = await chat.goBack(message, choice === keep);
      this.attached.push(...attached);
      this.showAll();
      this.post({ type: "restore", text });
      this.post({ type: "focus" });
    } catch (error) {
      vscode.window.showErrorMessage(`Kestrel could not go back: ${error.message}`);
    }
  }

  stop() {
    const waited = this.chat?.stop() ?? [];
    // Nothing that was written is lost.
    if (waited.length) {
      this.attached.push(...waited.flatMap(({ attached }) => attached));
      this.post({ type: "restore", text: waited.map(({ text }) => text).join("\n\n") });
    }
  }

  attach(what) {
    this.attached.push(what);
    this.showSoon();
  }

  async chooseFiles() {
    const { chat } = this;
    if (!chat) return;
    const inFolder = (folder) => vscode.workspace.findFiles(new vscode.RelativePattern(folder, "**/*"), undefined, 20000);
    const files = await Promise.all([chat.cwd, ...chat.folders].map(inFolder));
    const named = files.flat().map(({ fsPath }) => ({ name: placeIn(chat, fsPath)?.name ?? fsPath, fsPath }));
    const picks = toChoose(named).map(({ name, fsPath }) => ({ label: path.basename(fsPath), description: name, fsPath }));
    const placeHolder = "Files that Kestrel should look at";
    const chosen = await vscode.window.showQuickPick(picks, { placeHolder, canPickMany: true, matchOnDescription: true });
    for (const { fsPath } of chosen ?? []) this.attach({ path: fsPath });
    this.post({ type: "focus" });
  }

  async addSelection() {
    const selection = selectionIn(vscode.window.activeTextEditor);
    if (!selection) return;
    this.attach(selection);
    await this.focus();
  }

  async addFiles(uri, all) {
    for (const { scheme, fsPath } of all?.length ? all : [uri]) {
      if (scheme === "file") this.attach({ path: fsPath });
    }
    await this.focus();
  }

  /** A change as `{ name, path, before, after }`, where the last two can be opened. */
  sides(number) {
    const change = this.chat?.change(number);
    if (!change) return undefined;
    const name = path.basename(change.path);
    const [before, after] = ["before", "after"].map((side) => {
      const uri = vscode.Uri.from({ scheme: COMPARED, path: `/${number}/${side}/${name}`, query: this.chat.id });
      this.compared.set(uri.toString(), change[side]);
      return uri;
    });
    return { name, path: change.path, before, after };
  }

  async compare(number) {
    const sides = this.sides(number);
    if (!sides) return;
    const { name, before, after } = sides;
    await vscode.commands.executeCommand("vscode.diff", before, after, `${name}: change by Kestrel`, { preview: true });
  }

  /** Shows several changes in one editor, as each preview would take the place of the one before. */
  async compareMany(numbers) {
    if (numbers.length === 1) return this.compare(numbers[0]);
    const all = numbers.map((number) => this.sides(number)).filter(Boolean);
    const files = all.map(({ path: file, before, after }) => [vscode.Uri.file(file), before, after]);
    if (files.length) await vscode.commands.executeCommand("vscode.changes", "Changes by Kestrel", files);
  }

  async openTarget(target) {
    if (/^https?:\/\//i.test(target)) {
      await vscode.env.openExternal(vscode.Uri.parse(target, true));
      return;
    }
    const find = (path) => {
      const place = this.chat && placeIn(this.chat, path);
      return place && fs.existsSync(place.file) ? place.file : undefined;
    };
    const link = readLink(target);
    const asItIs = find(target);
    const file = asItIs ?? find(link.path);
    if (!file) {
      vscode.window.showWarningMessage(`This file is not in the project: ${target}`);
      return;
    }
    const line = asItIs ? undefined : link.line;
    const selection = line ? new vscode.Range(line - 1, 0, line - 1, 0) : undefined;
    await vscode.commands.executeCommand("vscode.open", vscode.Uri.file(file), { selection, preview: true });
  }

  async signIn() {
    const program = findProgram(settings().get("path", "").trim());
    if (!program) {
      // It says what to do.
      await this.restart();
      await this.focus();
      return;
    }
    let to;
    try {
      to = await signIn(vscode, program);
    } catch (error) {
      vscode.window.showErrorMessage(`Not signed in. ${error.message}`);
      return;
    }
    if (!to) return;
    const isBusy = Boolean(this.chat?.isBusy);
    // So that it offers the models.
    if (!isBusy) await this.restart();
    const provider = to.id === "chatgpt" ? "openai" : to.id;
    const now = this.chat?.options.find(({ id }) => id === "model")?.value ?? "";
    // A model that the user chose stays if it is of this provider.
    const isOther = to.model && (to.isNew || !now.startsWith(`${provider}/`));
    if (!isBusy && this.chat && isOther) {
      await this.chat.setOption("model", to.model);
      this.remember();
    }
    const pays = { chatgpt: "OpenAI models run on your ChatGPT account. ", openai: "OpenAI bills this key. " }[to.id] ?? "";
    const uses = `${isOther ? `Kestrel now uses ${to.model}. ` : ""}${pays}`;
    const next = isBusy
      ? "For this chat, choose Restart Kestrel when it is done."
      : `${uses}You can choose another model below the message box.`;
    const note = to.usedFirst ? ` Another key is used first: ${to.usedFirst}.` : "";
    vscode.window.showInformationMessage(`${to.name} is ready. ${next}${note}`);
  }

  openTerminal() {
    const program = findProgram(settings().get("path", "").trim());
    if (!program) {
      vscode.env.openExternal(vscode.Uri.parse(INSTALL));
      return;
    }
    const cwd = this.chat?.cwd ?? vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
    const terminal = vscode.window.createTerminal({ name: "Kestrel", shellPath: program, cwd });
    terminal.show();
    if (this.chat) return;
    // A model may have been chosen there.
    const closed = vscode.window.onDidCloseTerminal((other) => {
      if (other !== terminal) return;
      closed.dispose();
      if (!this.chat && this.view) this.restart();
    });
    this.context.subscriptions.push(closed);
  }
}

/** Shows suggestions at the cursor, for the project of the chat. */
class SuggestionProvider {
  constructor(view) {
    this.view = view;
    /** Where the user was in each file, the last one at the end. */
    this.places = new Map();
    this.suggestions = new Suggestions({
      chatFor: (file) => this.chatFor(file),
      tell: async (text) => {
        view.log.warn(text);
        const how = "How to Set It Up";
        const isClicked = (await vscode.window.showWarningMessage(text, how)) === how;
        if (isClicked) vscode.env.openExternal(vscode.Uri.parse(SUGGESTIONS));
      },
    });
  }

  /** Kestrel starts for it if it does not run yet, but not again and again if it cannot. */
  async chatFor(file) {
    const { view } = this;
    if (!view.chat && !view.problem) await view.open({ last: true });
    return view.chat && view.connection && placeIn(view.chat, file) ? view.chat : undefined;
  }

  remember({ document, selection }) {
    if (document.uri.scheme !== "file") return;
    this.places.delete(document.uri.fsPath);
    this.places.set(document.uri.fsPath, selection.active.line);
  }

  /** Parts of the files that the user was in before, those in the same language first. */
  others({ uri, languageId }) {
    const open = new Map(vscode.workspace.textDocuments.map((document) => [document.uri.fsPath, document]));
    const files = [...this.places.keys()].reverse().filter((file) => file !== uri.fsPath && open.has(file));
    const isSame = (file) => Number(open.get(file).languageId === languageId);
    files.sort((a, b) => isSame(b) - isSame(a));
    return files.map((file) => ({ file, text: linesAround(open.get(file).getText(), this.places.get(file)) }));
  }

  async provideInlineCompletionItems(document, position, { triggerKind, selectedCompletionInfo }, token) {
    // The list of VS Code itself is open, and is about something else.
    if (!settings().get("suggestions", false) || selectedCompletionInfo) return undefined;
    const text = await this.suggestions.suggest({
      file: document.uri.fsPath,
      text: document.getText(),
      offset: document.offsetAt(position),
      others: this.others(document),
      isAsked: triggerKind === vscode.InlineCompletionTriggerKind.Invoke,
      isOver: () => token.isCancellationRequested,
    });
    return text && [new vscode.InlineCompletionItem(text, new vscode.Range(position, position))];
  }

  async toggle() {
    const isOn = !settings().get("suggestions", false);
    await settings().update("suggestions", isOn, vscode.ConfigurationTarget.Global);
    vscode.window.setStatusBarMessage(`Kestrel's suggestions are ${isOn ? "on" : "off"}`, 3000);
  }
}

function withActions(text, actions) {
  return Object.assign(new Error(text), { actions });
}

/** What a file, a part of one or an image is called at the message box. */
function labelOf(what) {
  if (!what) return undefined;
  const { image, lines, path: file } = what;
  if (image) return "Image";
  return lines ? `${path.basename(file)}:${lines}` : path.basename(file);
}

/** The folders of the window that are on this computer. */
function openFolders() {
  const folders = (vscode.workspace.workspaceFolders ?? []).filter(({ uri }) => uri.scheme === "file");
  return folders.map(({ uri }) => uri.fsPath);
}

/** The folder that a chat is about. It can work in the others too. */
async function chooseFolder(mustAsk = false) {
  const folders = openFolders();
  if (folders.length < 2) return folders[0];
  const active = vscode.window.activeTextEditor?.document.uri;
  const open = active && vscode.workspace.getWorkspaceFolder(active);
  if (!mustAsk && open) return open.uri.fsPath;
  const picks = folders.map((folder) => ({ label: path.basename(folder), description: folder }));
  const pick = await vscode.window.showQuickPick(picks, { placeHolder: "The main folder of the chat. Its settings and chats count" });
  return pick?.description;
}

/** Kestrel reads the files on the disk. */
async function saveFiles(chat) {
  const isOurs = ({ isDirty, uri }) => isDirty && uri.scheme === "file" && placeIn(chat, uri.fsPath);
  await Promise.all(vscode.workspace.textDocuments.filter(isOurs).map((document) => document.save()));
}

/** The mark of Kestrel, in parts, so that its wings can beat. */
const BIRD = `<svg class="bird" viewBox="0 0 16 12" aria-hidden="true"><path class="left" d="M1 2l7 3v3.5L6 8z"/><path class="right" d="M15 2L8 5v3.5L10 8z"/><path d="M6 8l2-3 2 3-2 4z"/></svg>`;

function page(source, style, script) {
  const policy = `default-src 'none'; style-src ${source}; script-src ${source}; img-src ${source} data:`;
  return `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta http-equiv="Content-Security-Policy" content="${policy}">
  <link rel="stylesheet" href="${style}">
</head>
<body>
  <main id="scroll">
    <div id="notice" hidden>
      <div class="notice-head">
        <div class="notice-emblem">${BIRD}</div>
      </div>
      <h2>What should Kestrel do?</h2>
      <div id="no-folder" hidden>
        <p>Open a workspace folder to start chatting with Kestrel.</p>
        <button id="open-folder" type="button">Open Folder…</button>
      </div>
      <div id="notice-ideas" class="ideas">
        <button type="button" class="start" data-prompt="Explain this project to me">
          <span class="start-title">Explain this project</span>
          <span class="start-hint">Architecture &amp; entry points</span>
        </button>
        <button type="button" class="start" data-prompt="Find a bug and fix it">
          <span class="start-title">Find a bug and fix it</span>
          <span class="start-hint">Trace root cause &amp; patch</span>
        </button>
        <button type="button" class="start" data-prompt="Review my changes">
          <span class="start-title">Review my changes</span>
          <span class="start-hint">Check uncommitted diffs</span>
        </button>
      </div>
    </div>
    <div id="log" role="log" aria-label="Chat"></div>
    <div id="working" role="status" hidden>${BIRD}<span>Thinking…</span></div>
  </main>
  <div id="edge"><button id="down" type="button" class="icon" title="Go to the end" aria-label="Go to the end" hidden></button></div>
  <div id="stack" hidden>
    <div id="question" role="group" aria-live="polite" hidden></div>
    <div id="backgrounds" hidden></div>
    <div id="queue" hidden></div>
  </div>
  <form id="form">
    <div id="suggestions" class="over" role="listbox" aria-label="Commands" hidden></div>
    <section id="context" class="over" aria-label="What fills the context" hidden>
      <p><b id="left"></b> <span id="then"></span></p>
      <table id="parts"></table>
      <div class="answers">
        <button id="compact" type="button" class="second">Compact now</button>
        <button id="keep" type="button" class="link">Choose what to keep</button>
      </div>
    </section>
    <div id="box">
      <div id="attached"></div>
      <textarea id="input" rows="1" placeholder="Ask Kestrel…" aria-label="Message"></textarea>
      <div class="bar">
        <button id="attach" type="button" class="icon" title="Add files of the project" aria-label="Add files of the project"></button>
        <div id="mode"></div>
        <button id="stop-turn" type="button" class="icon stops" title="Stop (Escape)" aria-label="Stop (Escape)" hidden></button>
        <button id="action" type="submit"></button>
      </div>
    </div>
    <div id="gauge" hidden><div></div></div>
    <div id="under">
      <div id="options"></div>
      <button id="room" type="button" aria-expanded="false" aria-controls="context" hidden></button>
    </div>
  </form>
  <script type="module" src="${script}"></script>
</body>
</html>`;
}

function activate(context) {
  const chat = new ChatView(context);
  const suggestions = new SuggestionProvider(chat);
  const command = (name, run) => vscode.commands.registerCommand(`kestrel.${name}`, run);
  context.subscriptions.push(
    chat,
    vscode.window.registerWebviewViewProvider(VIEW, chat),
    vscode.workspace.registerTextDocumentContentProvider(COMPARED, {
      provideTextDocumentContent: (uri) => chat.compared.get(uri.toString()) ?? "",
    }),
    vscode.languages.registerInlineCompletionItemProvider({ scheme: "file" }, suggestions),
    vscode.window.onDidChangeTextEditorSelection(({ textEditor, kind }) => {
      suggestions.remember(textEditor);
      const { Keyboard, Mouse } = vscode.TextEditorSelectionChangeKind;
      chat.showSelection(textEditor, kind === Keyboard || kind === Mouse);
    }),
    vscode.window.onDidChangeActiveTextEditor(() => chat.showSelection()),
    vscode.workspace.onDidChangeConfiguration((event) => {
      if (event.affectsConfiguration("kestrel")) suggestions.suggestions.reset();
      const isOther = event.affectsConfiguration("kestrel.path") || event.affectsConfiguration("kestrel.arguments");
      // A running turn is not ended for it.
      const isUsed = chat.view || chat.connection || settings().get("suggestions", false);
      if (isOther && isUsed && !chat.chat?.isBusy) chat.restart();
    }),
    command("open", () => chat.focus()),
    command("newChat", () => chat.newChat()),
    command("history", () => chat.history()),
    command("addSelection", () => chat.addSelection()),
    command("addFile", (uri, all) => chat.addFiles(uri, all)),
    command("stop", () => chat.stop()),
    command("signIn", () => chat.signIn()),
    command("terminal", () => chat.openTerminal()),
    command("restart", async () => {
      if (await chat.mayLeave()) await chat.restart();
      suggestions.suggestions.reset();
    }),
    command("toggleSuggestions", () => suggestions.toggle()),
    command("log", () => chat.log.show()),
  );
  // For the tests.
  return context.extensionMode === vscode.ExtensionMode.Test ? { chat, suggestions } : undefined;
}

module.exports = { activate };
