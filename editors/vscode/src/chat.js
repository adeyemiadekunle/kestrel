"use strict";

const { EventEmitter } = require("node:events");
const { pathToFileURL } = require("node:url");
const { numberOf } = require("./back.js");
const { changedLines } = require("./changes.js");
const { readQuestion } = require("./questions.js");

const ENDED = new Set(["completed", "failed", "cancelled"]);

/**
 * A conversation in one project, as the view shows it. `items` are what was said and done, in order.
 *
 * Events: `item` with the number of an item that is new or different, and `state` when something
 * else has changed.
 */
class Chat extends EventEmitter {
  /** `folders` are others to work in besides `cwd`. */
  constructor(connection, cwd, folders = []) {
    super();
    this.connection = connection;
    this.cwd = cwd;
    // Older versions of Kestrel work in one folder only.
    this.folders = connection.can?.additionalDirectories ? folders : [];
    this.id = undefined;
    this.items = [];
    this.plan = [];
    this.options = [];
    this.commands = [];
    this.title = "";
    /** The model that suggests code, if one is chosen. */
    this.suggestionModel = undefined;
    /** How full the context is, and with what. An older Kestrel does not say. */
    this.context = undefined;
    this.isBusy = false;
    /** Whether `/undo` takes back what the last turn did. It may have been undone before. */
    this.canUndo = true;
    /** Messages that are sent when the turn ends. */
    this.queue = [];
    /** Active and finished background commands and subagents for the Backgrounds strip. */
    this.backgrounds = [];
    this._isLoading = false;
    this._calls = new Map();
    this._asks = new Map();
    /** The messages as they were sent, by their item. A saved chat does not have them. */
    this._sent = new WeakMap();
    /** How long Kestrel has waited for the user, and since when it does now. That is no work. */
    this._waited = 0;
    this._waitsSince = undefined;
    /** What came before the id of a new chat was known. It can be for this chat. */
    this._early = [];
    this._onUpdate = (id, update) => {
      if (!this.id) this._early.push([id, update]);
      else if (id === this.id) this._update(update);
    };
    connection.on("update", this._onUpdate);
    this._onTaskEnd = (id, text, how) => {
      if (id !== this.id) return;
      this._recordTaskEnded(text, how);
      this._add({ kind: "note", text });
      if (!this.isBusy) this.emit("news");
    };
    connection.on("taskEnded", this._onTaskEnd);
    this._unsent = [];
    this._onUnsent = (id, messages) => {
      if (id === this.id) this._unsent.push(...messages);
    };
    connection.on("unsent", this._onUnsent);
  }

  _place() {
    const { cwd, folders } = this;
    return { cwd, mcpServers: [], ...(folders.length && { additionalDirectories: folders }) };
  }

  async start() {
    const answer = await this.connection.request("session/new", this._place());
    this.id = answer.sessionId;
    this._open(answer);
    for (const [id, update] of this._early.splice(0)) this._onUpdate(id, update);
  }

  /** Goes on with a saved session. */
  async load(id, title = "") {
    // What was said comes before the answer.
    this.id = id;
    this.title = title;
    this._isLoading = true;
    try {
      const params = { sessionId: id, ...this._place() };
      this._open(await this.connection.request("session/load", params));
    } finally {
      this._isLoading = false;
      this._calls.clear();
    }
  }

  _open({ configOptions, _meta }) {
    this.suggestionModel = _meta?.kestrel?.suggestionModel;
    this.canUndo = _meta?.kestrel?.canUndo !== false;
    this.untrustedSettings = Array.isArray(_meta?.kestrel?.untrustedSettings)
      ? _meta.kestrel.untrustedSettings
      : [];
    this.startupNotes = Array.isArray(_meta?.kestrel?.notes) ? _meta.kestrel.notes : [];
    for (const note of this.startupNotes) {
      if (typeof note === "string" && note.trim()) this._add({ kind: "note", text: note });
    }
    if (this.untrustedSettings.length > 0) {
      this._add({
        kind: "note",
        text: `Ignored untrusted workspace settings (${this.untrustedSettings.join(", ")}). Run \`kestrel trust\` to enable them.`,
      });
    }
    this._setOptions(configOptions);
  }

