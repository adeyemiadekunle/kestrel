import { highlightBlock } from "../src/highlight.ts";
import { initMobileNav, initThemeToggle } from "../src/theme.ts";

initThemeToggle(document.getElementById("theme-toggle") as HTMLButtonElement | null);
initMobileNav();

// Adds a copy button and syntax highlighting to each block of code.
for (const block of document.querySelectorAll("article pre")) {
  const code = block.querySelector<HTMLElement>("code");
  const rawText = block.textContent?.trimEnd() ?? "";
  if (code) highlightBlock(code);
  const frame = document.createElement("div");
  frame.className = "code";
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = "Copy";
  button.onclick = async () => {
    try {
      await navigator.clipboard.writeText(rawText);
      button.textContent = "Copied";
    } catch {
      button.textContent = "Failed";
    }
    setTimeout(() => (button.textContent = "Copy"), 1500);
  };
  block.replaceWith(frame);
  frame.append(block, button);
}

// The frames above change the height of the page, which stops the browser on its way to the section in the address.
const wanted = location.hash && document.getElementById(decodeURIComponent(location.hash.slice(1)));
if (wanted) wanted.scrollIntoView({ behavior: "instant" });

// Highlight the current section in the sticky table of contents while scrolling.
const tocLinks = [...document.querySelectorAll<HTMLAnchorElement>(".sections a[href^='#']")];
const headings = tocLinks
  .map((link) => {
    const id = link.getAttribute("href")?.slice(1) ?? "";
    const el = id ? document.getElementById(id) : null;
    return el ? { link, el } : null;
  })
  .filter((entry): entry is { link: HTMLAnchorElement; el: HTMLElement } => entry !== null);

if (headings.length > 0 && "IntersectionObserver" in window) {
  const setActive = (targetLink: HTMLAnchorElement) => {
    for (const { link } of headings) {
      link.classList.toggle("active", link === targetLink);
    }
    const own = targetLink.closest(".sections-parts") ?? targetLink.nextElementSibling;
    for (const parts of document.querySelectorAll(".sections-parts")) {
      parts.classList.toggle("is-open", parts === own);
    }
  };
  setActive(headings[0].link);

  const observer = new IntersectionObserver(
    (entries) => {
      const visible = entries.filter((entry) => entry.isIntersecting);
      if (!visible.length) return;
      const topEntry = visible.sort((a, b) => a.boundingClientRect.top - b.boundingClientRect.top)[0];
      const match = headings.find(({ el }) => el === topEntry.target);
      if (match) setActive(match.link);
    },
    { rootMargin: "-15% 0px -70% 0px", threshold: 0 },
  );
  for (const { el } of headings) observer.observe(el);
}

// Collapsible "On this page" jump list on tablet and mobile viewports.
const tocNav = document.querySelector<HTMLElement>(".sections");
const tocToggle = tocNav?.querySelector<HTMLButtonElement>(".sections-toggle");
if (tocNav && tocToggle) {
  const setOpen = (open: boolean) => {
    tocNav.classList.toggle("is-open", open);
    tocToggle.setAttribute("aria-expanded", String(open));
  };
  tocToggle.addEventListener("click", () => setOpen(!tocNav.classList.contains("is-open")));
  tocNav.addEventListener("click", (event) => {
    if ((event.target as Element).closest("a")) setOpen(false);
  });
  matchMedia("(min-width: 961px)").addEventListener("change", (event) => {
    if (event.matches) setOpen(false);
  });
}
