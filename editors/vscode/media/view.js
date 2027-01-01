import { formatDuration, groupTurns, splitChoiceLabel, splitQuestionProgress } from "./format.js";
import { codeBlock, make, markdown } from "./markdown.js";
import { createReconciler } from "./reconcile.js";
import { createSelect } from "./select.js";

const editor = acquireVsCodeApi();
const send = (type, more = {}) => editor.postMessage({ type, ...more });
const at = (id) => document.getElementById(id);
const [log, stack, backgroundsEl, queue, form, input, attached, options, suggestions, action, notice, working, down, place] = [
  "log", "stack", "backgrounds", "queue", "form", "input", "attached", "options", "suggestions", "action", "notice", "working", "down", "scroll",
].map(at);
const [context, room, gauge, dock, stopTurn] = ["context", "room", "gauge", "question", "stop-turn"].map(at);

const ICONS = {
  asking: "M8 3.5a4.5 4.5 0 1 0 0 9 4.5 4.5 0 0 0 0-9zM8 6v2.3M8 10.3v.1",
  pending: "M8 3.5a4.5 4.5 0 1 0 0 9 4.5 4.5 0 0 0 0-9z",
  in_progress: "M8 3.5a4.5 4.5 0 1 1-4.5 4.5",
  completed: "M3.5 8.5l3 3 6-7",
  failed: "M4.5 4.5l7 7m0-7l-7 7",
  cancelled: "M4 8h8",
  add: "M8 3v10M3 8h10",
  send: "M8 13V3.5M3.8 7.5L8 3.3l4.2 4.2",
  steer: "M3.5 8h9M8.5 4l4 4-4 4",
  edit: "M11.2 2.8l2 2-7.4 7.4-2.6.6.6-2.6z",
  stop: "M5 5h6v6H5z",
  down: "M8 3v9.5M3.8 8.5L8 12.7l4.2-4.2",
  more: "M6.5 4.5L10 8l-3.5 3.5",
  chevronDown: "M4.5 6.5L8 10l3.5-3.5",
  remove: "M5 5l6 6m0-6l-6 6",
  copy: "M5.5 5.5h7v8h-7zM3.5 10.5V3.5h7",
  undo: "M5 6.5H2.5V4M2.8 6.4a5.2 5.2 0 1 1 1.4 5.2",
  diff: "M3.5 3.5h9v9h-9zM8 5.5v3M6.5 7h3M6.5 10.5h3",
  steps: "M8 3a5 5 0 1 0 5 5M8 3v5l3.2 2",
  layers: "M8 2.8L2.5 5.8 8 8.8l5.5-3zM2.5 9L8 12l5.5-3",
};
const STATUS = {
  asking: "Waits for your answer", pending: "Waiting", in_progress: "Running", completed: "Done", failed: "Failed", cancelled: "Stopped",
};
const HISTORY = 50;
const LITTLE = 0.15;
/** What is pressed so soon after a question has appeared was meant for something else. */
const NOT_YET_MS = 500;
const short = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });

let state = {
  items: 0,
  hasFolder: true,
  commands: [],
  queue: [],
  backgrounds: [],
  options: [],
  plan: [],
  attached: [],
  isBusy: false,
};
let items = [];
const questions = new Map();
const expandedWork = new Set();
const expandedPlan = new Set();
const expandedChanges = new Set();
const expandedSteps = new Set();
const expandedBg = new Set();
let queueExpanded = true;
let backgroundsExpanded = false;

const saved = editor.getState() ?? {};
const said = saved.said ?? [];
let earlier = [];
let recalled = said.length;
let chosen = 0;

const open = (target) => send("open", { target });

function icon(name) {
  const [svg, path] = ["svg", "path"].map((tag) => document.createElementNS("http://www.w3.org/2000/svg", tag));
  svg.setAttribute("viewBox", "0 0 16 16");
  svg.setAttribute("aria-hidden", "true");
  path.setAttribute("d", ICONS[name]);
  svg.append(path);
  return svg;
}

function birdIcon(live = false) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", live ? "bird live" : "bird");
  svg.setAttribute("viewBox", "0 0 16 12");
  svg.setAttribute("aria-hidden", "true");
  for (const [cls, d] of [
    ["left", "M1 2l7 3v3.5L6 8z"],
    ["right", "M15 2L8 5v3.5L10 8z"],
    ["", "M6 8l2-3 2 3-2 4z"],
  ]) {
    const p = document.createElementNS("http://www.w3.org/2000/svg", "path");
    if (cls) p.setAttribute("class", cls);
    p.setAttribute("d", d);
    svg.append(p);
  }
  return svg;
}

const iconButton = (iconName, title, onclick, extraClass = "") =>
  make("button", { type: "button", class: `icon ${extraClass}`.trim(), title, "aria-label": title, onclick }, icon(iconName));

/* Conversation rendering */

const updateLog = createReconciler(log);

