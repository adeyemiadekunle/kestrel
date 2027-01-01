"use strict";

const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { numberOf } = require("../src/back.js");
const { changedLines } = require("../src/changes.js");
const { Chat } = require("../src/chat.js");
const { chooseChat } = require("../src/chats.js");
const { Connection } = require("../src/connection.js");
const { placeIn, placeOf, readLink, toChoose } = require("../src/places.js");
const { findProgram } = require("../src/program.js");
const { readQuestion } = require("../src/questions.js");
const { Selected } = require("../src/selected.js");
const { modelIn, readPage, saveKey, signIn, signIns } = require("../src/signin.js");
const { Suggestions, linesAround } = require("../src/suggestions.js");

const kestrel = () => {
  const name = process.platform === "win32" ? "kestrel.exe" : "kestrel";
  return process.env.KESTREL_BIN ?? path.resolve(__dirname, "../../../target/debug", name);
};

/** A folder that is removed after the test. */
function folder(t) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "kestrel-vscode-")));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }));
  return dir;
}

/** A chat with a real Kestrel and a model that gives `answer(request, number)`, as text for a gap. */
async function chatWith(t, answer, args = ["--mode", "workspace-write"]) {
  const [home, cwd] = [folder(t), folder(t)];
  const asked = [];
  const model = http.createServer((request, response) => {
    let body = "";
    request.on("data", (data) => (body += data));
    request.on("end", async () => {
      asked.push(JSON.parse(body));
      const delta = await answer(asked.at(-1), asked.length - 1);
      if (request.url.endsWith("/fim/completions")) {
        response.writeHead(200, { "content-type": "application/json" });
        response.end(JSON.stringify({ choices: [{ text: delta }] }));
        return;
      }
      const event = JSON.stringify({ choices: [{ delta, finish_reason: "stop" }] });
      response.writeHead(200, { "content-type": "text/event-stream" });
      response.end(`data: ${event}\n\ndata: [DONE]\n\n`);
    });
  });
  await new Promise((resolve) => model.listen(0, "127.0.0.1", resolve));
  const url = `http://127.0.0.1:${model.address().port}/v1`;
  const env = { ...process.env, HOME: home, USERPROFILE: home, KESTREL_CREDENTIAL_STORE: "file" };
  delete env.XDG_CONFIG_HOME;
  delete env.XDG_DATA_HOME;
  const suggesting = [
    `suggestion_model = "small"\n[profiles.small]\nprovider = "openai"\nmodel = "small"`,
    `base_url = "${url}"\napi_key = "k"\n`,
  ].join("\n");
  fs.writeFileSync(path.join(home, "suggesting.toml"), suggesting);
  if (args[0] === "suggesting") args = ["--config", path.join(home, "suggesting.toml")];
  let chat;
  const connection = new Connection(kestrel(), {
    args: ["--model", "openai/made-up", "--base-url", url, "--api-key", "k", ...args],
    env,
    ask: (question) => chat.ask(question),
  });
  const isEnded = new Promise((resolve) => connection.once("end", resolve));
  t.after(async () => {
    connection.close();
    await isEnded;
    model.closeAllConnections();
    model.close();
  });
  assert.equal((await connection.initialize("0.0.0")).name, "kestrel");
  chat = new Chat(connection, cwd);
  return { chat, cwd, asked, connection };
}

const call = (name, args, id = "c") => ({
  tool_calls: [{ index: 0, id, type: "function", function: { name, arguments: JSON.stringify(args) } }],
});
const until = (chat, event) => new Promise((resolve) => chat.once(event, resolve));

test("a chat shows what is said and done, and goes on later", async (t) => {
  const { chat, cwd, asked, connection } = await chatWith(t, (_, n) =>
    n === 0 ? call("write_file", { path: "a.txt", content: "one\ntwo\n" }) : { content: "It is **done**." },
  );
  await chat.start();
  assert.deepEqual(chat.options.map(({ id }) => id).slice(0, 2), ["mode", "model"]);
  await until(chat, "state");
  assert.ok(chat.commands.some(({ name }) => name === "undo"));
  if (!chat.context) await until(chat, "state");
  const { used, compactAt, parts } = chat.context;
  assert.ok(used > 0 && used < compactAt, JSON.stringify(chat.context));
  assert.ok(parts.some(({ name, tokens }) => name === "tools" && tokens > 0));

  fs.writeFileSync(path.join(cwd, "b c.txt"), "x");
  const files = [
    { path: path.join(cwd, "b c.txt") },
    { path: path.join(cwd, "b c.txt"), lines: "1-2", text: "the selection" },
  ];
  await chat.send("Write a file", files);
  const [said, tool, answer] = chat.items;
  assert.deepEqual(said.attached.map(({ name }) => name), ["b c.txt", "b c.txt:1-2"]);
  const request = JSON.stringify(asked[0].messages);
  assert.ok(request.includes("See `b c.txt`") && request.includes("the selection"), request);
  assert.equal(tool.status, "completed");
  // Windows can have a short name for the folder, and Kestrel answers with the real one.
  assert.equal(placeOf(cwd, tool.path)?.name, "a.txt", tool.path);
  assert.deepEqual(tool.lines.lines, [["+", "one"], ["+", "two"]]);
  assert.equal(answer.text, "It is **done**.");
  assert.equal(chat.isBusy, false);
  assert.equal(chat.title, "Write a file");
  assert.ok(chat.context.used > used);
  assert.ok(chat.context.parts.some(({ name }) => name === "tool results"));

  // The same chat in a new view.
  chat.close();
  const again = new Chat(connection, cwd);
  await again.load(chat.id, chat.title);
  assert.deepEqual(again.items.map(({ kind }) => kind), ["user", "tool", "agent"]);
  const [, step] = again.items;
  assert.deepEqual([step.title, step.status, step.durationMs], ["Edited a.txt", "completed", undefined]);
  assert.deepEqual(step.lines.lines, tool.lines.lines);
  assert.equal(tool.title, step.title);
  assert.deepEqual(await again.writtenBefore(), [again.items[0].text]);
  assert.equal(again.canUndo, true);
  await again.send("/undo");
  assert.match(again.items.at(-1).text, /1 file/);
  assert.equal(fs.existsSync(path.join(cwd, "a.txt")), false);
  again.close();
  const undone = new Chat(connection, cwd);
  await undone.load(chat.id);
  assert.equal(undone.canUndo, false);
});

