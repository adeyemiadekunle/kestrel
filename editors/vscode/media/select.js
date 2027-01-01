// Reusable custom Select component for VS Code webview, modeled on Kestrel Desktop's
// `@kestrel-code/ui` Select + Menu (accessible combobox, grouped listbox, full keyboard nav).

/** Computes the next index for listbox keyboard navigation (arrows, Home, End, and letter jump). */
export function moveByKey(labels, from, key) {
  const count = labels.length;
  if (count === 0) return null;
  if (key === "ArrowDown") return (from + 1) % count;
  if (key === "ArrowUp") return (from - 1 + count) % count;
  if (key === "Home") return 0;
  if (key === "End") return count - 1;
  if (key.length === 1 && !/\s/.test(key)) {
    const ch = key.toLowerCase();
    for (let step = 1; step <= count; step++) {
      const idx = (from + step) % count;
      if (labels[idx]?.toLowerCase().startsWith(ch)) return idx;
    }
  }
  return null;
}

/** What companies call themselves. Others are shown as Kestrel calls them. */
const PROVIDERS = {
  anthropic: "Anthropic",
  azure: "Microsoft Azure",
  bedrock: "Amazon Bedrock",
  compatible: "Other server",
  deepseek: "DeepSeek",
  gemini: "Google Gemini",
  grok: "xAI",
  meta: "Meta",
  nvidia: "NVIDIA",
  ollama: "Ollama",
  openai: "OpenAI",
  openrouter: "OpenRouter",
  vertex: "Google Vertex AI",
};

/** From this many on, a menu has a field to search in. */
const MANY = 9;

/** The places of the options that have all of the words, in any order. */
export function searchOptions(options, text) {
  const words = text.toLowerCase().split(/\s+/).filter(Boolean);
  const has = ({ fullLabel, group }) => {
    const all = `${fullLabel} ${group}`.toLowerCase();
    return words.every((word) => all.includes(word));
  };
  return options.flatMap((option, n) => (has(option) ? [n] : []));
}

/** Formats raw option choices, grouping `provider/model` entries under their provider label. */
export function normalizeSelectOptions(choices) {
  const grouped = new Map();
  const flat = [];
  for (const choice of choices) {
    const full = String(choice.name ?? choice.label ?? choice.value ?? "");
    const match = /^([^/\s]+)\/(\S+)$/.exec(full);
    if (match) {
      const [, provider, shortLabel] = match;
      const group = Object.hasOwn(PROVIDERS, provider) ? PROVIDERS[provider] : provider;
      if (!grouped.has(group)) grouped.set(group, []);
      grouped.get(group).push({
        value: choice.value,
        label: shortLabel,
        fullLabel: full,
        group,
        description: choice.description ?? "",
      });
    } else {
      flat.push({
        value: choice.value,
        label: full,
        fullLabel: full,
        group: choice.group ?? "",
        description: choice.description ?? "",
      });
    }
  }
  for (const list of grouped.values()) flat.push(...list);
  return flat;
}

let activeClose = null;
let menuSeq = 0;

function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === undefined || v === false) continue;
    if (k.startsWith("on")) node.addEventListener(k.slice(2), v);
    else node.setAttribute(k, v === true ? "" : String(v));
  }
  node.append(...children.filter((c) => c !== undefined && c !== false));
  return node;
}

function checkIcon() {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 14 14");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("class", "k-check");
  const p = document.createElementNS("http://www.w3.org/2000/svg", "path");
  p.setAttribute("d", "M2.5 7.5l3 3 6-7");
  svg.append(p);
  return svg;
}

/**
 * Creates a reusable custom Select widget styled like Kestrel Desktop's `Select`.
 * Supports flat or grouped options, keyboard navigation, and viewport-clamped popover menus.
 */