function renderLog() {
  const turns = groupTurns(items, state.isBusy);
  const lastTurnIndex = turns.length - 1;
  const parts = [];
  // What a part shows has to be in `deps`. An item that changes is always a new object.
  const add = (key, deps, build) => parts.push({ key, deps, build });
  const plan = JSON.stringify(state.plan);

  for (const turn of turns) {
    const isLastTurn = turn.index === lastTurnIndex;

    if (turn.user) {
      const { item, number } = turn.user;
      add(`item-${number}`, [item, state.isBusy], () => {
        const files = (item.attached ?? []).map(({ name }) => make("span", { class: "chip" }, name));
        const goBack = () => send("goBack", { number });
        return make(
          "div",
          { class: "item said" },
          make(
            "div",
            { class: "user" },
            make("div", { class: "text" }, item.text),
            files.length > 0 && make("div", { class: "chips" }, ...files),
          ),
          make(
            "div",
            { class: "said-actions" },
            item.text.trim() && copyButton("Copy message", item.text),
            !state.isBusy && iconButton("undo", "Go back to before this message", goBack, "footer-btn"),
          ),
        );
      });
    }

    const showInlinePlanHere = isLastTurn && state.plan.length > 0;
    if (showInlinePlanHere && turn.lastWorkIndex === -1) {
      const key = `plan-${turn.key}`;
      add(key, [plan, expandedPlan.has(key)], () => renderStandalonePlan(key));
    }

    turn.blocks.forEach((block, blockIdx) => {
      if (block.kind === "work") {
        const steps = showInlinePlanHere && blockIdx === turn.lastWorkIndex ? state.plan : undefined;
        const deps = [
          steps && plan,
          block.running,
          block.durationMs,
          expandedWork.has(block.key),
          expandedPlan.has(`plan-${block.key}`),
          ...block.entries.map(({ item }) => item),
        ];
        add(block.key, deps, () => renderWorkGroup(block, steps));
        return;
      }
      const { item, number } = block;
      add(`item-${number}`, [item], () => {
        if (block.kind === "agent") return make("div", { class: "item reply" }, markdown(item.text, open));
        if (block.kind !== "error") return make("div", { class: "item note" }, item.text);
        return make(
          "div",
          { class: "item error", role: "alert" },
          make("div", { class: "text" }, item.text),
          ...(item.actions ?? []).map(({ name, does }) =>
            make("button", { type: "button", onclick: () => send(does) }, name),
          ),
        );
      });
    });

    if (turn.changes.length > 0) {
      const deps = [expandedChanges.has(turn.key), JSON.stringify(turn.changes)];
      add(`changes-${turn.key}`, deps, () => renderChangesCard(turn));
    }

    const turnDone = !(isLastTurn && state.isBusy);
    if (turnDone && (turn.replyText.trim() || turn.changes.length > 0)) {
      const deps = [turn.replyText, turn.changes.length, turn.durationMs, isLastTurn, state.canUndo];
      add(`footer-${turn.key}`, deps, () => renderTurnFooter(turn, isLastTurn));
    }
  }

  updateLog(parts);
}

function renderPlanChecklist(steps) {
  return make(
    "ol",
    { class: "plan-list" },
    ...steps.map(({ text, status }) =>
      make(
        "li",
        { class: `plan-step ${status}` },
        make("span", { class: `mark ${status}`, title: STATUS[status] ?? status }, icon(status in ICONS ? status : "pending")),
        make("span", { class: "plan-text" }, text),
      ),
    ),
  );
}

function renderPlanPill(planKey, steps) {
  const done = steps.filter(({ status }) => status === "completed").length;
  const openPlan = expandedPlan.has(planKey);
  return make(
    "button",
    {
      type: "button",
      class: `plan-pill${openPlan ? " open" : ""}`,
      "aria-expanded": String(openPlan),
      onclick: () => {
        if (expandedPlan.has(planKey)) expandedPlan.delete(planKey);
        else expandedPlan.add(planKey);
        renderLog();
      },
    },
    icon("steps"),
    make("span", {}, `${done}/${steps.length} steps`),
  );
}

function renderStandalonePlan(planKey) {
  const openPlan = expandedPlan.has(planKey);
  return make(
    "div",
    { class: "item work-group" },
    make("div", { class: "work-row" }, renderPlanPill(planKey, state.plan)),
    openPlan && renderPlanChecklist(state.plan),
  );
}