  /** Text for the cursor, as `{ path, before, after, others }`. It is no part of the chat. */
  async suggest(cursor) {
    const params = { sessionId: this.id, cursor };
    return (await this.connection.request("_kestrel/suggest", params)).text;
  }

  /** What the user wrote in this project before, the latest last. An older Kestrel does not know. */
  async writtenBefore() {
    const params = { sessionId: this.id };
    return (await this.connection.request("_kestrel/earlier_messages", params).catch(() => ({}))).messages ?? [];
  }

  close() {
    this.connection.off("update", this._onUpdate);
    this.connection.off("taskEnded", this._onTaskEnd);
    this.connection.off("unsent", this._onUnsent);
    this._forgetAsks();
    if (this.id) this.connection.request("session/close", { sessionId: this.id }).catch(() => {});
  }

  /**
   * Sends a message, steering the running turn when busy (unless `queue` is set or files are
   * attached, or an older Kestrel does not support `_kestrel/steer`). `attached` are files, as
   * `{ path }`, parts of files, as `{ path, lines, text }`, and images, as `{ image, type }`.
   */
  async send(text, attached = [], { queue = false } = {}) {
    const message = { text, attached };
    if (this.isBusy) {
      // Kestrel takes a command only between two turns. The model would see it as mere text.
      const isCommand = text.trimStart().startsWith("/");
      if (!queue && !isCommand && !this.isAsking && attached.length === 0 && text.trim()) {
        const res = await this.connection
          .request("_kestrel/steer", { sessionId: this.id, text })
          .catch(() => null);
        if (res?.steered) {
          this._closeTurn();
          this._add({ kind: "user", text, attached: [] });
          this.emit("state");
          return;
        }
      }
      // If the active turn finished while `_kestrel/steer` was in flight, start a new turn
      // immediately instead of stranding this message in `this.queue` while idle.
      if (this.isBusy) {
        this.queue.push(message);
        this.emit("state");
        return;
      }
    }
    const number = this._add({ kind: "user", text, attached: attached.map(nameOf) });
    this._sent.set(this.items[number].attached, attached);
    if (!this.title) this.title = text.trim().split("\n")[0].slice(0, 80);
    this.isBusy = true;
    this.canUndo = true;
    this.emit("state");
    let isStopped = false;
    try {
      const params = { sessionId: this.id, prompt: blocksOf(message) };
      const { stopReason } = await this.connection.request("session/prompt", params);
      isStopped = stopReason === "cancelled";
      if (isStopped) this._add({ kind: "note", text: "Stopped" });
      if (stopReason === "max_turn_requests") {
        this._add({ kind: "note", text: "Kestrel reached a limit for this turn. Send a message to go on" });
      }
    } catch (error) {
      isStopped = true;
      this._add({ kind: "error", text: error.message });
    }
    this._endTurn();
    // The model never saw these, so they wait like the others.
    const unsent = this._unsent.splice(0).map((text) => ({ text, attached: [] }));
    for (const { text } of unsent) this._add({ kind: "note", text: `Not read before the end: ${text}` });
    this.queue.unshift(...unsent);
    const next = isStopped ? undefined : this.queue.shift();
    this.emit("state");
    this.emit("done");
    if (next) await this.send(next.text, next.attached);
  }

  /** What `goBack` needs to know of a message, or undefined if Kestrel cannot go back to it. */
  async findMessage(number) {
    const { messages } = await this.connection.request("_kestrel/own_messages", { sessionId: this.id });
    const place = numberOf(this.items, this.items[number], messages);
    return place && { at: number, number: place, text: messages[place - 1].text };
  }

