import assert from "node:assert/strict";
import { test } from "node:test";
import { DESKTOP, filesFor } from "../src/download.ts";

const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";
const names = (userAgent: string, chip?: string, touchPoints = 0) =>
  filesFor({ userAgent, touchPoints, chip }).map(({ href }) => href.split(`/v${DESKTOP}/Kestrel_${DESKTOP}`)[1]);

test("the version of the desktop app is one that can be in a file's name", () => {
  assert.match(DESKTOP, /^\d+\.\d+\.\d+$/);
});

test("each computer gets its own file of the desktop app", () => {
  assert.deepEqual(names(MAC, "arm"), ["_aarch64.dmg"]);
  assert.deepEqual(names(MAC, "x86"), ["_x64.dmg"]);
  assert.deepEqual(names("Mozilla/5.0 (Windows NT 10.0; Win64; x64)", "x86"), ["_x64-setup.exe"]);
  // Many Windows computers have a touch screen.
  assert.deepEqual(names("Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0)", undefined, 10), ["_x64-setup.exe"]);
  assert.deepEqual(names("Mozilla/5.0 (X11; Linux x86_64)", "x86"), ["_amd64.AppImage"]);
});

test("a Mac whose browser hides the chip gets both files", () => {
  assert.deepEqual(names(MAC), ["_aarch64.dmg", "_x64.dmg"]);
  assert.deepEqual(names(MAC, ""), ["_aarch64.dmg", "_x64.dmg"]);
});

test("a computer without a desktop app keeps the link to the release", () => {
  assert.deepEqual(names(MAC, undefined, 5), [], "an iPad says that it is a Mac");
  assert.deepEqual(names("Mozilla/5.0 (iPhone; CPU iPhone OS 26_0 like Mac OS X)", undefined, 5), []);
  assert.deepEqual(names("Mozilla/5.0 (Linux; Android 16; Pixel 10) Mobile", undefined, 5), []);
  assert.deepEqual(names("Mozilla/5.0 (X11; CrOS x86_64 14541.0.0)", "x86"), []);
  assert.deepEqual(names("Mozilla/5.0 (X11; Linux aarch64)"), []);
  assert.deepEqual(names("Mozilla/5.0 (X11; Linux x86_64)", "arm"), []);
  assert.deepEqual(names(""), []);
});