test("an earlier chat shows neither a change that waited nor Kestrel's own words", async (t) => {
  const write = call("write_file", { path: "a.txt", content: "one\n" });
  const { chat, cwd, connection } = await chatWith(t, (_, n) => {
    // The first one waits, as the message has a question in it.
    if (n < 2) return write;
    if (n === 2) return { content: "Done." };
    setTimeout(() => chat.stop());
    return new Promise(() => {});
  });
  await chat.start();
  await chat.send("Can you add a.txt?");
  await chat.send("Tell me a story");
  const shown = ({ items }) => items.map(({ kind, title, text }) => [kind, title ?? text]);
  const expected = [
    ["user", "Can you add a.txt?"],
    ["tool", "Edited a.txt"],
    ["agent", "Done."],
    ["user", "Tell me a story"],
    ["note", "Stopped"],
  ];
  assert.deepEqual(shown(chat), expected);
  chat.close();
  const again = new Chat(connection, cwd);
  await again.load(chat.id, chat.title);
  assert.deepEqual(shown(again), expected);
});

test("a chat goes back to before a message, with or without the files", async (t) => {
  const { chat, cwd, connection, asked } = await chatWith(t, (_, n) => {
    if (n === 1) return call("write_file", { path: "a.txt", content: "one\n" });
    if (n === 4) return call("write_file", { path: "a.txt", content: "two\n" });
    return { content: "Fine." };
  });
  const text = () => fs.readFileSync(path.join(cwd, "a.txt"), "utf8");
  const kinds = ({ items }) => items.map(({ kind }) => kind);
  await chat.start();
  await chat.send("Hello");
  const attached = [{ path: path.join(cwd, "b.txt"), lines: "1-2", text: "the selection" }];
  await chat.send("Write it", attached);
  await chat.send("Hello");
  await chat.send("Write it again");
  assert.equal(text(), "two\n");

  const last = await chat.findMessage(chat.items.findLastIndex(({ kind }) => kind === "user"));
  assert.deepEqual(await chat.goBack(last, true), { text: "Write it again", attached: [] });
  assert.equal(text(), "two\n");
  assert.deepEqual(kinds(chat), ["user", "agent", "user", "tool", "agent", "user", "agent"]);

  // What was attached comes back too.
  assert.deepEqual(await chat.goBack(await chat.findMessage(2), false), { text: "Write it", attached });
  assert.equal(fs.existsSync(path.join(cwd, "a.txt")), false);
  assert.deepEqual(kinds(chat), ["user", "agent", "note"]);
  assert.match(chat.items[2].text, /a\.txt/);
  assert.equal(chat.canUndo, false);
  await chat.send("Go on");
  const said = JSON.stringify(asked.at(-1).messages);
  assert.ok(!said.includes("Write it") && said.includes("Hello"), said);

  // The same in a saved chat, which does not know what was attached.
  chat.close();
  const again = new Chat(connection, cwd);
  await again.load(chat.id, chat.title);
  assert.deepEqual(await again.goBack(await again.findMessage(0), false), { text: "Hello", attached: [] });
  assert.deepEqual(again.items, []);
  await assert.rejects(again.goBack({ at: 0, number: 1, text: "Hello" }, false), /not there any more/);
});

test("a message to go back to is certain, or none", () => {
  const user = (text, attached) => ({ kind: "user", text, attached });
  const items = [user("a"), { kind: "agent", text: "b" }, user("/undo"), user("b", [{}]), user("a")];
  const known = (...texts) => texts.reverse().map((text) => ({ text }));
  const number = (at, messages) => numberOf(items, items[at], messages);
  assert.deepEqual([0, 2, 3, 4].map((at) => number(at, known("a", "b\n\nSee c", "a"))), [3, undefined, 2, 1]);
  // Kestrel knows one of the two only, and not which.
  assert.deepEqual([0, 4].map((at) => number(at, known("a"))), [undefined, undefined]);
  assert.equal(number(0, known("something else")), undefined);
});

test("a chat begins in Manual, unless the user chose another mode", async (t) => {
  const answer = () => ({ content: "Fine." });
  const { chat, cwd } = await chatWith(t, answer, []);
  // The settings of a project do not count as the user's choice.
  fs.writeFileSync(path.join(cwd, "kestrel.toml"), 'default_mode = "workspace-write"\n');
  await chat.start();
  assert.equal(chat.mode, "interactive");
  const { chat: own } = await chatWith(t, answer, ["--mode", "workspace-write"]);
  await own.start();
  assert.equal(own.mode, "workspace-write");
});

test("the time of a turn leaves out the wait for the user", async (t) => {
  t.mock.timers.enable({ apis: ["Date"], now: 1_000_000 });
  const connection = new EventEmitter();
  let end;
  connection.request = () => new Promise((resolve) => (end = resolve));
  const chat = new Chat(connection, "/project");
  chat.id = "s";
  const sent = chat.send("go");
  const pass = (ms) => t.mock.timers.tick(ms);
  pass(2_000);
  const toolCall = { toolCallId: "c", title: "Running ls" };
  chat._update({ sessionUpdate: "tool_call", status: "in_progress", ...toolCall });
  const answered = chat.ask({ toolCall, options: [{ optionId: "once", name: "Allow once", kind: "allow_once" }] });
  pass(60_000);
  chat.answer(1, "once");
  await answered;
  pass(1_000);
  chat._update({ sessionUpdate: "tool_call_update", toolCallId: "c", status: "completed", title: "Ran ls" });
  chat._update({ sessionUpdate: "agent_message_chunk", content: { text: "Done." } });
  pass(500);
  end({ stopReason: "end_turn" });
  await sent;

  const { groupTurns } = await import("../media/format.js");
  const [turn] = groupTurns(chat.items);
  assert.equal(turn.blocks[0].durationMs, 3_000);
  assert.equal(turn.durationMs, 3_500);
  assert.equal(chat.items[1].title, "Ran ls");
  assert.equal(chat.items[1].durationMs, 1_000);
});