  /**
   * Goes back to before a message, and returns it as `{ text, attached }` to change it and send it
   * again. What Kestrel did to files since is taken back too, unless `keepFiles` is set.
   */
  async goBack({ at, number, text }, keepFiles) {
    const params = { sessionId: this.id, number, text, keepFiles };
    const { images, restored, notes, canUndo } = await this.connection.request("_kestrel/rewind", params);
    const [item] = this.items.splice(at);
    const attached = this._sent.get(item.attached);
    this.plan = [];
    this.canUndo = canUndo;
    const said = restored.length ? [`Put back: ${restored.join(", ")}`, ...notes] : [...notes];
    if (images && !attached) said.push("The images of the message have to be attached again");
    if (said.length) this._add({ kind: "note", text: said.join("\n") });
    return { text: item.text, attached: attached ?? [] };
  }

  /** Stops the turn, and returns the messages that waited for its end. */
  stop() {
    const waited = this.queue.splice(0);
    if (this.isBusy) this.connection.notify("session/cancel", { sessionId: this.id });
    this.emit("state");
    return waited;
  }

  dropQueued(number) {
    this.queue.splice(number, 1);
    this.emit("state");
  }

  /** Removes a queued message and returns it so the UI can put it back in the composer. */
  editQueued(number) {
    const [removed] = this.queue.splice(number, 1);
    this.emit("state");
    return removed;
  }

  /** Pulls a queued message out of the queue and sends/steers it immediately. */
  async steerQueued(number) {
    const [item] = this.queue.splice(number, 1);
    this.emit("state");
    if (!item) return;
    await this.send(item.text, item.attached, { queue: false });
  }

  get mode() {
    return this.options.find(({ id }) => id === "mode")?.value;
  }

  /** Changes the mode, the model or how much it thinks. */
  async setOption(configId, value) {
    try {
      const params = { sessionId: this.id, configId, value };
      const answer = await this.connection.request("session/set_config_option", params);
      this._setOptions(answer.configOptions);
      /** What was chosen for this chat, if it is not the default. */
      if (configId === "model") this.model = value;
    } catch (error) {
      this._add({ kind: "error", text: error.message });
      // So that the view shows the old value again.
      this.emit("state");
    }
  }

  /** Shows a question at the call that it is about, and promises the answer. */
  ask({ toolCall: { toolCallId, title, content }, options, _meta }) {
    if (!this._calls.has(toolCallId)) this._changeCall({ toolCallId, title });
    const number = this._calls.get(toolCallId);
    const text = content?.[0]?.content?.text ?? "";
    const choices = options.map(({ optionId, name, kind }) => ({ id: optionId, name, kind }));
    const takesOwnWords = Boolean(_meta?.kestrel?.takesOwnWords);
    const step = _meta?.kestrel?.step ?? undefined;
    const question = { title, ...readQuestion(title, text, choices), choices, takesOwnWords, step };
    this._waitsSince ??= Date.now();
    // The step is about the question, and not about asking it.
    this._change(number, question.isPermission ? { question } : { question, title });
    this.emit("ask", title);
    return new Promise((resolve) => this._asks.set(number, resolve));
  }

  /** Answers with one of the choices, or with the user's own `words`. */
  answer(number, optionId, words) {
    const resolve = this._asks.get(number);
    if (!resolve) return;
    this._asks.delete(number);
    if (this._asks.size === 0) {
      this._waited += Date.now() - this._waitsSince;
      this._waitsSince = undefined;
    }
    const { isPermission, choices, takesOwnWords } = this.items[number].question;
    // Every question has a choice for no answer, which stands for the words.
    if (words && takesOwnWords) optionId = choices.at(-1).id;
    else words = undefined;
    const answered = isPermission ? words : (words ?? choices.find(({ id }) => id === optionId)?.name);
    this._change(number, { question: undefined, answered });
    this.emit("state");
    resolve(optionId && { optionId, words });
  }