function renderWorkGroup(work, planSteps) {
  const isOpen = expandedWork.has(work.key);
  const planKey = `plan-${work.key}`;
  const isPlanOpen = Boolean(planSteps && expandedPlan.has(planKey));

  let labelText;
  if (work.running) {
    labelText = work.onlyThought ? "Thinking…" : "Working…";
  } else if (work.onlyThought) {
    labelText = "Thought";
  } else {
    const dur = formatDuration(work.durationMs);
    labelText = dur ? `Worked for ${dur}` : "Worked";
  }

  const toggle = make(
    "button",
    {
      type: "button",
      class: `work-toggle${isOpen ? " open" : ""}${work.running ? " live" : ""}`,
      "aria-expanded": String(isOpen),
      onclick: () => {
        if (expandedWork.has(work.key)) expandedWork.delete(work.key);
        else expandedWork.add(work.key);
        renderLog();
      },
    },
    work.running && birdIcon(true),
    make("span", { class: "work-label" }, labelText),
    work.failed > 0 && make("span", { class: "work-err" }, `· ${work.failed} failed`),
    make("span", { class: "chev" }, icon("more")),
  );

  const row = make(
    "div",
    { class: "work-row" },
    toggle,
    planSteps && renderPlanPill(planKey, planSteps),
  );

  const body = isOpen
    ? make(
        "div",
        { class: "work-trail" },
        ...work.entries.map(({ item, number }) =>
          item.kind === "thought" ? renderThoughtStep(item, number) : renderToolStep(item, number),
        ),
      )
    : undefined;

  const answeredRows = !isOpen && work.answered.length > 0
    ? make(
        "div",
        { class: "answered-list" },
        ...work.answered.map(({ title, answer }) =>
          make(
            "div",
            { class: "answered-row" },
            title && make("span", { class: "answered-q" }, title),
            make("span", { class: "answered-a" }, answer),
          ),
        ),
      )
    : undefined;

  return make(
    "div",
    { class: "item work-group" },
    row,
    isPlanOpen && renderPlanChecklist(planSteps),
    body,
    answeredRows,
  );
}

function renderThoughtStep(item, number) {
  const key = `step-${number}`;
  const details = make(
    "details",
    {
      class: "thought",
      open: expandedSteps.has(key),
      ontoggle: (event) => {
        if (event.currentTarget.open) expandedSteps.add(key);
        else expandedSteps.delete(key);
      },
    },
    make("summary", {}, make("span", { class: "mark" }, icon("more")), "Thought"),
    markdown(item.text, open),
  );
  return details;
}

function renderToolStep(item, number) {
  const key = `step-${number}`;
  const { title, path, text, lines, answered, durationMs } = item;
  const status = item.question ? "asking" : item.status;
  const dur = formatDuration(durationMs);
  const head = [
    make("span", { class: `mark ${status}`, title: STATUS[status] ?? status }, icon(status in ICONS ? status : "pending")),
    make("span", { class: "title" }, title || "Tool"),
    dur && make("span", { class: "step-dur" }, dur),
  ];

  const inside = [];
  const file = path && make("button", { type: "button", class: "link", title: path, onclick: () => open(path) }, item.name ?? path);
  if (lines) {
    const compare = () => send("compare", { number });
    inside.push(
      make(
        "div",
        { class: "change" },
        make(
          "div",
          { class: "change-head" },
          file,
          make("span", { class: "count" }, make("ins", {}, `+${lines.added}`), " ", make("del", {}, `−${lines.removed}`)),
          make("button", { type: "button", class: "link", onclick: compare }, "Compare"),
        ),
        codeBlock(lines.lines.map(([sign, line]) => `${sign}${line}`).join("\n"), "diff"),
        !lines.isAll && make("div", { class: "note" }, "Compare to see the rest"),
      ),
    );
  } else if (file) {
    inside.push(file);
  }
  if (text) inside.push(markdown(text, open));

  const call = make(
    "details",
    {
      class: `tool${inside.length ? "" : " empty"}`,
      open: expandedSteps.has(key),
      ontoggle: (event) => {
        if (event.currentTarget.open) expandedSteps.add(key);
        else expandedSteps.delete(key);
      },
    },
    make("summary", {}, ...head),
    ...inside,
  );
  return answered ? make("div", {}, call, make("div", { class: "answered" }, answered)) : call;
}

function splitPathDisplay(name) {
  const clean = String(name ?? "").replace(/\\/g, "/");
  const idx = clean.lastIndexOf("/");
  if (idx < 0) return { base: clean, dir: "" };
  return { base: clean.slice(idx + 1), dir: clean.slice(0, idx) };
}

