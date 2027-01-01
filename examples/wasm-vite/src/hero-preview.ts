/** Animates the hero Kestrel CLI preview card with realistic typing, diffs, and test runs. */

interface Scenario {
  branch: string;
  cmd: [bin: string, flag1: string, arg1: string, flag2: string, arg2: string];
  prompt: string;
  file: string;
  line: string;
  del: string;
  add: string;
  testCmd: string;
  passed: string;
  meta: string;
}

const SCENARIOS: Scenario[] = [
  {
    branch: "fix-checkout",
    cmd: ["kestrel", "--worktree", "fix-checkout", "--max-cost", "2"],
    prompt: "Fix rounding bug in checkout total & run tests",
    file: "src/checkout.ts",
    line: "line 42",
    del: "- return items.reduce((s, i) => s + i.price, 0);",
    add: "+ return Math.round(sumCents(items)) / 100;",
    testCmd: "npm test -- checkout.test.ts",
    passed: "4 passed",
    meta: "(118 ms · net off · $0.014)",
  },
  {
    branch: "retry-webhook",
    cmd: ["kestrel", "--worktree", "retry-webhook", "--max-cost", "1"],
    prompt: "Cap exponential retry delay at 30 seconds",
    file: "worker/retry.py",
    line: "line 19",
    del: "- delay = base * (2 ** attempt)",
    add: "+ delay = min(30.0, base * (2 ** attempt))",
    testCmd: "pytest -q tests/test_retry.py",
    passed: "7 passed",
    meta: "(94 ms · net off · $0.009)",
  },
  {
    branch: "audit-auth",
    cmd: ["kestrel", "--worktree", "audit-auth", "--mode", "interactive"],
    prompt: "Use constant-time comparison for API tokens",
    file: "src/auth.rs",
    line: "line 64",
    del: "- if token.as_bytes() == expected.as_bytes() {",
    add: "+ if subtle_eq(token.as_bytes(), expected.as_bytes()) {",
    testCmd: "cargo test --lib auth::tests",
    passed: "12 passed",
    meta: "(142 ms · net off · $0.011)",
  },
];

const SPINNER = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

function tok(cls: string, text: string): HTMLSpanElement {
  const el = document.createElement("span");
  el.className = cls;
  el.textContent = text;
  return el;
}

function lineEl(cls = "preview-line"): HTMLDivElement {
  const el = document.createElement("div");
  el.className = cls;
  return el;
}

export function initHeroPreview(): void {
  const pre = document.getElementById("hero-preview-code");
  const code = pre?.querySelector("code");
  const branchEl = document.getElementById("hero-preview-branch");
  const card = pre?.closest(".hero-preview");
  if (!pre || !code || !branchEl) return;

  if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;

  let paused = false;
  card?.addEventListener("mouseenter", () => (paused = true));
  card?.addEventListener("mouseleave", () => (paused = false));

  const sleep = async (ms: number) => {
    let remaining = ms;
    while (remaining > 0) {
      const step = Math.min(remaining, 80);
      await new Promise((resolve) => setTimeout(resolve, step));
      if (!paused && !document.hidden) remaining -= step;
    }
  };

  async function spin(target: HTMLElement, durationMs: number) {
    const start = performance.now();
    let frame = 0;
    while (performance.now() - start < durationMs) {
      target.textContent = SPINNER[frame++ % SPINNER.length];
      await sleep(75);
    }
  }

  async function playScenario(s: Scenario) {
    branchEl!.textContent = s.branch;
    code!.replaceChildren();

    // 1. Command line with typing motion + cursor
    const cmdRow = lineEl("preview-line is-visible");
    const cursor = document.createElement("span");
    cursor.className = "preview-cursor";
    cursor.setAttribute("aria-hidden", "true");
    cmdRow.append(tok("tok-k", "$ "), cursor);
    code!.append(cmdRow);

    const parts: [string, string][] = [
      ["tok-f", s.cmd[0]],
      ["", " "],
      ["tok-flag", s.cmd[1]],
      ["", ` ${s.cmd[2]} `],
      ["tok-flag", s.cmd[3]],
      ["", " "],
      ["tok-n", s.cmd[4]],
    ];

    for (const [cls, segment] of parts) {
      const holder = cls ? tok(cls, "") : document.createTextNode("");
      cmdRow.insertBefore(holder, cursor);
      for (const ch of segment) {
        if (holder instanceof HTMLElement) holder.textContent += ch;
        else holder.textContent = (holder.textContent ?? "") + ch;
        await sleep(24);
      }
    }
    await sleep(220);
    cursor.remove();

    // 2. Prompt line
    const promptRow = lineEl("preview-line preview-enter");
    promptRow.append(tok("tok-k", "› "), tok("tok-c", s.prompt));
    code!.append(promptRow);
    await sleep(360);

    // 3. Edit step with working spinner -> done check
    const editRow = lineEl("preview-line preview-enter preview-gap");
    const editIcon = tok("tok-k preview-spin", SPINNER[0]);
    editRow.append(editIcon, document.createTextNode(" "), tok("tok-t", "edit_file"), document.createTextNode(` ${s.file} `), tok("tok-c", s.line));
    code!.append(editRow);
    await spin(editIcon, 460);
    editIcon.className = "tok-add";
    editIcon.textContent = "✓";

    // 4. Inline diff lines (- / +)
    const delRow = lineEl("preview-line preview-enter preview-diff-del");
    delRow.append(tok("tok-del", s.del));
    code!.append(delRow);
    await sleep(170);

    const addRow = lineEl("preview-line preview-enter preview-diff-add");
    addRow.append(tok("tok-add", s.add));
    code!.append(addRow);
    await sleep(380);

    // 5. Test verification command + spinner -> passing result
    const testRow = lineEl("preview-line preview-enter preview-gap");
    const testIcon = tok("tok-k preview-spin", SPINNER[0]);
    testRow.append(testIcon, document.createTextNode(" "), tok("tok-t", "bash"), document.createTextNode(" "), tok("tok-s", s.testCmd));
    code!.append(testRow);
    await spin(testIcon, 680);
    testIcon.className = "tok-add";
    testIcon.textContent = "✓";

    const resultRow = lineEl("preview-line preview-enter");
    resultRow.append(tok("tok-add", "✓ "), tok("tok-n", s.passed), document.createTextNode(" "), tok("tok-c", s.meta));
    code!.append(resultRow);

    await sleep(3400);
  }

  void (async () => {
    let index = 0;
    await sleep(900);
    while (true) {
      await playScenario(SCENARIOS[index % SCENARIOS.length]);
      index++;
    }
  })();
}
