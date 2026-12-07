import { $, ago, dumpsOn, el, invoke, seg, selected, shared, showTab, snap, tab, whenSettled } from "./app";
import { appFile, fileLabel } from "./logs";
import { copy } from "./services";
import { shown } from "./live";

/* Debug tab: an app's dump() and dd() calls and its browser's errors, newest first, live
 * while the tab is shown. app.ts calls debugTab() from showTab. */

type Dump = { t: number; kind: "dump" | "dd"; file: string; line: number; method: string | null; url: string | null; text: string };
type Group = {
  kind: string;
  level: "error" | "warning";
  message: string;
  source?: string;
  status?: number;
  count: number;
  first: number;
  last: number;
  page: string;
  frames?: string[];
};
type View = {
  site: string;
  dumps: Dump[];
  groups: Group[];
  dEnd: number;
  bEnd: number | null;
  filter: string;
  open: Set<string>;
  loaded: boolean;
  busy: boolean;
};

const SHOWN = 500; // rows drawn; the rest are older
const WHERE = 36; // characters of a file label before it is cut
const LINES = 200; // DOM lines of a dump before a fold or "more lines" is opened
const BLOCK = 40; // lines in a block that starts open

let view: View | null = null;
let root: HTMLElement | null = null;
let timer: ReturnType<typeof setInterval> | null = null;

const site = () => snap?.sites.find((x) => x.name === selected);
const cutKey = (name: string) => `debug-cleared:${name}`;
const cutoff = (name: string) => Number(localStorage.getItem(cutKey(name))) || 0;
const clock = (t: number) => new Date(t * 1000).toTimeString().slice(0, 8);
const first = (s: string) => s.split("\n", 1)[0] || "(empty)";

window.debugTab = (r, visible) => {
  const s = site();
  if (!visible || !s) return poll(false);
  root = r;
  if (view?.site !== s.name) {
    view = { site: s.name, dumps: [], groups: [], dEnd: 0, bEnd: null, filter: "all", open: new Set(), loaded: false, busy: false };
    // The last app's rows must not stay under this app's header until its first answer.
    $('[data-panel="debug"]', r)?.replaceChildren();
  }
  draw();
  // Keys held down pass many apps: the first read waits for the one the selection stops on.
  whenSettled("debug", load);
  poll(true);
};

/** New dumps and errors every second, only while the tab is shown in a window that can be seen. */
function poll(on: boolean) {
  clearInterval(timer ?? undefined);
  timer = on ? setInterval(tick, 1000) : null;
}

async function tick() {
  if ($('[data-panel="debug"]', root!)?.hidden !== false) return poll(false);
  if (shown() && document.hasFocus()) await load();
}

/** Asks for what came after what's known; draws only when something did. */
async function load() {
  const v = view;
  const s = site();
  if (!v || !s || v.busy || v.site !== s.name) return;
  v.busy = true;
  try {
    const [d, b] = await Promise.all([
      dumpsOn(s) ? shared("dumps", { site: v.site, from: v.dEnd }).catch(() => null) : null,
      s.browser ? invoke("browser_events", { site: v.site, seen: v.bEnd }).catch(() => null) : null,
    ]);
    if (view !== v) return;
    let changed = !v.loaded;
    if (d) {
      // A reset is the whole log again, and a missing or empty log is read from 0 on every
      // poll: it changes the list only when it differs, else focus and selection would go.
      const last = (l: Dump[]) => l[l.length - 1]?.t;
      const fresh = d.reset ? d.dumps.length !== v.dumps.length || last(d.dumps) !== last(v.dumps) : d.dumps.length > 0;
      if (fresh) {
        v.dumps = d.reset ? d.dumps : v.dumps.concat(d.dumps);
        changed = true;
      }
      v.dEnd = d.end;
    }
    if (b) {
      v.groups = b.groups;
      v.bEnd = b.end;
      changed = true;
    }
    v.loaded = true;
    if (changed) draw();
  } finally {
    v.busy = false;
  }
}

type Item = { key: string; t: number; dump?: Dump; group?: Group };

