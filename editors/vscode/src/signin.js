"use strict";

const { spawn } = require("node:child_process");
const os = require("node:os");
const { StringDecoder } = require("node:string_decoder");

const TOO_OLD = "This needs a newer version of Kestrel. Update it, and try again.";

/**
 * Runs Kestrel for one command, and promises what it printed. `input` goes to its standard input, so
 * that a key is never an argument, which other programs can see.
 */
function run(program, args, { input = "", onText = () => {}, signal, env = process.env } = {}) {
  return new Promise((resolve, reject) => {
    const { ELECTRON_RUN_AS_NODE, ...own } = env;
    // Not in the project, as nothing of it counts for a sign-in.
    const child = spawn(program, args, { cwd: os.homedir(), env: own, signal, windowsHide: true });
    const read = (stream, onMore) => {
      const decoder = new StringDecoder("utf8");
      stream.on("data", (data) => onMore(decoder.write(data)));
    };
    let [text, problem] = ["", ""];
    read(child.stdout, (more) => onText((text += more)));
    read(child.stderr, (more) => (problem += more));
    child.on("error", reject);
    child.on("close", (code) => {
      if (code === 0) resolve(text);
      else reject(new Error(/^(?:Error|error): ([^]+)/m.exec(problem)?.[1].trim() || `Kestrel ended with code ${code}`));
    });
    // It can end before it reads.
    child.stdin.on("error", () => {});
    child.stdin.end(input);
  });
}

/** What the user can sign in to: each with `id`, `name`, and `source` if that was done before. */
async function signIns(program, options) {
  try {
    return JSON.parse(await run(program, ["auth", "list", "--json"], options));
  } catch (error) {
    throw error.message.includes("--json") ? new Error(TOO_OLD) : error;
  }
}

/** The model of new chats after a sign-in, and whether that changed. */
function modelIn(text) {
  const [, changed, same] = /^(?:Using (\S+) from now on|Still using (\S+)\.$)/m.exec(text) ?? [];
  return { model: changed ?? same, isNew: Boolean(changed) };
}

/** Checks a key and saves it, where the user's other keys are. Promises what Kestrel printed. */
async function saveKey(program, { id, name }, key, { isSure = false, ...options } = {}) {
  const args = ["auth", "login", id, "--default", ...(isSure ? ["--no-verify"] : [])];
  try {
    return await run(program, args, { ...options, input: `${key}\n` });
  } catch (error) {
    if (error.message.includes("rejected this key")) throw new Error(`${name} does not accept this key.`);
    const canSkip = error.message.startsWith("could not check the key");
    const text = canSkip ? `Kestrel could not reach ${name} to check the key.` : error.message.split("\n")[0];
    throw Object.assign(new Error(text), { canSkip });
  }
}

/** The address to open, and the code to enter there, from what Kestrel prints while it waits. */
function readPage(text) {
  return {
    url: /^ {2}(https:\/\/\S+)\s*$/m.exec(text)?.[1],
    code: /^And enter code: (\S+)\s*$/m.exec(text)?.[1],
    isReady: text.includes("Waiting for sign-in"),
  };
}

/** Lets the user choose a provider and sign in to it. Promises what was chosen, or undefined. */
async function signIn(vscode, program) {
  const all = await signIns(program);
  // It needs no key, so it is the easiest one.
  all.sort((a, b) => (b.id === "chatgpt") - (a.id === "chatgpt"));
  const items = all.map((to) => ({
    label: to.name,
    description: to.source ? `$(check) Signed in${to.isUsed ? "" : ", not used now"}` : "",
    detail: to.id === "chatgpt" ? "With your ChatGPT account, in the browser" : "With an API key",
    to,
  }));
  const picked = await vscode.window.showQuickPick(items, {
    title: "Sign in",
    placeHolder: "Choose who provides your models",
    matchOnDetail: true,
  });
  if (!picked) return undefined;
  const { to } = picked;
  const isOld = Boolean(to.source) && (await useSaved(vscode, to));
  if (isOld === undefined) return undefined;
  const said = isOld
    ? await run(program, ["auth", "use", to.id])
    : to.id === "chatgpt" ? await withBrowser(vscode, program) : await withKey(vscode, program, to);
  if (said === undefined) return undefined;
  const now = (await signIns(program)).find(({ id }) => id === to.id);
  return { ...to, ...now, ...modelIn(said) };
}

/** Whether to use what is saved, or sign in again. Undefined if the user gave up. */
async function useSaved(vscode, to) {
  const again = to.id === "chatgpt" ? "Sign in again" : "Paste another key";
  const items = [{ label: `Use ${to.name} now`, isOld: true }, { label: again, isOld: false }];
  const picked = await vscode.window.showQuickPick(items, { title: `You are signed in to ${to.name}` });
  return picked?.isOld;
}

/** Asks for a key until one is saved. */
async function withKey(vscode, program, to) {
  const getOne = { iconPath: new vscode.ThemeIcon("link-external"), tooltip: `Get a key from ${to.name}` };
  const box = vscode.window.createInputBox();
  Object.assign(box, {
    title: `Sign in to ${to.name}`,
    prompt: "Paste your API key. It is saved with the passwords of your computer, not in the project.",
    placeholder: "API key",
    password: true,
    // The key is often in another window.
    ignoreFocusOut: true,
    buttons: to.keyUrl ? [getOne] : [],
  });
  try {
    return await new Promise((resolve, reject) => {
      let skips;
      box.onDidTriggerButton(() => vscode.env.openExternal(vscode.Uri.parse(to.keyUrl)));
      box.onDidChangeValue(() => {
        skips = undefined;
        box.validationMessage = undefined;
      });
      box.onDidHide(() => resolve(undefined));
      box.onDidAccept(async () => {
        const key = box.value.trim();
        if (!key || box.busy) return;
        Object.assign(box, { busy: true, enabled: false, validationMessage: undefined });
        try {
          resolve(await saveKey(program, to, key, { isSure: skips === key }));
        } catch (error) {
          skips = error.canSkip ? key : undefined;
          box.validationMessage = error.canSkip ? `${error.message} Press Enter again to save it anyway.` : error.message;
        } finally {
          Object.assign(box, { busy: false, enabled: true });
        }
      });
      box.show();
    });
  } finally {
    box.dispose();
  }
}

/** Opens the page of ChatGPT, and waits until the user has signed in there. */
async function withBrowser(vscode, program) {
  // The page sends the browser back to this computer, which needs a code if Kestrel runs elsewhere.
  const { remoteName } = vscode.env;
  const isElsewhere = Boolean(remoteName) && remoteName !== "wsl";
  const args = ["auth", "login", "chatgpt", "--default", isElsewhere ? "--device-code" : "--no-browser"];
  const where = { location: vscode.ProgressLocation.Notification, title: "Sign in with ChatGPT", cancellable: true };
  return vscode.window.withProgress(where, async (progress, token) => {
    const stop = new AbortController();
    token.onCancellationRequested(() => stop.abort());
    let isOpen = false;
    const onText = (text) => {
      const { url, code, isReady } = readPage(text);
      if (!isReady || !url || isOpen) return;
      isOpen = true;
      // As text, since a Uri changes how the address is written.
      vscode.env.openExternal(url);
      const again = `[Open the page again](${url})`;
      progress.report({ message: code ? `Enter the code ${code} in your browser. ${again}` : `Go on in your browser. ${again}` });
    };
    try {
      return await run(program, args, { onText, signal: stop.signal });
    } catch (error) {
      if (stop.signal.aborted) return undefined;
      throw error;
    }
  });
}

module.exports = { modelIn, readPage, run, saveKey, signIn, signIns };