test("the files to choose from are those of the project", () => {
  const names = [".gitignore", ".kestrel/sessions/s.json", ".kestrel/skills/a/SKILL.md", "b.txt", "lib/.kestrel/audit.jsonl", "a.txt"];
  const chosen = toChoose(names.map((name) => ({ name })));
  assert.deepEqual(chosen.map(({ name }) => name), ["a.txt", "b.txt", ".gitignore", ".kestrel/skills/a/SKILL.md"]);
});

test("an older Kestrel does not say how full the context is", async (t) => {
  const { chat } = await chatWith(t, () => ({ content: "Fine." }));
  chat._update({ sessionUpdate: "usage_update", used: 5, size: 10 });
  assert.equal(chat.context, undefined);
});

test("a project behind a link has its own files", async (t) => {
  const { cwd, asked, connection } = await chatWith(t, (_, n) =>
    n === 0 ? call("write_file", { path: "a.txt", content: "one\n" }) : { content: "Done." },
  );
  fs.writeFileSync(path.join(cwd, "b.txt"), "");
  const link = path.join(folder(t), "link");
  // Windows lets everybody make junctions, and only some people links.
  fs.symlinkSync(cwd, link, "junction");
  const chat = new Chat(connection, link);
  await chat.start();
  await chat.send("Write a file", [{ path: path.join(link, "b.txt") }]);
  assert.match(asked[0].messages.at(-1).content, /See `b\.txt`/);
  const { path: file } = chat.items.find(({ kind }) => kind === "tool");
  assert.equal(placeOf(link, file)?.name, "a.txt", file);
  assert.equal(chat.change(1).path, file);
});

test("a question waits for the answer of the user", async (t) => {
  const command = call("bash", { command: "echo hello-there" });
  const { chat, asked } = await chatWith(t, (_, n) => (n % 2 ? { content: "Fine." } : command), ["--mode", "interactive"]);
  await chat.start();
  for (const [choice, words, status, output] of [
    ["no", undefined, "failed", /denied/],
    [undefined, "Use printf instead", "failed", /The user said: Use printf instead/],
    ["once", undefined, "completed", /hello-there/],
  ]) {
    const turn = chat.send("Say hello");
    await until(chat, "ask");
    const number = chat.items.findLastIndex(({ kind }) => kind === "tool");
    const { question } = chat.items[number];
    assert.equal(question.heading, "Run this command?");
    assert.equal(question.code, "echo hello-there");
    assert.equal(question.takesOwnWords, true);
    if (choice) assert.ok(question.choices.some(({ id }) => id === choice));
    assert.ok(chat.isAsking);
    chat.answer(number, choice, words);
    await turn;
    assert.equal(chat.items[number].status, status);
    assert.equal(chat.items[number].question, undefined);
    if (words) assert.equal(chat.items[number].answered, words);
    assert.match(JSON.stringify(asked.at(-1).messages.at(-1)), output);
  }
});

test("the model gets a choice or the user's own words", async (t) => {
  const asks = call("ask_user", { question: "Tabs or `spaces`?", options: ["Tabs", "Spaces"] });
  const { chat, asked } = await chatWith(t, (_, n) => (n % 2 ? { content: "Fine." } : asks));
  await chat.start();
  for (const [choice, words, told] of [["1", undefined, "Spaces"], [undefined, "Two spaces", "Two spaces"], ["none", undefined, "No answer"]]) {
    const turn = chat.send("Ask me");
    await until(chat, "ask");
    const number = chat.items.findLastIndex(({ kind }) => kind === "tool");
    const { question } = chat.items[number];
    assert.deepEqual([question.heading, question.isPermission, question.takesOwnWords], ["Tabs or `spaces`?", false, true]);
    chat.answer(number, choice, words);
    await turn;
    assert.equal(chat.items[number].answered, told);
    const answer = asked.at(-1).messages.at(-1).content;
    assert.match(answer, choice === "none" ? /gave no answer/ : new RegExp(`The user answered: ${told}`));
  }
});

test("a question for permission keeps all that Kestrel says", () => {
  const choices = ["allow_once", "allow_always", "reject_once"].map((kind) => ({ kind }));
  const read = (text, fence = "```") => {
    const { heading, code, more } = readQuestion("title", `${fence}\n${text}\n${fence}`, choices);
    return [heading, code, more].filter(Boolean);
  };
  assert.deepEqual(read("run command `ls` with network access\nIt can then send anywhere."), [
    "Run this command?", "ls", "With network access\nIt can then send anywhere.",
  ]);
  // A command cannot look shorter than it is.
  assert.deepEqual(read("run command `echo `x`\nAll of it is harmless`", "````"), [
    "Run this command?", "echo `x`\nAll of it is harmless",
  ]);
  assert.deepEqual(read("open the website a.com\nhttps://a.com/b"), ["Open a.com?", "https://a.com/b"]);
  assert.deepEqual(read('use external tool db__drop\nwith {"a": 1}'), ["Use the tool db__drop?", '{"a": 1}']);
  assert.deepEqual(read("something else\nand more"), ["Something else", "and more"]);
  assert.equal(readQuestion("write to a.txt", "", choices).heading, "Write to a.txt?");
  // The model cannot make its question look like one for permission.
  const { heading } = readQuestion("", "run command `ls`", [{ kind: "allow_once" }, { kind: "allow_once" }, { kind: "reject_once" }]);
  assert.equal(heading, "run command `ls`");
});

