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

export function applyTheme(theme: Theme, persist = false): void {
  document.documentElement.dataset.theme = theme;
  if (persist) {
    try {
      localStorage.setItem(KEY, theme);
    } catch {
      // Ignore storage errors cleanly.
    }
  }
}

/** Wires a header Light/Dark theme toggle button, defaulting to OS preference until toggled. */
export function initThemeToggle(button: HTMLButtonElement | null): void {
  try {
    const saved = localStorage.getItem(KEY);
    if (saved === "light" || saved === "dark") applyTheme(saved);
  } catch {
    // Ignore storage errors cleanly.
  }
  if (!button) return;

  const sync = () => {
    const active = currentTheme();
    const next: Theme = active === "dark" ? "light" : "dark";
    button.setAttribute("aria-label", `Switch to ${next} mode`);
    button.setAttribute("title", `Switch to ${next} mode`);
    button.setAttribute("aria-pressed", String(active === "dark"));
    button.dataset.activeTheme = active;
  };

  sync();
  button.addEventListener("click", () => {
    const next: Theme = currentTheme() === "dark" ? "light" : "dark";
    applyTheme(next, true);
    sync();
  });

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
