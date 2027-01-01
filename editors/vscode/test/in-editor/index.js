"use strict";

// Runs inside VS Code; ../editor.js starts it. The model gives one change, and then a question.

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vscode = require("vscode");

async function until(what, isTrue) {
  for (const end = Date.now() + 20_000; Date.now() < end; ) {
    const value = isTrue();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`waited too long: ${what}`);
}

exports.run = async () => {
  const extension = vscode.extensions.all.find(({ packageJSON }) => packageJSON.name === "kestrel");
  const { chat: view } = await extension.activate();
  const cwd = vscode.workspace.workspaceFolders[0].uri.fsPath;
  const posted = [];
  const post = view.post.bind(view);
  view.post = (message) => {
    posted.push(message);
    post(message);
  };

  // The page says that it is ready, which starts Kestrel.
  await vscode.commands.executeCommand("kestrel.open");
  await until("a chat", () => view.chat?.id || view.problem);
  assert.equal(view.problem, undefined, view.problem?.text);
  assert.ok(posted.some(({ type }) => type === "all"));
  await until("the commands", () => view.chat.commands.length);
  // A chat asks before each change, until the user chooses something else.
  assert.equal(view.chat.mode, "interactive");
  await view.receive({ type: "option", id: "mode", value: "accept-edits" });

  // Changes that are not saved yet count too.
  const file = vscode.Uri.file(path.join(cwd, "a.txt"));
  const editor = await vscode.window.showTextDocument(file);
  await editor.edit((edit) => edit.insert(new vscode.Position(0, 0), "zero\n"));
  editor.selection = new vscode.Selection(0, 0, 2, 0);
  await until("the selected code", () => posted.at(-1)?.state?.selected === "a.txt:1-2");
  await vscode.commands.executeCommand("kestrel.addSelection");
  assert.deepEqual(view.state().attached, ["a.txt:1-2"]);
  assert.equal(view.state().selected, undefined);
  await view.receive({ type: "send", text: "Change it" });
  const { chat } = view;
  assert.equal(fs.readFileSync(file.fsPath, "utf8"), "zero\none\nTWO\n");
  const number = chat.items.findIndex(({ change }) => change);
  assert.equal(view.itemFor(chat.items[number]).name, "a.txt");
  assert.equal(view.itemFor(chat.items[number]).change, undefined);

  await view.receive({ type: "compare", number });
  const tab = await until("the comparison", () => {
    const { input } = vscode.window.tabGroups.activeTabGroup.activeTab ?? {};
    return input instanceof vscode.TabInputTextDiff && input;
  });
  const text = async (uri) => (await vscode.workspace.openTextDocument(uri)).getText();
  assert.deepEqual([await text(tab.original), await text(tab.modified)], ["two", "TWO"]);
  await view.receive({ type: "open", target: "a.txt:3" });
  await until("the file", () => vscode.window.activeTextEditor?.selection.active.line === 2);

  // What is suggested shows at the cursor, and can be taken over.
  const code = vscode.Uri.file(path.join(cwd, "b.js"));
  fs.writeFileSync(code.fsPath, "");
  const other = await vscode.window.showTextDocument(code);
  await other.edit((edit) => edit.insert(new vscode.Position(0, 0), "let x = th"));
  await vscode.commands.executeCommand("cursorEnd");
  const line = () => other.document.getText();
  for (let tries = 0; line() === "let x = th" && tries < 50; tries += 1) {
    await vscode.commands.executeCommand("editor.action.inlineSuggest.trigger");
    await new Promise((resolve) => setTimeout(resolve, 200));
    await vscode.commands.executeCommand("editor.action.inlineSuggest.commit");
  }
  assert.equal(line(), "let x = three + four");
  await other.document.save();

  // An answer to a question.
  const turn = view.receive({ type: "send", text: "Run it" });
  await until("the question", () => chat.isAsking);
  await until("the mark", () => view.view.badge?.value === 1);
  const asked = chat.items.findIndex(({ question }) => question);
  await view.receive({ type: "answer", number: asked, choice: "once" });
  await turn;
  assert.equal(chat.items[asked].status, "completed");
  await until("no mark", () => !view.view.badge?.value);

  // It goes on with the same chat after a restart, and a new one is empty.
  const model = () => view.chat.options.find(({ id }) => id === "model").value;
  const usual = model();
  await view.receive({ type: "option", id: "model", value: "small" });
  await vscode.commands.executeCommand("kestrel.restart");
  assert.equal(view.chat.id, chat.id);
  assert.equal(view.chat.items[0].text.startsWith("Change it"), true);
  assert.equal(view.chat.items.filter(({ kind }) => kind === "tool").length, 2);
  assert.equal(view.chat.mode, "accept-edits");
  assert.match(model(), /small/);

  // Going back asks first, and can undo the changes.
  const { showWarningMessage } = vscode.window;
  let answer;
  vscode.window.showWarningMessage = async (...asked) => asked.find((one) => one === answer);
  const restored = () => posted.findLast(({ type }) => type === "restore")?.text;
  await view.receive({ type: "goBack", number: 0 });
  assert.equal(view.chat.items.length > 1, true);
  answer = "Go Back and Undo Changes";
  await view.receive({ type: "goBack", number: 0 });
  assert.equal(fs.readFileSync(file.fsPath, "utf8"), "zero\none\ntwo\n");
  assert.match(restored(), /^Change it/);
  assert.deepEqual(view.chat.items.map(({ kind }) => kind), ["note"]);

  await vscode.commands.executeCommand("kestrel.newChat");
  assert.notEqual(view.chat.id, chat.id);
  assert.equal(view.chat.items.length, 0);
  assert.equal(model(), usual);
  // Selected code goes with the message by itself, unless it is removed, and comes back with it.
  await vscode.window.showTextDocument(file);
  const select = async () => {
    await vscode.commands.executeCommand("cursorTop");
    await vscode.commands.executeCommand("cursorDownSelect");
    await vscode.commands.executeCommand("cursorRightSelect");
    await until("the selected code", () => view.state().selected === "a.txt:1-2");
  };
  await select();
  await view.receive({ type: "detachSelection" });
  assert.equal(view.state().selected, undefined);
  await select();
  // It stays while the user writes in the chat.
  await vscode.commands.executeCommand("kestrel.chat.focus");
  await new Promise((resolve) => setTimeout(resolve, 500));
  assert.equal(view.state().selected, "a.txt:1-2");
  await view.receive({ type: "send", text: "Explain it" });
  const saved = fs.readFileSync(path.join(cwd, ".kestrel", "sessions", `${view.chat.id}.json`), "utf8");
  const said = JSON.parse(saved).messages.flatMap(({ parts }) => parts.map(({ text }) => text ?? ""));
  assert.match(said.find((text) => text.startsWith("Explain it")), /See lines 1-2 of `a\.txt`[^]*a\.txt:\n```\nzero\n/);
  assert.deepEqual(view.chat.items[0].attached, [{ name: "a.txt:1-2" }]);
  assert.equal(view.chat.items.at(-1).text, "It has three lines.");
  assert.deepEqual([view.state().attached, view.state().selected], [[], undefined]);
  answer = "Go Back, Keep Files";
  await view.receive({ type: "goBack", number: 0 });
  assert.equal(restored(), "Explain it");
  assert.deepEqual(view.state().attached, ["a.txt:1-2"]);
  assert.deepEqual(view.chat.items, []);
  vscode.window.showWarningMessage = showWarningMessage;
  // The arrow keys bring these back.
  const isEarlier = ({ type, messages }) => type === "earlier" && messages.some((text) => text.startsWith("Change it"));
  await until("the earlier messages", () => posted.some(isEarlier));

  // Without the program, it says what to do.
  const settings = vscode.workspace.getConfiguration("kestrel");
  await settings.update("path", path.join(cwd, "missing"), vscode.ConfigurationTarget.Global);
  await until("the problem", () => view.problem);
  assert.match(view.problem.text, /There is no program at/);
  assert.deepEqual(view.problem.actions.map(({ does }) => does), ["install", "settings", "restart"]);
};