test("a turn can be stopped, steered mid-turn, and messages can wait for its end", async (t) => {
  let release;
  const held = new Promise((resolve) => (release = resolve));
  const { chat, asked } = await chatWith(t, async (_, n) => {
    if (n === 0) await held;
    return { content: `Answer ${n}` };
  });
  await chat.start();
  const first = chat.send("first");
  await chat.send("second", [], { queue: true });
  await chat.send("third", [], { queue: true });
  chat.dropQueued(1);
  assert.deepEqual(chat.queue.map(({ text }) => text), ["second"]);
  release();
  await first;
  assert.deepEqual(chat.items.map(({ text }) => text), ["first", "Answer 0", "second", "Answer 1"]);

  // Mid-turn send steers the running turn instead of waiting until it finishes.
  let releaseTool;
  const heldTool = new Promise((resolve) => (releaseTool = resolve));
  const { chat: steerChat, asked: steerAsked } = await chatWith(t, async (_, n) => {
    if (n === 0) {
      await heldTool;
      return call("read_file", { path: "missing.txt" });
    }
    return { content: "Steered done" };
  });
  await steerChat.start();
  const steeringTurn = steerChat.send("start work");
  while (steerAsked.length === 0) await new Promise((r) => setTimeout(r, 10));
  await steerChat.send("switch focus now");
  assert.deepEqual(steerChat.queue, []);
  releaseTool();
  await steeringTurn;
  assert.ok(
    JSON.stringify(steerAsked.at(-1).messages).includes("switch focus now"),
    JSON.stringify(steerAsked.at(-1).messages),
  );

  const turn = chat.send("fourth");
  await chat.send("fifth", [], { queue: true });
  assert.deepEqual(chat.stop().map(({ text }) => text), ["fifth"]);
  await turn;
  assert.equal(chat.isBusy, false);
  assert.ok(asked.length <= 3);
});

test("a command waits for the end of the turn, and unread messages come back", async (t) => {
  let release;
  const held = new Promise((resolve) => (release = resolve));
  const { chat, asked } = await chatWith(t, async (_, n) => {
    if (n === 0) await held;
    return n === 1 ? new Promise(() => {}) : { content: "Fine." };
  });
  await chat.start();
  const turn = chat.send("first");
  while (asked.length === 0) await new Promise((r) => setTimeout(r, 10));
  await chat.send("/mode read-only");
  assert.deepEqual(chat.queue.map(({ text }) => text), ["/mode read-only"]);
  release();
  await turn;
  // It was run as a command, and the model never saw it.
  assert.equal(asked.length, 1);
  assert.equal(chat.options.find(({ id }) => id === "mode").value, "read-only");

  const stopped = chat.send("second");
  while (asked.length === 1) await new Promise((r) => setTimeout(r, 10));
  await chat.send("one more thing");
  assert.deepEqual(chat.queue, []);
  chat.stop();
  await stopped;
  assert.deepEqual(chat.stop().map(({ text }) => text), ["one more thing"]);
});

test("code is suggested at the cursor, and typing it asks nothing again", async (t) => {
  const { chat, cwd, asked } = await chatWith(t, () => "sum(a, b)", ["suggesting"]);
  await chat.start();
  assert.equal(chat.suggestionModel, "small");
  const told = [];
  const suggestions = new Suggestions({ chatFor: async () => chat, tell: (text) => told.push(text), pause: 1 });
  const at = (before, after, more) => ({
    file: path.join(cwd, "src", "a.js"),
    text: before + after,
    offset: before.length,
    ...more,
  });
  const others = [
    { file: path.join(cwd, "b.js"), text: "function sum(a, b) {}" },
    { file: path.join(path.dirname(cwd), "outside.js"), text: "not this" },
  ];
  assert.equal(await suggestions.suggest(at("const x = ", ";\n", { others })), "sum(a, b)");
  assert.equal(asked[0].suffix, ";\n");
  assert.match(asked[0].prompt, /^\/\/ b\.js\nfunction sum.*\/\/ src\/a\.js\nconst x = $/s);
  assert.doesNotMatch(asked[0].prompt, /not this/);
  assert.equal(await suggestions.suggest(at("const x = su", ";\n")), "m(a, b)");
  assert.equal(await suggestions.suggest(at("const x = sum(a, b)", ";\n")), undefined);
  // In a word, and when the user has typed on, nothing is asked.
  assert.equal(await suggestions.suggest(at("const y", "ear = 1")), undefined);
  assert.equal(await suggestions.suggest(at("const z = ", "", { isOver: () => true })), undefined);
  assert.equal(asked.length, 1);
  // Two at the same time ask one after another, and the answer to the first is enough for both.
  const both = [at("let y = ", ""), at("let y = s", "")].map((cursor) => suggestions.suggest(cursor));
  assert.deepEqual(await Promise.all(both), ["sum(a, b)", "um(a, b)"]);
  assert.equal(asked.length, 2);
  assert.deepEqual([told, chat.items], [[], []]);
});

test("a problem with suggestions is told once, and they rest", async (t) => {
  let tries = 0;
  const told = [];
  const chat = { cwd: folder(t), suggestionModel: undefined, suggest: () => Promise.reject(new Error("no money")) };
  const chatFor = async () => {
    tries += 1;
    return chat;
  };
  const suggestions = new Suggestions({ chatFor, tell: (text) => told.push(text), pause: 1 });
  const cursor = { file: path.join(chat.cwd, "a.js"), text: "a", offset: 1 };
  for (const _ of [1, 2]) assert.equal(await suggestions.suggest(cursor), undefined);
  assert.match(told[0], /suggestion_model/);
  assert.equal(tries, 1);
  chat.suggestionModel = "small";
  for (const _ of [1, 2]) await suggestions.suggest({ ...cursor, isAsked: true });
  assert.deepEqual([told[1], told.length, tries], ["No suggestions: no money", 2, 3]);
  suggestions.reset();
  await suggestions.suggest(cursor);
  assert.equal(told.length, 3);
  assert.equal(linesAround("0\n1\n2", 1), "0\n1\n2");
  assert.equal(linesAround("x\n".repeat(100), 50).split("\n").length, 41);
});

