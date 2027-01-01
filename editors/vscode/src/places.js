"use strict";

const fs = require("node:fs");
const nodePath = require("node:path");

/**
 * The full path of a file of the project as `file`, and the one in the project as `name`. Undefined
 * for anything else. An address such as `\\server\share` would send the user's password to the
 * server on Windows.
 */
function placeOf(cwd, target, path = nodePath) {
  // Kestrel names files by the real folder, also if the project was opened through a link.
  const realCwd = path === nodePath ? realFolder(cwd) : cwd;
  for (const root of new Set([cwd, realCwd])) {
    const resolved = path.resolve(root, target);
    const name = path.relative(root, resolved);
    const isOutside = !name || name === ".." || name.startsWith(`..${path.sep}`) || path.isAbsolute(name);
    if (!isOutside) {
      if (path === nodePath) {
        const realTarget = realPathOrParent(resolved, path);
        const realRel = path.relative(realCwd, realTarget);
        const realOutside =
          realRel === ".." || realRel.startsWith(`..${path.sep}`) || path.isAbsolute(realRel);
        if (realOutside) return undefined;
      }
      return { file: path.resolve(cwd, name), name };
    }
  }
  return undefined;
}

function realPathOrParent(target, path) {
  let cursor = target;
  const tail = [];
  while (true) {
    try {
      const real = fs.realpathSync.native(cursor);
      return tail.length ? path.join(real, ...tail.reverse()) : real;
    } catch {
      const parent = path.dirname(cursor);
      if (parent === cursor) return target;
      tail.push(path.basename(cursor));
      cursor = parent;
    }
  }
}

/** Whether a file holds keys, as in Kestrel's `is_env_file`. Examples are meant to be shared. */
function isEnvFile(file) {
  const name = file.split(/[\\/]/).pop().toLowerCase();
  const isExample = name.split(/[._-]/).some((part) => /^(example|sample|template|dist|defaults)$/.test(part));
  return !isExample && (/\.env$/.test(name) || /^\.env(rc$|\.)/.test(name));
}

/** The same for a chat, which can work in more than one folder. */
function placeIn({ cwd, folders = [] }, target, path = nodePath) {
  const place = placeOf(cwd, target, path);
  if (place || !path.isAbsolute(target)) return place;
  for (const folder of folders) {
    const place = placeOf(folder, target, path);
    if (place) {
      return {
        file: place.file,
        name: path.join(path.basename(folder), place.name),
        inAddedFolder: true,
      };
    }
  }
  return undefined;
}

/** What people write for Kestrel. The rest of its folder is its own, such as the saved chats. */
const WRITTEN = new Set(["agents", "commands", "instructions.md", "local.toml", "skills"]);

/** The files of a project to choose from, as `{ name }`: without Kestrel's own, hidden ones last. */
function toChoose(files) {
  const parts = ({ name }) => name.split(/[\\/]/);
  const isOwn = (file) => {
    const [folder, inside] = parts(file).slice(parts(file).indexOf(".kestrel"));
    return folder === ".kestrel" && !WRITTEN.has(inside);
  };
  const isHidden = (file) => Number(parts(file).some((part) => part.startsWith(".")));
  const sorted = files.filter((file) => !isOwn(file));
  return sorted.sort((a, b) => isHidden(a) - isHidden(b) || a.name.localeCompare(b.name));
}

function realFolder(cwd) {
  try {
    return fs.realpathSync.native(cwd);
  } catch {
    return cwd;
  }
}

/** The path and the line in a link such as `src/a%20b.js:12` or `src/a.js#L12`. */
function readLink(target) {
  const [, text, line] = /^(.*?)(?:(?::|#L)(\d+)(?:[-:]L?\d+)?)?$/s.exec(target);
  let path = text;
  try {
    path = decodeURIComponent(text);
  } catch {
    // It has a percent sign of its own.
  }
  return { path, line: line ? Number(line) : undefined };
}

module.exports = { isEnvFile, placeIn, placeOf, readLink, toChoose };