  get isAsking() {
    return this._asks.size > 0;
  }

  /** The texts of a change, to compare them. */
  change(number) {
    return this.items[number]?.change;
  }

  _forgetAsks() {
    for (const number of [...this._asks.keys()]) this.answer(number, undefined);
  }

  _endTurn() {
    this.isBusy = false;
    this._forgetAsks();
    for (const number of this._calls.values()) {
      if (!ENDED.has(this.items[number].status)) this._change(number, { status: "cancelled" });
    }
    this._calls.clear();
    this._closeTurn();
  }

  /** The time, which stands still while Kestrel waits for the user. */
  get _clock() {
    return (this._waitsSince ?? Date.now()) - this._waited;
  }

  /** Notes when the work on the last message ended. How long it took in a saved chat is not known. */
  _closeTurn() {
    const number = this.items.findLastIndex(({ kind }) => kind === "user");
    const { at, until } = this.items[number] ?? {};
    if (at !== undefined && until === undefined) this._change(number, { until: this._clock });
  }

  _update(update) {
    const text = update.content?.text ?? "";
    switch (update.sessionUpdate) {
      case "user_message_chunk":
        this._add({ kind: "user", text, attached: [] });
        break;
      case "agent_message_chunk":
        if (update._meta?.kestrel?.isStopped) this._add({ kind: "note", text: "Stopped" });
        else this._say("agent", text);
        break;
      case "agent_thought_chunk":
        this._say("thought", text);
        break;
      case "tool_call":
      case "tool_call_update":
        this._changeCall(update);
        break;
      case "plan":
        this.plan = update.entries.map(({ content, status }) => ({ text: content, status }));
        this.emit("state");
        break;
      case "available_commands_update":
        this.commands = update.availableCommands.map(({ name, description, input }) => ({
          name,
          description,
          hint: input?.hint ?? "",
        }));
        this.emit("state");
        break;
      case "usage_update": {
        const { compactAt, parts } = update._meta?.kestrel ?? {};
        if (!compactAt) break;
        this.context = { used: update.used, compactAt, parts: parts ?? [] };
        this.emit("state");
        break;
      }
      case "config_option_update":
        this._setOptions(update.configOptions);
        break;
      case "session_info_update":
        this.title = update.title ?? this.title;
        this.emit("state");
        break;
    }
  }

  _setOptions(options = []) {
    this.options = options.map(({ id, name, currentValue, options }) => ({
      id,
      name,
      value: currentValue,
      choices: options.map(({ value, name, description }) => ({ value, name, description })),
    }));
    this.emit("state");
  }

  /** Text comes in pieces, but each message of a saved session at once. */
  _say(kind, text) {
    const last = this.items.length - 1;
    if (!this._isLoading && this.items[last]?.kind === kind) {
      this._change(last, { text: this.items[last].text + text });
    } else {
      this._add({ kind, text });
    }
  }

  _add(item) {
    this.items.push(this._isLoading ? item : { ...item, at: this._clock });
    this.emit("item", this.items.length - 1);
    return this.items.length - 1;
  }

  _change(number, changes) {
    this.items[number] = { ...this.items[number], ...changes };
    this.emit("item", number);
  }

  /** `how` says which command it was and its exit code. An older Kestrel leaves it out. */
  _recordTaskEnded(text, { taskId, exitCode } = {}) {
    const failed = taskId ? exitCode !== 0 : !/exit code 0\b(?!.*exit code)/.test(text);
    const all = this.backgrounds.filter((b) => b.kind === "task" && b.status === "running");
    // Without an id, it is only sure which one it was if there is just one.
    const running = taskId ? all.find((b) => b.taskId === taskId) : all.length === 1 ? all[0] : undefined;
    if (running) {
      running.status = failed ? "failed" : "completed";
      running.output = text;
    } else {
      this.backgrounds.push({
        id: `task-${Date.now()}-${this.backgrounds.length}`,
        kind: "task",
        title: text.slice(0, 80),
        status: failed ? "failed" : "completed",
        output: text,
      });
    }
    this.emit("state");
  }

