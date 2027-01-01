const KEY = "kestrel-theme";
export type Theme = "light" | "dark";

export function currentTheme(): Theme {
  const explicit = document.documentElement.dataset.theme;
  if (explicit === "light" || explicit === "dark") return explicit;
  try {
    const saved = localStorage.getItem(KEY);
    if (saved === "light" || saved === "dark") return saved;
  } catch {
    // Storage unavailable (private browsing / restricted context).
  }
  return matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function syncThemedMedia(theme: Theme): void {
  for (const img of document.querySelectorAll<HTMLImageElement>("img[data-light-src][data-dark-src]")) {
    const next = theme === "dark" ? img.dataset.darkSrc : img.dataset.lightSrc;
    if (next && img.getAttribute("src") !== next) {
      img.setAttribute("src", next);
    }
  }
}

export function applyTheme(theme: Theme, persist = false): void {
  document.documentElement.dataset.theme = theme;
  syncThemedMedia(theme);
  if (persist) {
    try {
      localStorage.setItem(KEY, theme);
    } catch {
      // Ignore storage errors cleanly.
    }
  }
}

/** Wires Light/Dark theme toggle buttons and syncs theme-aware media, defaulting to OS preference until toggled. */
export function initThemeToggle(button: HTMLButtonElement | null): void {
  try {
    const saved = localStorage.getItem(KEY);
    if (saved === "light" || saved === "dark") applyTheme(saved);
  } catch {
    // Ignore storage errors cleanly.
  }

  const triggers = new Set<HTMLButtonElement>();
  if (button) triggers.add(button);
  for (const extra of document.querySelectorAll<HTMLButtonElement>("[data-theme-trigger]")) {
    triggers.add(extra);
  }

  const sync = () => {
    const active = currentTheme();
    const next: Theme = active === "dark" ? "light" : "dark";
    syncThemedMedia(active);
    for (const el of triggers) {
      el.setAttribute("aria-label", `Switch to ${next} mode`);
      el.setAttribute("title", `Switch to ${next} mode`);
      el.setAttribute("aria-pressed", String(active === "dark"));
      el.dataset.activeTheme = active;
      const label = el.querySelector<HTMLElement>(".theme-label");
      if (label) label.textContent = active === "dark" ? "Light mode" : "Dark mode";
    }
  };

  sync();

  for (const el of triggers) {
    el.addEventListener("click", () => {
      const next: Theme = currentTheme() === "dark" ? "light" : "dark";
      applyTheme(next, true);
      sync();
    });
  }

  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => {
    let hasSaved = false;
    try {
      hasSaved = Boolean(localStorage.getItem(KEY));
    } catch {
      hasSaved = false;
    }
    if (!hasSaved) {
      delete document.documentElement.dataset.theme;
      sync();
    }
  });
}

/** Wires the responsive mobile header navigation menu on narrow screens. */
export function initMobileNav(): void {
  const header = document.querySelector<HTMLElement>(".site-header");
  const toggle = header?.querySelector<HTMLButtonElement>(".nav-toggle");
  const nav = header?.querySelector<HTMLElement>("nav");
  if (!header || !toggle || !nav) return;

  const setOpen = (open: boolean) => {
    header.classList.toggle("nav-open", open);
    toggle.setAttribute("aria-expanded", String(open));
    toggle.setAttribute("aria-label", open ? "Close menu" : "Open menu");
  };

  toggle.addEventListener("click", (event) => {
    event.stopPropagation();
    setOpen(!header.classList.contains("nav-open"));
  });

  nav.addEventListener("click", (event) => {
    if ((event.target as Element).closest("a")) setOpen(false);
  });

  document.addEventListener("click", (event) => {
    if (header.classList.contains("nav-open") && !header.contains(event.target as Node)) {
      setOpen(false);
    }
  });

  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && header.classList.contains("nav-open")) {
      setOpen(false);
      toggle.focus();
    }
  });

  matchMedia("(min-width: 761px)").addEventListener("change", (event) => {
    if (event.matches) setOpen(false);
  });
}