function renderChangesCard(turn) {
  const isOpen = expandedChanges.has(turn.key);
  const totalAdded = turn.changes.reduce((sum, c) => sum + c.added, 0);
  const totalRemoved = turn.changes.reduce((sum, c) => sum + c.removed, 0);
  const n = turn.changes.length;
  const label = `${n} ${n === 1 ? "file" : "files"} changed`;

  const toggle = make(
    "button",
    {
      type: "button",
      class: `changes-toggle${isOpen ? " open" : ""}`,
      "aria-expanded": String(isOpen),
      onclick: () => {
        if (expandedChanges.has(turn.key)) expandedChanges.delete(turn.key);
        else expandedChanges.add(turn.key);
        renderLog();
      },
    },
    make("span", { class: "changes-label" }, label),
    make("span", { class: "count" }, make("ins", {}, `+${totalAdded}`), " ", make("del", {}, `−${totalRemoved}`)),
    make("span", { class: "chev" }, icon("more")),
  );

  const review = make(
    "button",
    {
      type: "button",
      class: "review-pill",
      onclick: () => send("compareMany", { number: turn.changes.map((c) => c.number) }),
    },
    icon("diff"),
    make("span", {}, "Review"),
  );

  const list = isOpen
    ? make(
        "div",
        { class: "changes-list" },
        ...turn.changes.map((change) => {
          const { base, dir } = splitPathDisplay(change.name);
          return make(
            "button",
            {
              type: "button",
              class: "changes-file",
              title: change.path,
              onclick: () => send("compare", { number: change.number }),
            },
            make("span", { class: "changes-base" }, base),
            dir && make("span", { class: "changes-dir" }, dir),
            make(
              "span",
              { class: "count" },
              make("ins", {}, `+${change.added}`),
              " ",
              make("del", {}, `−${change.removed}`),
            ),
          );
        }),
      )
    : undefined;

  return make(
    "div",
    { class: "item changes-card" },
    make("div", { class: "changes-head" }, toggle, review),
    list,
  );
}

function copyButton(title, text) {
  let timer;
  const copy = ({ currentTarget }) => {
    navigator.clipboard?.writeText(text);
    currentTarget.replaceChildren(icon("completed"));
    currentTarget.classList.add("copied");
    clearTimeout(timer);
    timer = setTimeout(() => {
      currentTarget.replaceChildren(icon("copy"));
      currentTarget.classList.remove("copied");
    }, 1400);
  };
  return iconButton("copy", title, copy, "footer-btn");
}

function renderTurnFooter(turn, isLastTurn) {
  const copyBtn = turn.replyText.trim() ? copyButton("Copy reply", turn.replyText) : undefined;
  const undoBtn = isLastTurn && turn.changes.length > 0 && !state.isBusy && state.canUndo !== false
    ? make(
        "button",
        {
          type: "button",
          class: "icon footer-btn",
          title: "Undo changes from this turn",
          "aria-label": "Undo changes from this turn",
          onclick: () => send("undo"),
        },
        icon("undo"),
      )
    : undefined;
  // With one block of steps, its own time says enough.
  const isLong = turn.blocks.filter(({ kind }) => kind === "work").length > 1;
  const dur = isLong && formatDuration(turn.durationMs);
  return make(
    "div",
    { class: "turn-footer" },
    copyBtn,
    undoBtn,
    dur && make("span", { class: "footer-meta", title: "The time of the whole answer" }, dur),
  );
}

function syncStackVisibility() {
  if (!stack) return;
  const hasQuestion = !dock.hidden;
  const hasBg = Boolean(backgroundsEl && !backgroundsEl.hidden);
  const hasQueue = !queue.hidden;
  stack.hidden = !hasQuestion && !hasBg && !hasQueue;
}

/* Choice / Question card docked above backgrounds, queued messages & composer */

function rebuildQuestions() {
  questions.clear();
  items.forEach((item, number) => {
    if (item?.question) questions.set(number, item.question);
  });
}

let askedAt = 0;

function showQuestion() {
  const [number, question] = [...questions].sort(([a], [b]) => a - b)[0] ?? [];
  const now = JSON.stringify([number, question]);
  if (dock.dataset.shown === now) {
    syncStackVisibility();
    return;
  }
  dock.dataset.shown = now;
  askedAt = Date.now();
  const hadFocus = dock.contains(document.activeElement);
  dock.hidden = !question;
  dock.replaceChildren(...(question ? [askCard(question, number)] : []));
  dock.setAttribute("aria-label", question?.title ?? "");
  form.classList.toggle("asked", Boolean(question));
  fit();
  if (hadFocus) input.focus();
  syncStackVisibility();
  showAction();
}

const takesAnswer = () => false;