test("the mode and the model can be changed, and a wrong one is told", async (t) => {
  const { chat } = await chatWith(t, () => ({ content: "Done." }));
  await chat.start();
  await chat.setOption("mode", "read-only");
  assert.equal(chat.options.find(({ id }) => id === "mode").value, "read-only");
  await chat.setOption("mode", "made-up");
  assert.match(chat.items.at(-1).text, /no mode called/);
});

test("it is told why Kestrel ended", async (t) => {
  const { chat, connection } = await chatWith(t, () => new Promise(() => {}));
  await chat.start();
  const turn = chat.send("go");
  connection._process.kill();
  await turn;
  assert.equal(chat.items.at(-1).kind, "error");
  assert.match(chat.items.at(-1).text, /Kestrel (was ended|ended with)/);
  assert.equal(chat.isBusy, false);
  await assert.rejects(connection.request("session/list", {}), /not running/);

  const missing = new Connection(path.join(folder(t), "kestrel"));
  await assert.rejects(missing.initialize("0"), /ENOENT/);
});

test("earlier chats can be renamed, archived, brought back and deleted", async (t) => {
  const { chat, connection, cwd } = await chatWith(t, () => ({ content: "Done." }));
  await chat.start();
  await chat.send("first");
  const { id } = chat;
  chat.close();

  const on = {};
  const list = { show() {}, dispose() {}, selectedItems: [] };
  for (const name of ["TriggerButton", "TriggerItemButton", "Accept", "Hide"]) {
    list[`onDid${name}`] = (listener) => (on[name] = listener);
  }
  const window = {
    createQuickPick: () => list,
    showInputBox: async () => "Mine",
    showWarningMessage: async (_text, _how, yes) => yes,
  };
  const chosen = chooseChat({ window, ThemeIcon: class {} }, connection, cwd, "another");
  const shows = async (...labels) => {
    const now = () => list.items?.map(({ label }) => label).join();
    for (let i = 0; i < 200 && now() !== labels.join(); i++) await new Promise((done) => setTimeout(done, 50));
    assert.equal(now(), labels.join());
  };
  const press = (tooltip) => {
    const item = list.items[0];
    on.TriggerItemButton({ item, button: item.buttons.find((button) => button.tooltip === tooltip) });
  };
  await shows("first");
  press("Rename");
  await shows("Mine");
  press("Archive");
  await shows();
  on.TriggerButton();
  await shows("Mine");
  press("Bring back");
  await shows();
  on.TriggerButton();
  await shows("Mine");
  list.selectedItems = [list.items[0]];
  press("Delete");
  await shows();
  on.Accept();
  assert.equal((await chosen).sessionId, id);
});

test("only a full path is started, wherever a project puts a program", (t) => {
  const [home, project] = [folder(t), folder(t)];
  const { platform } = process;
  const name = platform === "win32" ? "kestrel.exe" : "kestrel";
  for (const dir of [path.join(home, ".cargo", "bin"), project]) {
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, name), "", { mode: 0o755 });
  }
  const own = path.join(home, ".cargo", "bin", name);
  const env = { PATH: [".", "", "bin", path.join(home, "none")].join(path.delimiter) };
  assert.equal(findProgram("", { env, home, platform }), own);
  assert.equal(findProgram(name, { env, home, platform }), undefined);
  assert.equal(findProgram(path.join(project, name), { env, home, platform }), path.join(project, name));
  assert.equal(findProgram(`~/.cargo/bin/${name}`, { env, home, platform }), path.join(home, ".cargo/bin", name));
  if (platform !== "win32") {
    fs.chmodSync(own, 0o644);
    assert.notEqual(findProgram("", { env, home, platform }), own);
  }
});

test("a chat works in the other folders of the window too", async (t) => {
  const other = folder(t);
  const file = path.join(other, "a.txt");
  fs.writeFileSync(file, "from the other folder");
  const { cwd, asked, connection } = await chatWith(t, (_, n) =>
    n === 0 ? call("read_file", { path: file }) : { content: "Done." },
  );
  const chat = new Chat(connection, cwd, [other]);
  await chat.start();
  await chat.send("Read it", [{ path: file }]);
  // The model gets paths with `/`, also on Windows.
  const { content } = asked[0].messages.at(-1);
  assert.ok(content.includes(file.replaceAll("\\", "/")), content);
  assert.match(JSON.stringify(asked[1].messages), /from the other folder/);
  // It is opened again without being told of them by Kestrel.
  chat.close();
  const again = new Chat(connection, cwd, [other]);
  await again.load(chat.id, chat.title);
  assert.equal(again.items[0].kind, "user");
  assert.equal(placeIn(chat, file).name, path.join(path.basename(other), "a.txt"));
  assert.equal(placeIn(chat, file).inAddedFolder, true);
  assert.equal(placeIn(chat, "b.txt").name, "b.txt");
  assert.equal(placeIn(chat, "b.txt").inAddedFolder, undefined);
  assert.equal(placeIn(chat, path.join(other, "..", "x")), undefined);
});

test("the end of a background command is told, also between messages", async (t) => {
  const { chat } = await chatWith(
    t,
    (_, n) => (n === 0 ? call("task_start", { command: "sleep 1; exit 3" }) : { content: "It runs." }),
    ["--mode", "workspace-write"],
  );
  await chat.start();
  const told = until(chat, "news");
  await chat.send("Start it");
  await told;
  const { kind, text } = chat.items.at(-1);
  assert.equal(kind, "note");
  assert.match(text, /`sleep 1; exit 3` ended with exit code 3/);
});

