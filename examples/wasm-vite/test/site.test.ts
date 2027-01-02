import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { home, html, PAGES, render } from "../site/site.ts";

const file = (path: string) => new URL(`../${path}`, import.meta.url);
const pages: Record<string, string> = {
  "": home(readFileSync(file("index.html"), "utf8")),
  ...Object.fromEntries(Object.keys(PAGES).map((path) => [`${path}/`, html(path)])),
};

test("every link between the pages goes somewhere", () => {
  for (const [path, page] of Object.entries(pages)) {
    for (const [, link] of page.matchAll(/ (?:href|src)="([^"]*)"/g)) {
      if (/^(https?|data):/.test(link)) continue;
      const target = new URL(link, `http://site/${path}`);
      const to = target.pathname.slice(1);
      if (to in pages) {
        const id = decodeURIComponent(target.hash.slice(1));
        assert.ok(!id || pages[to].includes(` id="${id}"`), `${path || "home"} links to ${link}`);
      } else {
        assert.ok(existsSync(file(to)) || existsSync(file(`public/${to}`)), `${path || "home"} links to ${link}`);
      }
    }
  }
});

// Vite does not adapt these, and the website is in a folder: "/x.webp" would be outside of it.
test("the pictures for light and dark are found in the folder of the website", () => {
  const pictures = [...pages[""].matchAll(/ data-(?:light|dark)-src="([^"]*)"/g)].map(([, link]) => link);
  assert.ok(pictures.length > 0);
  for (const link of pictures) {
    assert.match(link, /^\.\//);
    assert.ok(existsSync(file(`public/${link}`)), link);
  }
});

test("the search engines' list has every page", () => {
  const listed = [...readFileSync(file("public/sitemap.xml"), "utf8").matchAll(/kestrel\/(.*?)<\/loc>/g)];
  assert.deepEqual(listed.map(([, path]) => path).sort(), Object.keys(pages).sort());
});

test("the texts of other files are included", () => {
  assert.ok(!Object.values(pages).some((page) => page.includes("&lt;!-- include") || page.includes("<!-- include")));
  assert.match(pages["docs/"], /install\.sh \| sh/);
  assert.match(pages["code/"], /pip install kestrel-code-sdk/);
  assert.match(pages["changelog/"], /id="080-2026-12-24"/);
  assert.doesNotMatch(pages["changelog/"], /Unreleased/);
});

test("the start page has the drawing, the numbers and the news of the last release", () => {
  const changelogPath = file("../../CHANGELOG.md");
  const version = existsSync(changelogPath)
    ? /^## \[(\d[^\]]*)\]/m.exec(readFileSync(changelogPath, "utf8"))![1]
    : /^## (\d[^,\s]*)/m.exec(PAGES.changelog.markdown())![1];
  assert.ok(pages[""].includes(`<h2>New in ${version}</h2>`));
  assert.match(pages[""], /class="hero-preview"/);
  assert.match(pages[""], /one file of [\d.]+ MiB\. It starts in \d+ milliseconds/);
  assert.ok((pages[""].match(/<li>/g) ?? []).length >= 3);
});

test("sections with the same name get different links", () => {
  const { body, sections } = render("## It's `new`\n\n## It's `new`\n\n### Part\n");
  assert.deepEqual(sections.map(({ id }) => id), ["its-new", "its-new-1"]);
  assert.match(body, /<h3 id="part">/);
  assert.deepEqual(sections.map(({ parts }) => parts.map(({ id }) => id)), [[], ["part"]]);
});

test("home and subpages include the theme toggle, studio tabs, and open-source surface switcher", () => {
  for (const [path, page] of Object.entries(pages)) {
    assert.ok(page.includes('id="theme-toggle"'), `${path || "home"} should include theme toggle`);
  }
  assert.ok(pages[""].includes('id="tab-browser"'));
  assert.ok(pages[""].includes('id="tab-desktop"'));
  assert.ok(pages[""].includes('id="tab-editor"'));
  assert.ok(pages[""].includes('id="surface-copy"'));
  assert.ok(pages[""].includes('class="oss-band"'));
  assert.ok(pages[""].includes('class="oss-stats"'));
  assert.ok(pages[""].includes("0 cookies or browser tracking"));
});