export function createSelect({ id, label, value, options, disabled = false, className = "", onChange }) {
  const normalized = normalizeSelectOptions(options);
  const currentIdx = Math.max(0, normalized.findIndex((opt) => opt.value === value));
  const current = normalized[currentIdx];
  const listId = `k-select-menu-${++menuSeq}`;

  let menu = null;
  let pointer = currentIdx;
  /** What the menu shows, as places in `normalized`. */
  let found = [];
  const isLong = normalized.length >= MANY;

  const wrapper = el("span", { class: `k-select ${id ?? ""} ${className}`.trim() });
  const trigger = el(
    "button",
    {
      type: "button",
      role: "combobox",
      class: "k-select-trigger",
      "aria-haspopup": "listbox",
      "aria-expanded": "false",
      "aria-label": label,
      title: current ? `${label}: ${current.fullLabel}` : label,
      disabled,
    },
    el("span", { class: "k-select-value" }, current?.label ?? ""),
  );
  wrapper.append(trigger);

  const highlight = (nextIdx, field = menu?.querySelector("input") ?? trigger) => {
    pointer = nextIdx;
    if (!menu) return;
    field.removeAttribute("aria-activedescendant");
    for (const row of menu.querySelectorAll("[role='option']")) {
      const isActive = row.id === `${listId}-${pointer}`;
      row.setAttribute("data-active", String(isActive));
      if (isActive) {
        field.setAttribute("aria-activedescendant", row.id);
        row.scrollIntoView({ block: "nearest" });
      }
    }
  };

  const close = () => {
    if (!menu) return;
    menu.remove();
    menu = null;
    trigger.setAttribute("aria-expanded", "false");
    trigger.removeAttribute("aria-controls");
    trigger.removeAttribute("aria-activedescendant");
    document.removeEventListener("pointerdown", onOutside, true);
    window.removeEventListener("resize", close);
    window.removeEventListener("scroll", onWindowScroll, true);
    if (activeClose === close) activeClose = null;
  };

  const onOutside = (event) => {
    if (!wrapper.contains(event.target) && !menu?.contains(event.target)) {
      close();
    }
  };

  const onWindowScroll = (event) => {
    if (menu && !menu.contains(event.target)) close();
  };

  const choose = (opt) => {
    close();
    if (opt && opt.value !== value) onChange(opt.value);
    trigger.focus();
  };

  const open = (initialIdx = currentIdx) => {
    if (disabled || normalized.length === 0) return;
    if (activeClose && activeClose !== close) activeClose();
    activeClose = close;
    pointer = Math.min(Math.max(0, initialIdx), normalized.length - 1);

    const rows = el("div", { id: listId, role: "listbox", "aria-label": label });
    const fill = (text) => {
      found = searchOptions(normalized, text);
      rows.replaceChildren();
      let lastGroup = "";
      for (const idx of found) {
        const opt = normalized[idx];
        if (opt.group && opt.group !== lastGroup) {
          lastGroup = opt.group;
          rows.append(el("div", { class: "k-menu-group" }, opt.group));
        }
        const isSelected = opt.value === value;
        const row = el(
          "button",
          {
            id: `${listId}-${idx}`,
            type: "button",
            role: "option",
            tabindex: "-1",
            class: "k-menu-item",
            "aria-selected": String(isSelected),
            "data-active": String(idx === pointer),
            title: opt.description || opt.fullLabel,
            onpointerenter: () => highlight(idx),
            onmousedown: (e) => {
              e.preventDefault();
              choose(opt);
            },
          },
          el("span", { class: "k-menu-label" }, opt.label),
          isSelected && checkIcon(),
        );
        rows.append(row);
      }
      if (!found.length) rows.append(el("div", { class: "k-menu-none" }, "Nothing found"));
    };
    fill("");
    const search =
      isLong &&
      el("input", {
        type: "text",
        role: "combobox",
        class: "k-menu-search",
        placeholder: "Search",
        "aria-label": `Search: ${label}`,
        "aria-expanded": "true",
        "aria-controls": listId,
        autocomplete: "off",
        spellcheck: "false",
        oninput: () => {
          fill(search.value);
          highlight(search.value.trim() ? (found[0] ?? -1) : currentIdx);
        },
        onkeydown: (event) => {
          // Letters belong to the field, and so do Home and End.
          if (!["ArrowDown", "ArrowUp", "Enter", "Escape", "Tab"].includes(event.key)) return;
          onKey(event);
        },
      });
    const list = el("div", { class: "k-menu" }, search, rows);

    document.body.append(list);
    menu = list;

    // Position above trigger when space permits, clamped inside viewport edges.
    const rect = trigger.getBoundingClientRect();
    const menuRect = list.getBoundingClientRect();
    const pad = 8;
    const spaceAbove = rect.top - pad;
    const spaceBelow = window.innerHeight - rect.bottom - pad;
    const placeAbove = spaceAbove >= Math.min(menuRect.height, 220) || spaceAbove >= spaceBelow;
    const maxHeight = Math.max(110, Math.min(280, (placeAbove ? spaceAbove : spaceBelow) - 6));
    list.style.maxHeight = `${maxHeight}px`;

    // Fewer results must not move the field.
    if (search) list.style.minWidth = `${list.getBoundingClientRect().width}px`;
    const finalRect = list.getBoundingClientRect();
    const left = Math.min(
      Math.max(pad, rect.left),
      Math.max(pad, window.innerWidth - finalRect.width - pad),
    );
    list.style.left = `${left}px`;
    if (placeAbove) list.style.bottom = `${window.innerHeight - rect.top + 5}px`;
    else list.style.top = `${Math.min(window.innerHeight - finalRect.height - pad, rect.bottom + 5)}px`;

    trigger.setAttribute("aria-expanded", "true");
    trigger.setAttribute("aria-controls", listId);
    highlight(pointer);
    if (search) search.focus({ preventScroll: true });

    document.addEventListener("pointerdown", onOutside, true);
    window.addEventListener("resize", close);
    window.addEventListener("scroll", onWindowScroll, true);
  };

  trigger.addEventListener("click", () => {
    trigger.focus();
    if (menu) close();
    else open(currentIdx);
  });

  const onKey = (event) => {
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === "Escape" && menu) {
      event.preventDefault();
      event.stopPropagation();
      close();
      trigger.focus();
      return;
    }
    if (event.key === "Tab") {
      if (menu) choose(normalized[pointer]);
      if (event.target !== trigger) event.preventDefault();
      return;
    }
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      if (menu) choose(normalized[pointer]);
      else open(currentIdx);
      return;
    }
    const shown = menu ? found : normalized.map((_, n) => n);
    const labels = shown.map((n) => normalized[n].label);
    const next = moveByKey(labels, shown.indexOf(menu ? pointer : currentIdx), event.key);
    if (next === null) return;
    event.preventDefault();
    if (!menu) open(event.key.length === 1 ? shown[next] : currentIdx);
    else highlight(shown[next]);
  };
  trigger.addEventListener("keydown", onKey);

  return wrapper;
}