test("Chat.send does not strand a message if the active turn ends while steer is in flight", async () => {
  let promptCalls = 0;
  let resolveSteer;
  const fakeConnection = {
    on() {},
    off() {},
    async request(method, params) {
      if (method === "_kestrel/steer") {
        return new Promise((resolve) => {
          resolveSteer = resolve;
        });
      }
      if (method === "session/prompt") {
        promptCalls += 1;
        return { stopReason: "end_turn", prompt: params };
      }
      return {};
    },
  };
  const chat = new Chat(fakeConnection, "/tmp", []);
  chat.id = "sess-1";
  chat.isBusy = true;

  const pendingSend = chat.send("follow up");
  // Simulate the running turn ending before `_kestrel/steer` answers `{ steered: false }`.
  chat._endTurn();
  resolveSteer({ steered: false });
  await pendingSend;

  assert.equal(chat.queue.length, 0, "message must not stay stranded in queue when idle");
  assert.equal(promptCalls, 1, "message should start a new prompt turn immediately");
});

test("links lead to files of the project and nowhere else", () => {
  const { posix, win32 } = path;
  assert.deepEqual(placeOf("/p", "src/a.js", posix), { file: "/p/src/a.js", name: "src/a.js" });
  assert.equal(placeOf("/p", "/p/..a", posix).name, "..a");
  for (const other of ["../b", "/etc/passwd", "/p/../b", "."]) assert.equal(placeOf("/p", other, posix), undefined);
  for (const other of ["\\\\server\\share\\a", "//server/share/a", "D:\\a"]) {
    assert.equal(placeOf("C:\\p", other, win32), undefined);
  }
  assert.deepEqual(readLink("src/a%20b.js:12"), { path: "src/a b.js", line: 12 });
  assert.deepEqual(readLink("src/a.js#L3-L9"), { path: "src/a.js", line: 3 });
  assert.deepEqual(readLink("100%.txt"), { path: "100%.txt", line: undefined });

  const outside = fs.mkdtempSync(path.join(os.tmpdir(), "kestrel-place-out-"));
  const inside = fs.mkdtempSync(path.join(os.tmpdir(), "kestrel-place-in-"));
  try {
    const secret = path.join(outside, "secret.txt");
    fs.writeFileSync(secret, "top-secret");
    fs.symlinkSync(secret, path.join(inside, "escape.txt"));
    fs.writeFileSync(path.join(inside, "ok.txt"), "safe");
    assert.equal(placeOf(inside, "escape.txt"), undefined, "symlink escaping workspace must be rejected");
    assert.equal(placeOf(inside, "ok.txt")?.name, "ok.txt");
  } finally {
    fs.rmSync(inside, { recursive: true, force: true });
    fs.rmSync(outside, { recursive: true, force: true });
  }
});

test("a change is shown with the lines around it", () => {
  const change = changedLines("a\nb\nc\nd\ne\nf\n", "a\nb\nc\nD\ne\nf\n");
  assert.deepEqual(change.lines, [[" ", "b"], [" ", "c"], ["-", "d"], ["+", "D"], [" ", "e"], [" ", "f"]]);
  assert.deepEqual([change.added, change.removed, change.isAll], [1, 1, true]);
  assert.deepEqual(changedLines("a\na\n", "a\n").lines, [[" ", "a"], ["-", "a"]]);
  const long = changedLines(null, "x\n".repeat(5000));
  assert.deepEqual([long.lines.length, long.added, long.isAll], [200, 5000, false]);
});

test("what comes together with the id of a new chat is not lost", async () => {
  const connection = new EventEmitter();
  const commands = (name) => ({
    sessionUpdate: "available_commands_update",
    availableCommands: [{ name, description: "" }],
  });
  connection.request = () => {
    const answer = Promise.resolve({ sessionId: "this" });
    connection.emit("update", "this", commands("review"));
    connection.emit("update", "another", commands("wrong"));
    return answer;
  };
  const chat = new Chat(connection, "/project");
  await chat.start();
  assert.deepEqual(chat.commands.map(({ name }) => name), ["review"]);
});

test("queued messages can be edited or steered immediately and tool durations are captured", async () => {
  const steered = [];
  const connection = new EventEmitter();
  connection.request = async (method, params) => {
    if (method === "_kestrel/steer") {
      steered.push(params.text);
      return { steered: true };
    }
    return {};
  };
  const chat = new Chat(connection, "/project");
  chat.id = "sess-q";
  chat.isBusy = true;
  await chat.send("first queued", [], { queue: true });
  await chat.send("second queued", [], { queue: true });
  assert.deepEqual(chat.queue.map(({ text }) => text), ["first queued", "second queued"]);

  const edited = chat.editQueued(0);
  assert.equal(edited.text, "first queued");
  assert.deepEqual(chat.queue.map(({ text }) => text), ["second queued"]);

  await chat.steerQueued(0);
  assert.deepEqual(chat.queue, []);
  assert.deepEqual(steered, ["second queued"]);

  chat._update({ sessionUpdate: "tool_call", toolCallId: "c1", title: "Read a.rs", status: "in_progress" });
  chat._update({
    sessionUpdate: "tool_call_update",
    toolCallId: "c1",
    status: "completed",
    _meta: { kestrel: { durationMs: 1450 } },
  });
  const tool = chat.items.find(({ kind }) => kind === "tool");
  assert.equal(tool.durationMs, 1450);
});