function items(v: View, bridge: boolean): Item[] {
  const cut = cutoff(v.site);
  const all: Item[] = [
    ...v.dumps
      .filter((d) => d.t > cut)
      .map((dump) => ({ key: `d|${dump.t}|${dump.file}|${dump.line}|${dump.text.length}`, t: dump.t, dump })),
    ...(bridge ? v.groups : [])
      .filter((g) => g.last > cut)
      .map((group) => ({ key: `g|${group.kind}|${group.page}|${group.message}`, t: group.last, group })),
  ];
  return all.sort((a, b) => b.t - a.t);
}

function draw() {
  const v = view;
  const s = site();
  const panel = root && $('[data-panel="debug"]', root);
  if (!v || !s || !panel || !v.loaded) return;
  if ((v.filter === "browser" && !s.browser) || (v.filter === "dump" && !dumpsOn(s))) v.filter = "all";
  const all = items(v, !!s.browser);
  if (!all.length) return panel.replaceChildren(emptyState(s));
  const nd = all.filter((i) => i.dump).length;
  const segs: [string, string][] = [["all", `All ${all.length}`]];
  if (dumpsOn(s)) segs.push(["dump", `Dumps ${nd}`]);
  if (s.browser) segs.push(["browser", `Browser ${all.length - nd}`]);
  const list = el("ol", "logs-list dbg-list");
  const show = () => {
    const rows = all.filter((i) => v.filter === "all" || (v.filter === "dump") === !!i.dump);
    list.replaceChildren(...rows.slice(0, SHOWN).map((i) => row(i, s, v)));
    if (!rows.length) list.append(el("li", "muted dbg-none", "Nothing of this kind."));
    else if (rows.length > SHOWN) list.append(el("li", "muted dbg-none", `Showing the newest ${SHOWN}.`));
  };
  const bar = el("div", "logs-bar");
  bar.append(
    seg("Show", segs, v.filter, (id) => {
      v.filter = id;
      show();
    }),
  );
  const live = el("span", "dbg-live");
  live.append(el("i"), "Live");
  bar.append(live, el("span", "spacer"));
  const logs = $('.tabs [data-tab="logs"]', root!);
  if (logs && !logs.hidden) {
    const to = el("button", "log-link", "Errors are in Logs");
    to.onclick = () => showTab(root, "logs");
    const note = el("span", "dbg-logs");
    note.append(to);
    bar.append(note);
  }
  const clear = el("button", "log-copy", "Clear");
  clear.onclick = () => {
    // The exact time: a dump later in the same second stays.
    localStorage.setItem(cutKey(v.site), String(Math.max(...all.map((i) => i.t))));
    v.open.clear();
    draw();
  };
  bar.append(clear);
  show();
  const box = el("div", "logs");
  box.append(bar, list);
  panel.replaceChildren(box);
}

function emptyState(s) {
  const box = el("div", "logs");
  const e = el("div", "dbg-empty");
  e.append(el("h3", null, "Nothing caught yet"));
  if (dumpsOn(s)) {
    const p = el("p");
    p.append(
      el("code", null, "dump()"),
      " and ",
      el("code", null, "dd()"),
      ` in ${s.name} show up here as they run, and stay on the page as before.`,
    );
    e.append(p);
  }
  if (!s.browser) {
    const p = el("p", null, "JavaScript errors from your browser: ");
    const on = el("button", "log-link", "Turn On Browser Errors");
    on.onclick = () => showTab(root, "settings");
    p.append(on, " in Settings.");
    e.append(p);
  }
  e.append(el("p", "muted", "Agents read the same through Anvil’s MCP."));
  box.append(e);
  return box;
}

const absolute = (s, file: string) => (file.startsWith("/") ? file : `${s.path}/${file}`);