  _trackBackground(toolCallId, toolName, title, status, text) {
    const isTask = toolName === "task_start";
    const isSubagent = toolName === "subagent" || toolName === "subagents_parallel";
    let entry = this.backgrounds.find((b) => b.id === toolCallId);
    if (!entry && !isTask && !isSubagent) return;
    if (!entry) {
      entry = {
        id: toolCallId,
        kind: isTask ? "task" : "subagent",
        title: title || (isTask ? "Background command" : "Sub-agent"),
        status: "running",
        output: "",
      };
      this.backgrounds.push(entry);
    }
    if (text) entry.output = text;
    // The answer of `task_start` is about the command, and begins with its id.
    if (entry.kind === "task") entry.taskId ??= /"id":\s*"([^"]+)"/.exec(text ?? "")?.[1];
    if (status) {
      if (entry.kind === "task" && status === "completed") {
        // `task_start` returns immediately while the command continues running in the background.
        entry.status = "running";
      } else if (status === "failed" || status === "cancelled") {
        entry.status = "failed";
      } else if (status === "completed") {
        entry.status = "completed";
      } else {
        entry.status = "running";
      }
    }
    this.emit("state");
  }

  _changeCall({ toolCallId, title, kind, status, locations, content, _meta }) {
    let number = this._calls.get(toolCallId);
    if (number === undefined) {
      number = this._add({
        kind: "tool",
        title: "",
        tool: "other",
        status: "pending",
        text: "",
      });
      this._calls.set(toolCallId, number);
    }
    const changes = {};
    if (title) changes.title = title;
    if (kind) changes.tool = kind;
    if (status) changes.status = status;
    if (locations?.[0]) changes.path = locations[0].path;
    const reportedMs = _meta?.kestrel?.durationMs;
    if (typeof reportedMs === "number" && Number.isFinite(reportedMs)) {
      changes.durationMs = reportedMs;
    } else if (status && ENDED.has(status) && this.items[number]?.durationMs === undefined) {
      const { at } = this.items[number];
      if (at !== undefined) changes.durationMs = this._clock - at;
    }
    for (const part of content ?? []) {
      if (part.type === "diff") {
        const { path, oldText, newText } = part;
        changes.path = path;
        changes.change = { path, before: oldText ?? "", after: newText, isNew: oldText == null };
        changes.lines = changedLines(oldText, newText);
      } else if (part.content?.text) {
        changes.text = part.content.text;
      }
    }
    this._change(number, changes);
    // What a saved chat started is over.
    if (this._isLoading) return;
    this._trackBackground(
      toolCallId,
      _meta?.kestrel?.tool,
      title,
      changes.status,
      changes.text,
    );
  }
}

const fileUrl = (path) => pathToFileURL(path).href;

function nameOf({ path, lines, image }) {
  if (image) return { name: "Image" };
  const name = path.split(/[\\/]/).pop();
  return { name: lines ? `${name}:${lines}` : name };
}

function blocksOf({ text, attached }) {
  const blocks = [{ type: "text", text }];
  for (const { path, lines, text, image, type } of attached) {
    if (image) {
      blocks.push({ type: "image", data: image, mimeType: type });
    } else if (lines) {
      blocks.push({ type: "text", text: `\n\nSee lines ${lines} of ` });
      blocks.push({ type: "resource", resource: { uri: fileUrl(path), text } });
    } else {
      blocks.push({ type: "text", text: "\n\nSee " });
      blocks.push({ type: "resource_link", uri: fileUrl(path), name: nameOf({ path }).name });
    }
  }
  return blocks;
}

module.exports = { Chat };