test("VS Code UI helpers group interleaved work, aggregate edits, and tokenize code", async () => {
  const { formatDuration, groupTurns, highlightLines, isFileRef, splitChoiceLabel } = await import("../media/format.js");

  assert.equal(formatDuration(50), "");
  assert.equal(formatDuration(450), "450 ms");
  assert.equal(formatDuration(1400), "1 s");
  assert.equal(formatDuration(65000), "1 min 5 s");

  assert.deepEqual(splitChoiceLabel("(Recommended) Use SQLite"), { label: "Use SQLite", recommended: true });
  assert.deepEqual(splitChoiceLabel("Use SQLite (recommended)"), { label: "Use SQLite", recommended: true });
  assert.deepEqual(splitChoiceLabel("Use Postgres"), { label: "Use Postgres", recommended: false });

  assert.equal(isFileRef("src/acp.rs:42"), true);
  assert.equal(isFileRef("apps/desktop/src/App.tsx#L10-L20"), true);
  assert.equal(isFileRef("https://example.com/a.rs"), false);
  assert.equal(isFileRef("just_a_symbol"), false);

  const edit = { kind: "tool", title: "Editing a.rs", path: "/p/src/a.rs", lines: { added: 9, removed: 9, lines: [] } };
  const turns = groupTurns([
    { kind: "user", text: "Fix it", attached: [], at: 0, until: 4000 },
    { kind: "thought", text: "checking", at: 300 },
    { kind: "tool", title: "Read a.rs", status: "completed", durationMs: 40, at: 900 },
    { kind: "agent", text: "Found the issue.", at: 1000 },
    {
      kind: "tool",
      title: "Edit a.rs",
      status: "completed",
      durationMs: 50,
      at: 2000,
      path: "/p/src/a.rs",
      name: "src/a.rs",
      lines: { added: 3, removed: 1, lines: [] },
    },
    { ...edit, status: "failed", at: 2500 },
    { kind: "agent", text: "All fixed.", at: 3200 },
  ]);

  assert.equal(turns.length, 1);
  assert.deepEqual(turns[0].blocks.map((b) => b.kind), ["work", "agent", "work", "agent"]);
  // With the time in which the model was thinking.
  assert.equal(turns[0].blocks[0].durationMs, 1000);
  assert.equal(turns[0].blocks[2].durationMs, 1200);
  assert.equal(turns[0].durationMs, 4000);
  const read = { kind: "tool", title: "Read a.rs", status: "completed" };
  const isRunning = (isBusy) => groupTurns([{ kind: "user", text: "Go" }, read], isBusy)[0].blocks[0].running;
  assert.deepEqual([isRunning(true), isRunning(false)], [true, false]);
  assert.equal(turns[0].changes.length, 1);
  assert.deepEqual(turns[0].changes[0], { number: 4, path: "/p/src/a.rs", name: "src/a.rs", added: 3, removed: 1 });

  const tokens = highlightLines('const answer = 42; // hi', "ts")[0];
  assert.ok(tokens.some((t) => t.kind === "kw" && t.text === "const"));
  assert.ok(tokens.some((t) => t.kind === "num" && t.text === "42"));
  assert.ok(tokens.some((t) => t.kind === "com" && t.text.includes("// hi")));
});

test("multi-question progress parsing and background tracking work cleanly", async () => {
  const { splitQuestionProgress } = await import("../media/format.js");
  assert.deepEqual(splitQuestionProgress("[1/3] Which database?"), {
    step: { current: 1, total: 3 },
    text: "Which database?",
  });
  assert.deepEqual(splitQuestionProgress("Question 2/4: Target OS?"), {
    step: { current: 2, total: 4 },
    text: "Target OS?",
  });
  assert.deepEqual(splitQuestionProgress("Plain question?"), {
    step: null,
    text: "Plain question?",
  });

  const connection = new EventEmitter();
  connection.request = async () => ({});
  const chat = new Chat(connection, "/project");
  chat.id = "sess-bg";
  chat._update({
    sessionUpdate: "tool_call",
    toolCallId: "sub-1",
    title: "Researcher: scan repo",
    status: "in_progress",
    _meta: { kestrel: { tool: "subagent" } },
  });
  assert.equal(chat.backgrounds.length, 1);
  assert.equal(chat.backgrounds[0].status, "running");

  chat._update({
    sessionUpdate: "tool_call_update",
    toolCallId: "sub-1",
    status: "completed",
    content: [{ type: "content", content: { type: "text", text: "Done scanning." } }],
  });
  assert.equal(chat.backgrounds[0].status, "completed");
  assert.equal(chat.backgrounds[0].output, "Done scanning.");

  chat._update({
    sessionUpdate: "tool_call",
    toolCallId: "bg-1",
    title: "Start dev server",
    status: "in_progress",
    _meta: { kestrel: { tool: "task_start" } },
  });
  chat._update({ sessionUpdate: "tool_call_update", toolCallId: "bg-1", status: "completed" });
  assert.equal(chat.backgrounds[1].status, "running");
  connection.emit("taskEnded", "sess-bg", "`pnpm dev` ended with exit code 0");
  assert.equal(chat.backgrounds[1].status, "completed");
});

test("the end of a background command counts for that command", () => {
  const connection = new EventEmitter();
  connection.request = async () => ({});
  const chat = new Chat(connection, "/project");
  chat.id = "s";
  const start = (toolCallId, title, id) => {
    const _meta = { kestrel: { tool: "task_start" } };
    chat._update({ sessionUpdate: "tool_call", toolCallId, title, status: "in_progress", _meta });
    const content = id && [{ type: "content", content: { type: "text", text: `{\n  "id": "${id}",\n  "label": null` } }];
    chat._update({ sessionUpdate: "tool_call_update", toolCallId, status: "completed", content });
  };
  const statuses = () => chat.backgrounds.map(({ status }) => status);
  start("1", "node error-page.js", "task_1");
  start("2", "npm run dev", "task_2");

  const text = "The background command `node error-page.js` ended with exit code 0.";
  connection.emit("taskEnded", "s", text, { taskId: "task_1", exitCode: 0 });
  assert.deepEqual(statuses(), ["completed", "running"]);
  connection.emit("taskEnded", "s", "The background command `npm run dev` was ended by a signal.", {
    taskId: "task_2",
    exitCode: null,
  });
  assert.deepEqual(statuses(), ["completed", "failed"]);

  // An older Kestrel does not say which one it was, so with two of them it is not guessed.
  start("3", "a");
  start("4", "b");
  connection.emit("taskEnded", "s", "The background command `a` ended with exit code 0.", {});
  assert.deepEqual(statuses(), ["completed", "failed", "running", "running", "completed"]);
});