/** A quiet list, where a click answers at once, and a field for other words below it. */
function askCard({ heading, code, more, isPermission, takesOwnWords, choices, step }, number) {
  const choose = (choice) => () => {
    if (Date.now() - askedAt >= NOT_YET_MS) send("answer", { number, choice });
  };
  const words = (text) => text.split(/`([^`\n]+)`/).map((part, n) => (n % 2 ? make("code", {}, part) : part));
  const is = (...kinds) => choices.filter(({ kind }) => kinds.includes(kind));
  const asked = isPermission ? { step: null, text: heading } : splitQuestionProgress(heading, step);

  const about = make(
    "div",
    { class: "choice-head", tabindex: -1 },
    make(
      "div",
      { class: "choice-head-row" },
      make("span", { class: "choice-dot", "aria-hidden": "true" }),
      make("div", { class: "choice-title" }, ...(isPermission ? [asked.text] : words(asked.text))),
      asked.step && make("span", { class: "choice-step" }, `${asked.step.current} of ${asked.step.total}`),
    ),
    code && make("pre", { class: "choice-code" }, make("code", {}, code)),
    more && make("div", { class: "text note" }, more),
  );

  const [no] = is("reject_once");
  const shown = isPermission ? [...is("allow_once"), ...is("allow_always", "reject_always"), no] : is("allow_once");
  const rows = shown.map(({ id, name }, n) => {
    const { label, recommended } = isPermission ? { label: name } : splitChoiceLabel(name);
    return make(
      "button",
      { type: "button", class: "choice-row", "data-index": String(n + 1), onclick: choose(id) },
      make("span", { class: "choice-num", "aria-hidden": "true" }, String(n + 1)),
      make(
        "span",
        { class: "choice-label" },
        ...(isPermission ? [label] : words(label)),
        recommended && make("span", { class: "choice-rec" }, " Recommended"),
      ),
    );
  });
  const skip =
    !isPermission &&
    no &&
    make("button", { type: "button", class: "choice-skip", onclick: choose(no.id) }, "Skip");

  return make(
    "div",
    { class: isPermission ? "choice-card permission" : "choice-card" },
    about,
    make("div", { class: "choice-list" }, ...rows),
    (takesOwnWords || skip) && make("div", { class: "choice-foot" }, ...(takesOwnWords ? ownWords(number, isPermission) : []), skip),
  );
}

function ownWords(number, isPermission) {
  const says = isPermission ? "Or say what to do instead" : "Or type your own answer";
  const field = make("input", { type: "text", class: "choice-input", placeholder: says, "aria-label": says });
  const submitWords = () => {
    const text = field.value.trim();
    if (text) send("answer", { number, words: text });
  };
  const done = make(
    "button",
    { type: "button", class: "choice-submit", title: "Send (Enter)", "aria-label": "Send", hidden: true, onclick: submitWords },
    icon("send"),
  );
  field.addEventListener("input", () => {
    done.hidden = !field.value.trim();
  });
  field.addEventListener("keydown", (event) => {
    if (event.isComposing || !["Enter", "Escape"].includes(event.key)) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Enter") submitWords();
    else send("answer", { number });
  });
  return [field, done];
}

/** A number answers a question. What Kestrel may do takes Enter too, as a number is soon typed. */
function pickChoice(event) {
  if (!/^[1-9]$/.test(event.key) || event.ctrlKey || event.metaKey || event.altKey) return false;
  const row = dock.querySelector(`.choice-row[data-index="${event.key}"]`);
  if (!row) return false;
  event.preventDefault();
  if (row.closest(".permission")) row.focus();
  else row.click();
  return true;
}

/* Collapsible Backgrounds strip (Active on top, Finished below) */

function renderBackgrounds() {
  if (!backgroundsEl) return;
  const all = state.backgrounds ?? [];
  backgroundsEl.hidden = all.length === 0;
  if (!all.length) {
    backgroundsEl.replaceChildren();
    syncStackVisibility();
    return;
  }

  const active = all.filter((b) => b.status === "running");
  const finished = all.filter((b) => b.status !== "running");

  const header = make(
    "button",
    {
      type: "button",
      class: `queue-head${backgroundsExpanded ? " open" : ""}`,
      "aria-expanded": String(backgroundsExpanded),
      onclick: () => {
        backgroundsExpanded = !backgroundsExpanded;
        renderBackgrounds();
      },
    },
    icon("layers"),
    make("span", { class: "queue-title" }, "Backgrounds"),
    active.length > 0 && make("span", { class: "bg-active-badge" }, `${active.length} active`),
    make("span", { class: "queue-badge" }, String(all.length)),
    make("span", { class: "chev" }, icon("chevronDown")),
  );

  const renderGroup = (label, list) =>
    list.length > 0
      ? [
          make("div", { class: "bg-group-label" }, label),
          ...list.map((entry) => {
            const openOut = expandedBg.has(entry.id);
            const markKind = entry.status === "running" ? "in_progress" : entry.status === "failed" ? "failed" : "completed";
            return make(
              "div",
              { class: "bg-item" },
              make(
                "button",
                {
                  type: "button",
                  class: "bg-row",
                  onclick: () => {
                    if (!entry.output) return;
                    if (expandedBg.has(entry.id)) expandedBg.delete(entry.id);
                    else expandedBg.add(entry.id);
                    renderBackgrounds();
                  },
                },
                make("span", { class: `mark ${markKind}` }, icon(markKind)),
                make("span", { class: "bg-title", title: entry.title }, entry.title),
                make("span", { class: "bg-kind" }, entry.kind === "subagent" ? "sub-agent" : "task"),
              ),
              openOut && entry.output && make("pre", { class: "bg-output" }, entry.output),
            );
          }),
        ]
      : [];

  const body = backgroundsExpanded
    ? make("div", { class: "queue-list" }, ...renderGroup("Active", active), ...renderGroup("Finished", finished))
    : undefined;

  backgroundsEl.replaceChildren(make("div", { class: "queue-card" }, header, body));
  syncStackVisibility();
}

/* Collapsible Queued Messages stack */

function renderQueue() {
  const count = state.queue.length;
  queue.hidden = count === 0;
  if (!count) {
    queue.replaceChildren();
    syncStackVisibility();
    return;
  }

  const header = make(
    "button",
    {
      type: "button",
      class: `queue-head${queueExpanded ? " open" : ""}`,
      "aria-expanded": String(queueExpanded),
      onclick: () => {
        queueExpanded = !queueExpanded;
        renderQueue();
      },
    },
    make("span", { class: "queue-title" }, "Queued Messages"),
    make("span", { class: "queue-badge" }, String(count)),
    make("span", { class: "chev" }, icon("chevronDown")),
  );

  const list = queueExpanded
    ? make(
        "div",
        { class: "queue-list" },
        ...state.queue.map((text, number) =>
          make(
            "div",
            { class: "queue-row" },
            make("span", { class: "queue-text", title: text }, text),
            make(
              "div",
              { class: "queue-actions" },
              iconButton("steer", "Send now", () => send("steerQueued", { number })),
              iconButton("edit", "Edit", () => send("editQueued", { number })),
              iconButton("remove", "Remove", () => send("drop", { number })),
            ),
          ),
        ),
      )
    : undefined;

  queue.replaceChildren(make("div", { class: "queue-card" }, header, list));
  syncStackVisibility();
}

/* Scroll & working state */

const isAtEnd = () => place.scrollHeight - place.scrollTop - place.clientHeight < 40;
const showDown = () => { down.hidden = isAtEnd(); };
const toEnd = () => { place.scrollTop = place.scrollHeight; };

function following(change) {
  const follows = isAtEnd();
  change();
  showQuestion();
  showWorking();
  if (follows) toEnd();
  showDown();
}

function showWorking() {
  const isWork = (item) => item?.kind === "tool" || item?.kind === "thought";
  const hasLiveWork = isWork(items.at(-1)) || items.some((it) => it?.status === "pending" || it?.status === "in_progress");
  working.hidden = !state.isBusy || questions.size > 0 || hasLiveWork;
}

function showState() {
  document.body.classList.toggle("busy", state.isBusy);
  notice.hidden = state.items > 0 || state.isBusy;
  const noFolder = state.hasFolder === false;
  at("no-folder").hidden = !noFolder;
  at("notice-ideas").hidden = noFolder;
  input.disabled = noFolder;
  if (!questions.size) {
    input.placeholder = noFolder
      ? "Open a folder to chat with Kestrel…"
      : state.isBusy
        ? "Enter to steer · Tab to queue…"
        : "Ask Kestrel…";
  }
  renderBackgrounds();
  renderQueue();
  const chip = (name, title, remove) =>
    make("span", { class: "chip", title }, name, iconButton("remove", `Remove ${name}`, remove));
  attached.replaceChildren(...state.attached.map((name, number) => chip(name, "", () => send("detach", { number }))));
  if (state.selected) {
    const title = "The selected code goes with your next message";
    attached.append(chip(state.selected, title, () => send("detachSelection")));
  }
  const isMode = ({ id }) => id === "mode";
  at("mode").replaceChildren(...state.options.filter(isMode).map(option));
  options.replaceChildren(...state.options.filter((one) => !isMode(one)).map(option));
  showContext();
  showAction();
}

function showContext() {
  room.hidden = !state.context;
  if (!state.context) {
    openContext(false);
    return;
  }
  const { used, compactAt, parts } = state.context;
  const left = Math.max(0, compactAt - used);
  const share = Math.max(0, Math.min(1, left / compactAt));
  const all = parts.reduce((sum, { tokens }) => sum + tokens, 0) || 1;
  const largest = Math.max(1, ...parts.map(({ tokens }) => tokens));
  form.classList.toggle("little", share < LITTLE);
  if (gauge) {
    gauge.hidden = true;
    gauge.firstElementChild.style.width = `${share * 100}%`;
  }
  const ring = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  ring.setAttribute("viewBox", "0 0 16 16");
  ring.setAttribute("class", "ctx-ring");
  ring.setAttribute("aria-hidden", "true");
  const r = 5.5;
  const circ = 2 * Math.PI * r;
  const track = document.createElementNS("http://www.w3.org/2000/svg", "circle");
  track.setAttribute("cx", "8");
  track.setAttribute("cy", "8");
  track.setAttribute("r", String(r));
  track.setAttribute("class", "ctx-ring-track");
  const fill = document.createElementNS("http://www.w3.org/2000/svg", "circle");
  fill.setAttribute("cx", "8");
  fill.setAttribute("cy", "8");
  fill.setAttribute("r", String(r));
  fill.setAttribute("class", "ctx-ring-fill");
  fill.setAttribute("stroke-dasharray", String(circ));
  fill.setAttribute("stroke-dashoffset", String(circ * share));
  ring.append(track, fill);
  room.replaceChildren(
    ring,
    make("span", {}, left ? `${Math.max(1, Math.floor(share * 100))}% left` : "Full"),
  );
  room.title = `${short.format(used)} of ${short.format(compactAt)} tokens used. Show what fills the context`;
  at("left").textContent = left ? `${short.format(left)} tokens left.` : "The context is full.";
  at("then").textContent = left
    ? "After that, Kestrel replaces older messages with a summary."
    : "Kestrel replaces older messages with a summary at the next step.";
  at("parts").replaceChildren(
    ...parts.map(({ name, tokens }) => {
      const bar = make("div", {});
      bar.style.width = `${(tokens / largest) * 100}%`;
      return make(
        "tr",
        {},
        make("th", { scope: "row" }, name[0].toUpperCase() + name.slice(1)),
        make("td", { class: "bar-of", "aria-hidden": "true" }, bar),
        make("td", {}, short.format(tokens)),
        make("td", {}, tokens / all < 0.01 ? "<1%" : `${Math.round((tokens / all) * 100)}%`),
      );
    }),
  );
  at("compact").disabled = at("keep").disabled = !state.items;
}

function openContext(opens) {
  context.hidden = !opens;
  room.setAttribute("aria-expanded", String(opens));
  if (opens) suggestions.hidden = true;
}

function option({ id, name, value, choices }) {
  return createSelect({
    id,
    label: name,
    value,
    options: choices,
    disabled: state.isBusy,
    onChange: (next) => send("option", { id, value: next }),
  });
}

function showAction() {
  const hasText = Boolean(input.value.trim());
  const stops = state.isBusy && !hasText;
  action.replaceChildren(icon(stops ? "stop" : "send"));
  action.title = stops
    ? "Stop (Escape)"
    : takesAnswer()
      ? "Answer with this"
      : state.isBusy
        ? "Steer mid-turn (Enter) · Tab to queue"
        : "Send (Enter)";
  action.setAttribute("aria-label", action.title);
  action.classList.toggle("stops", stops);
  action.disabled = state.hasFolder === false || (!state.isBusy && !hasText);
  if (stopTurn) {
    stopTurn.replaceChildren(icon("stop"));
    stopTurn.hidden = !(state.isBusy && hasText);
  }
}

/* Composer & shortcuts */

function fit() {
  input.style.height = "auto";
  input.style.height = `${Math.min(input.scrollHeight, 240)}px`;
  editor.setState({ said, draft: input.value });
  showAction();
  suggest();
}

function submit(queueForLater = false) {
  const text = input.value.trim();
  if (!text) {
    if (state.isBusy) send("stop");
    return;
  }
  if (takesAnswer()) {
    send("answer", { number: JSON.parse(dock.dataset.shown)[0], words: text });
    input.value = "";
    fit();
    return;
  }
  if (said.at(-1) !== text) said.push(text);
  said.splice(0, said.length - HISTORY);
  recalled = said.length;
  send("send", { text, queue: Boolean(queueForLater) });
  input.value = "";
  fit();
}

function suggest() {
  const typed = takesAnswer() ? undefined : /^\/(\S*)$/.exec(input.value)?.[1].toLowerCase();
  const fitting = typed === undefined ? [] : state.commands.filter(({ name }) => name.toLowerCase().includes(typed));
  fitting.sort((a, b) => b.name.toLowerCase().startsWith(typed) - a.name.toLowerCase().startsWith(typed));
  chosen = Math.min(chosen, Math.max(0, fitting.length - 1));
  suggestions.hidden = !fitting.length;
  if (fitting.length) openContext(false);
  suggestions.replaceChildren(
    ...fitting.map(({ name, description, hint }, number) =>
      make(
        "div",
        {
          role: "option",
          class: "suggestion",
          "aria-selected": String(number === chosen),
          "data-name": name,
          onmousedown: (event) => { event.preventDefault(); complete(name); },
        },
        make("b", {}, `/${name} `),
        make("span", {}, hint),
        make("div", {}, description),
      ),
    ),
  );
  suggestions.children[chosen]?.scrollIntoView({ block: "nearest" });
}

function complete(name) {
  input.value = `/${name} `;
  chosen = 0;
  input.focus();
  fit();
}

const recalledText = () => (recalled < 0 ? earlier.at(recalled) : said[recalled]);

function recall(step) {
  const next = recalled + step;
  if (next < -earlier.length || next > said.length) return;
  recalled = next;
  input.value = recalledText() ?? "";
  fit();
}

const isOneLineOfBefore = () => input.value === recalledText() && !input.value.includes("\n");

room.addEventListener("click", () => openContext(context.hidden));
at("compact").addEventListener("click", () => {
  openContext(false);
  send("send", { text: "/compact" });
  input.focus();
});
at("keep").addEventListener("click", () => {
  input.value = `/compact ${input.value.trim()}`;
  openContext(false);
  input.focus();
  fit();
});
document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || context.hidden) return;
  event.stopPropagation();
  openContext(false);
  room.focus();
}, true);
document.addEventListener("pointerdown", ({ target }) => {
  if (!context.contains(target) && target !== room) openContext(false);
});

at("open-folder")?.addEventListener("click", () => send("openFolder"));
stopTurn?.addEventListener("click", () => send("stop"));
input.addEventListener("input", () => { chosen = 0; fit(); });
input.addEventListener("blur", () => { suggestions.hidden = true; });
input.addEventListener("keydown", (event) => {
  if (event.isComposing) return;
  const has = (key) => event.key === key && !event.shiftKey && !event.altKey;
  const handled = () => event.preventDefault();
  if (!suggestions.hidden) {
    const count = suggestions.children.length;
    if (has("ArrowDown") || has("ArrowUp")) {
      handled();
      chosen = (chosen + (event.key === "ArrowDown" ? 1 : count - 1)) % count;
      suggest();
      return;
    }
    const name = suggestions.children[chosen].dataset.name;
    if (has("Tab") || (has("Enter") && input.value !== `/${name}`)) {
      handled();
      complete(name);
      return;
    }
  }
  if (!dock.hidden && !input.value && pickChoice(event)) return;
  if (has("Enter")) {
    handled();
    submit(false);
  } else if (has("Tab") && state.isBusy && !takesAnswer() && input.value.trim()) {
    handled();
    submit(true);
  } else if (has("Escape")) {
    if (!suggestions.hidden) suggestions.hidden = true;
    else if (questions.size > 0) {
      const [firstNumber] = questions.keys();
      send("answer", { number: firstNumber });
    } else if (state.isBusy) send("stop");
  } else if (has("ArrowUp") && !input.value && !dock.hidden) {
    handled();
    [...dock.querySelectorAll(".choice-row")].at(-1)?.focus();
  } else if (has("ArrowUp") && ((input.selectionStart === 0 && input.selectionEnd === 0) || isOneLineOfBefore())) {
    handled();
    recall(-1);
  } else if (has("ArrowDown") && input.selectionStart === input.value.length && recalled < said.length) {
    handled();
    recall(1);
  }
});
dock.addEventListener("keydown", (event) => {
  if (event.target.matches("input, textarea")) return;
  if (pickChoice(event)) return;
  const step = { ArrowUp: -1, ArrowLeft: -1, ArrowDown: 1, ArrowRight: 1 }[event.key];
  const buttons = [...dock.querySelectorAll(".choice-row, .choice-skip")];
  const now = buttons.indexOf(document.activeElement);
  if (event.key !== "Escape" && (!step || now < 0)) return;
  event.preventDefault();
  (step ? (buttons[Math.max(0, now + step)] ?? input) : input).focus();
});
input.addEventListener("paste", (event) => {
  for (const file of event.clipboardData.files) {
    if (!file.type.startsWith("image/")) continue;
    event.preventDefault();
    const reader = new FileReader();
    reader.onload = () => send("image", { image: reader.result.split(",")[1], media: file.type });
    reader.readAsDataURL(file);
  }
});
form.addEventListener("submit", (event) => { event.preventDefault(); submit(); });
at("attach").append(icon("add"));
at("attach").addEventListener("click", () => send("attach"));
down.append(icon("down"));
down.addEventListener("click", toEnd);
place.addEventListener("scroll", showDown);
addEventListener("resize", showDown);
at("box").addEventListener("click", ({ target }) => {
  if (target.matches("#box, .bar, #mode")) input.focus();
});
for (const button of document.querySelectorAll(".start")) {
  button.addEventListener("click", () => {
    input.value = button.dataset.prompt ?? button.textContent;
    input.focus();
    fit();
  });
}

window.addEventListener("message", ({ data }) => {
  switch (data.type) {
    case "all":
      state = data.state;
      items = [...data.items];
      rebuildQuestions();
      renderLog();
      showQuestion();
      showState();
      showWorking();
      toEnd();
      showDown();
      break;
    case "change":
      following(() => {
        for (const [number, item] of data.items) items[number] = item;
        if (data.state) state = data.state;
        rebuildQuestions();
        renderLog();
        if (data.state) showState();
      });
      break;
    case "earlier":
      earlier = data.messages.filter((text) => !said.includes(text));
      break;
    case "restore":
      input.value = [data.text, input.value].filter(Boolean).join("\n\n");
      fit();
      break;
    case "focus":
      input.focus();
      break;
  }
});

input.value = saved.draft ?? "";
fit();
send("ready");