/** `text` in a Markdown fence one backtick longer than its longest run of them, so it can't end it. */
function fenced(text: string) {
  const f = "`".repeat(Math.max(3, ...(text.match(/`+/g) ?? []).map((r) => r.length + 1)));
  return `${f}\n${text}\n${f}`;
}

function row(i: Item, s, v: View) {
  const li = el("li", `log lv-${i.dump ? "dump" : i.group!.level}`);
  const head = el("button", "log-head");
  const open = v.open.has(i.key);
  head.setAttribute("aria-expanded", String(open));
  const time = el("span", "log-time", ago(new Date(i.t * 1000)));
  time.title = new Date(i.t * 1000).toLocaleString();
  const level = el("span", "log-level");
  level.append(el("i", "log-dot"), i.dump ? i.dump.kind : i.group!.kind);
  head.append(time, level, el("span", "log-msg", first(i.dump?.text ?? i.group!.message)));
  let where: HTMLElement;
  if (i.dump) {
    const d = i.dump;
    const req = [d.method, d.url].filter(Boolean).join(" ");
    if (req) head.append(el("span", "dbg-req", req));
    where = fileLabel({ path: s.path, site: s.name }, absolute(s, d.file), d.line);
  } else {
    const g = i.group!;
    if (g.count > 1) head.append(el("span", "log-count", `×${g.count}`));
    head.append(el("span", "dbg-req", `page ${g.page}`));
    where = el("span", "log-file", (g.source ?? "").replace(/^https?:\/\/[^/]+/, ""));
    where.title = g.source ?? "";
  }
  where.classList.add("dbg-where");
  // Cut from the start, so the file's name and line stay: "…/CheckoutController.php:42".
  const full = where.textContent!;
  if (full.length > WHERE) where.textContent = `…${full.slice(-(WHERE - 1))}`;
  if (full) {
    where.title ||= full;
    head.style.paddingRight = `${Math.ceil(Math.min(full.length, WHERE) * 7.3) + 28}px`;
  }
  li.append(head, where);
  const detail = () => {
    $(".log-detail", li)?.remove();
    if (v.open.has(i.key)) li.append(i.dump ? dumpDetail(i.dump, s) : groupDetail(i.group!));
  };
  head.onclick = () => {
    if (!v.open.delete(i.key)) v.open.add(i.key);
    head.setAttribute("aria-expanded", String(v.open.has(i.key)));
    detail();
  };
  if (open) detail();
  return li;
}

function metaLine(what: string, text: string) {
  const top = el("div", "log-meta");
  const cp = el("button", "log-copy", "Copy for AI");
  cp.onclick = () => copy(text, cp);
  top.append(el("span", null, what), cp);
  return top;
}

function dumpDetail(d: Dump, s) {
  const box = el("div", "log-detail");
  const req = [d.method, d.url].filter(Boolean).join(" ");
  const rel = appFile(s.path, absolute(s, d.file)) ?? d.file;
  const head = `${d.kind}() at ${rel}${d.line ? `:${d.line}` : ""}`;
  const text = `${head}\n${req ? `${req} · ` : ""}${clock(d.t)}\n\n${fenced(d.text.slice(0, 8192))}`;
  const pre = el("pre", "log-text dbg-dump");
  pre.append(...dumpLines(d.text));
  box.append(metaLine(`${d.kind}()${req ? ` · ${req}` : ""} · ${clock(d.t)}${d.url ? " · also shown on the page" : ""}`, text), pre);
  return box;
}

function groupDetail(g: Group) {
  const box = el("div", "log-detail");
  const frames = g.frames ?? [];
  const text =
    `Browser ${g.level}: ${g.message}${g.count > 1 ? ` (×${g.count})` : ""}\nPage ${g.page}${g.source ? `\nAt ${g.source}` : ""}` +
    (frames.length ? `\n\n${fenced(frames.join("\n"))}` : "");
  const when = g.count > 1 ? `${g.count} times · last ${clock(g.last)}` : clock(g.last);
  box.append(metaLine(`${g.kind} · page ${g.page} · ${when}`, text));
  if (g.message.includes("\n") || frames.length) box.append(el("pre", "log-text", [g.message, ...frames].join("\n")));
  return box;
}

// ---- the dump's text: highlighted, with its brackets folded ----

const TOKEN = /("(?:[^"\\\n]|\\.)*")(\s*=>)?|(#\d+)|\b(null|true|false)\b|(-?\b\d+(?:\.\d+)?\b)/g;
const OPENS = /[[{](?:#\d+)?\s*$/;
const indentOf = (l: string) => l.length - l.trimStart().length;

const chevron = (open: boolean) =>
  `<svg viewBox="0 0 16 16" width="9" height="9" aria-hidden="true"><path d="${open ? "M4 6l4 4 4-4" : "M6 4l4 4-4 4"}" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>`;

const span = (cls: string, text: string) => el("span", cls, text);

/** One line's pieces: strings, numbers, null/true/false, `#id`s and a leading class name colored. */
function highlight(line: string): (Node | string)[] {
  const out: (Node | string)[] = [];
  let at = 0;
  const cls = line.match(/^(\s*)([A-Za-z_\\][\w\\]*)(?= \{)/);
  if (cls) {
    out.push(cls[1], span("hl-tag", cls[2]));
    at = cls[0].length;
  }
  TOKEN.lastIndex = at;
  for (let m: RegExpExecArray | null; (m = TOKEN.exec(line));) {
    out.push(line.slice(at, m.index));
    // A key ("id" =>) stays plain; a value is colored.
    out.push(m[1] && !m[2] ? span("hl-str", m[0]) : m[3] || m[4] ? span("hl-mute", m[0]) : m[5] ? span("hl-num", m[0]) : m[0]);
    at = TOKEN.lastIndex;
  }
  out.push(line.slice(at));
  return out;
}

function lineNode(...parts: (Node | string)[]) {
  const l = el("span", "dbg-line");
  l.append(...parts, "\n");
  return l;
}

/** The line that closes the block opened at `i`: the next with its indent starting with ] or }. */
function closer(lines: string[], i: number, b: number) {
  const ind = indentOf(lines[i]);
  for (let j = i + 1; j < b; j++) {
    const k = indentOf(lines[j]);
    if (k === ind && /^[\]}]/.test(lines[j].trimStart())) return j;
    if (k < ind && lines[j].trim()) return -1;
  }
  return -1;
}

/** The DOM of `lines[a..b)`, at most `budget.n` lines of it: a block opens only in the first
 * two levels, at most `BLOCK` lines long, and when it fits, else it is folded; lines past the
 * budget wait behind "more". */
function build(lines: string[], a: number, b: number, depth: number, budget: { n: number }): Node[] {
  const out: Node[] = [];
  for (let i = a; i < b; i++) {
    if (budget.n <= 0) {
      const more = el("button", "dbg-more", `… ${b - i} more lines`);
      more.onclick = () => more.replaceWith(...build(lines, i, b, depth, { n: LINES }));
      out.push(more);
      break;
    }
    const line = lines[i];
    const end = OPENS.test(line) ? closer(lines, i, b) : -1;
    if (end < 0) {
      budget.n--;
      out.push(lineNode(...highlight(line)));
      continue;
    }
    const from = i + 1; // `i` moves on to the closing line below
    let open = depth < 2 && end - from <= BLOCK && end - i + 1 <= budget.n;
    budget.n -= open ? 2 : 1;
    const ind = indentOf(line);
    const btn = el("button", "dbg-fold");
    btn.setAttribute("aria-label", "Fold");
    const sum = span("dbg-sum", "");
    sum.append(span("hl-mute", `…${end - from}`), lines[end].trim());
    const kids = span("dbg-kids", "");
    const fill = () => {
      btn.setAttribute("aria-expanded", String(open));
      btn.innerHTML = chevron(open);
      sum.hidden = open;
      kids.replaceChildren(...(open ? [...build(lines, from, end, depth + 1, { n: LINES }), lineNode(...highlight(lines[end]))] : []));
    };
    btn.onclick = () => {
      open = !open;
      fill();
    };
    // The first open takes from the shared budget, so what is drawn at once stays small.
    if (open) {
      btn.setAttribute("aria-expanded", "true");
      btn.innerHTML = chevron(true);
      sum.hidden = true;
      kids.append(...build(lines, from, end, depth + 1, budget), lineNode(...highlight(lines[end])));
    } else fill();
    const headText = highlight(line.slice(ind));
    out.push(lineNode(line.slice(0, ind), btn, ...headText, sum), kids);
    i = end;
  }
  return out;
}

/** A dump's text as DOM: each line a `.dbg-line`, colored, its `[ … ]` and `{ … }` blocks
 * with a fold button. Exported for tests. */
export function dumpLines(text: string): Node[] {
  const lines = text.split("\n");
  return build(lines, 0, lines.length, 0, { n: LINES });
}

// app.ts may have drawn the tab before this file loaded.
if (tab === "debug") window.debugTab($("#site"), true);