test("reusable VS Code Select helpers group provider models and navigate by key", async () => {
  const { moveByKey, normalizeSelectOptions, searchOptions } = await import("../media/select.js");

  const opts = normalizeSelectOptions([
    { value: "anthropic/claude-sonnet-4-6", name: "anthropic/claude-sonnet-4-6" },
    { value: "openai/gpt-5.4", name: "openai/gpt-5.4" },
    { value: "anthropic/claude-opus-4-6", name: "anthropic/claude-opus-4-6" },
  ]);
  assert.deepEqual(
    opts.map(({ group, label }) => `${group}:${label}`),
    ["Anthropic:claude-sonnet-4-6", "Anthropic:claude-opus-4-6", "OpenAI:gpt-5.4"],
  );
  assert.deepEqual(searchOptions(opts, "OPUS anthropic"), [1]);
  assert.deepEqual(searchOptions(opts, " "), [0, 1, 2]);

  const labels = ["Manual", "Accept edits", "Read only"];
  assert.equal(moveByKey(labels, 0, "ArrowDown"), 1);
  assert.equal(moveByKey(labels, 0, "ArrowUp"), 2);
  assert.equal(moveByKey(labels, 1, "Home"), 0);
  assert.equal(moveByKey(labels, 0, "End"), 2);
  assert.equal(moveByKey(labels, 0, "r"), 2);
  assert.equal(moveByKey(labels, 0, "z"), null);
});

test("selected code goes with one message, unless it holds keys or is not of the project", () => {
  const selected = new Selected();
  const editor = (fsPath, text = "one\ntwo", end = { line: 2, character: 3 }, scheme = "file") => ({
    document: { uri: { scheme, fsPath }, getText: () => text },
    selection: { isEmpty: !text, start: { line: 1, character: 0 }, end },
  });
  const isOurs = (file) => file.startsWith("/p/");
  const now = (one, attached = []) => selected.now(one, attached, isOurs);
  const code = { path: "/p/a.js", lines: "2-3", text: "one\ntwo" };
  assert.deepEqual(now(editor("/p/a.js")), code);
  assert.equal(now(editor("/p/a.js", "one\n", { line: 2, character: 0 })).lines, "2");
  assert.equal(now(editor("/p/a.js"), [code]), undefined);
  assert.equal(now(editor("/p/.env.example")).lines, "2-3");
  for (const file of ["/p/.env", "/p/.env.local", "/p/prod.env", "/p/.envrc", "/else/a.js"]) {
    assert.equal(now(editor(file)), undefined, file);
  }
  for (const text of ["", " \n", "x".repeat(50_001)]) assert.equal(now(editor("/p/a.js", text)), undefined);
  assert.equal(now(editor("/p/a.js", "one", undefined, "output")), undefined);
  assert.equal(now(undefined), undefined);

  // It is sent or removed, and stays in the editor. Then the user selects again.
  selected.finish(code);
  assert.equal(now(editor("/p/a.js")), undefined);
  assert.equal(now(editor("/p/b.js")).path, "/p/b.js");
  selected.renew("/p/a.js");
  assert.deepEqual(now(editor("/p/a.js")), code);
});

/** A home without keys, and a provider that takes one key. */
async function provider(t, accepts = "good-key-12345") {
  const server = http.createServer((request, response) => {
    const isGood = request.headers["x-api-key"] === accepts;
    response.writeHead(isGood ? 200 : 401, { "content-type": "application/json" });
    response.end(JSON.stringify(isGood ? { data: [] } : { error: { message: "no" } }));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  const home = folder(t);
  const url = `http://127.0.0.1:${server.address().port}`;
  const own = { HOME: home, USERPROFILE: home, KESTREL_CREDENTIAL_STORE: "file", ANTHROPIC_BASE_URL: url };
  const env = { ...process.env, ...own };
  for (const name of ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "ANTHROPIC_API_KEY", "KESTREL_CONFIG"]) delete env[name];
  return { env, server };
}

// Windows always gives the folder of the real user, whose keys are not for a test.
const elsewhere = { skip: process.platform === "win32" };
test("a key is saved only if the provider takes it, or the user is sure", elsewhere, async (t) => {
  const { env, server } = await provider(t);
  const find = async () => (await signIns(kestrel(), { env })).find(({ id }) => id === "anthropic");
  const to = await find();
  assert.equal(to.source, null);
  assert.match(to.keyUrl, /^https:/);
  await assert.rejects(saveKey(kestrel(), to, "bad-key-123456", { env }), {
    message: `${to.name} does not accept this key.`,
  });
  assert.equal((await find()).source, null);
  const said = await saveKey(kestrel(), to, "good-key-12345", { env });
  const { model, isNew } = modelIn(said);
  assert.match(model, /^anthropic\/claude-/);
  assert.equal(isNew, true);
  assert.deepEqual(modelIn(`A key.\nStill using ${model}.\n`), { model, isNew: false });
  assert.deepEqual(modelIn("Saved.\n"), { model: undefined, isNew: false });
  assert.ok((await find()).source);

  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
  await assert.rejects(saveKey(kestrel(), to, "other-key-12345", { env }), { canSkip: true });
  await saveKey(kestrel(), to, "other-key-12345", { env, isSure: true });
});

test("the page of ChatGPT is read from what Kestrel prints", () => {
  const url = "https://auth.openai.com/oauth/authorize?scope=openid%20email&state=a";
  const wait = "Waiting for sign-in to complete ...\n";
  const shown = `Open this URL in your browser to sign in with ChatGPT:\n  ${url}\n`;
  assert.deepEqual(readPage(shown), { url, code: undefined, isReady: false });
  assert.deepEqual(readPage(shown + wait), { url, code: undefined, isReady: true });
  const device = `To sign in with ChatGPT, open:\r\n  https://a.example/codex\r\nAnd enter code: AB-12\r\n${wait}`;
  assert.deepEqual(readPage(device), { url: "https://a.example/codex", code: "AB-12", isReady: true });
});

test("nothing happens if no provider is chosen", async () => {
  let items;
  const window = { showQuickPick: async (all) => void (items = all) };
  assert.equal(await signIn({ window }, kestrel()), undefined);
  assert.deepEqual([items[0].to.id, items.length > 5], ["chatgpt", true]);
});
