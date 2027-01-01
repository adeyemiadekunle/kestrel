"use strict";

const { isEnvFile } = require("./places.js");

/** More than this is hardly about one question, such as a whole file that was selected to copy it. */
const MAX_LENGTH = 50_000;

/** What is selected in an editor, as `{ path, lines, text }`, or undefined if nothing is. */
function selectionIn(editor) {
  if (editor?.document.uri.scheme !== "file" || editor.selection.isEmpty) return undefined;
  const { selection, document } = editor;
  // Lines count from 1 here, and a line of which nothing is selected does not count.
  const last = selection.end.line + (selection.end.character ? 1 : 0);
  const first = selection.start.line + 1;
  return {
    path: document.uri.fsPath,
    lines: last > first ? `${first}-${last}` : `${first}`,
    text: document.getText(selection),
  };
}

/** The selected code that goes with the next message by itself. Each selection goes only once. */
class Selected {
  constructor() {
    /** The files whose selection was sent or removed. It can stay in the editor for long. */
    this.done = new Set();
  }

  /** What would go with a message now. `isOurs` says whether a file is of the project. */
  now(editor, attached, isOurs) {
    const found = selectionIn(editor);
    if (!found || this.done.has(found.path)) return undefined;
    if (!found.text.trim() || found.text.length > MAX_LENGTH) return undefined;
    const isThere = ({ path, lines, text }) => path === found.path && lines === found.lines && text === found.text;
    if (attached.some(isThere)) return undefined;
    // Keys are only sent if the user adds them.
    return !isEnvFile(found.path) && isOurs(found.path) ? found : undefined;
  }

  /** The user selected something, or clicked somewhere. */
  renew(path) {
    this.done.delete(path);
  }

  finish({ path }) {
    this.done.add(path);
  }
}

module.exports = { Selected, selectionIn };
