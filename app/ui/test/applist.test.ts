// The app list's selection and refresh paths, with Show Hidden Applications on (showHidden is read once at load).
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { beforeAll, describe, expect, test, vi } from "vite-plus/test";

const w = window as any;
const wait = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const $ = (sel: string) => document.querySelector(sel) as HTMLElement;
const $$ = (sel: string) => [...document.querySelectorAll(sel)] as HTMLElement[];
w.Option ??= function (text = "", value?: string) {
  const o = document.createElement("option");
  o.textContent = text;
  if (value !== undefined) o.value = value;
  return o;
};
const current = () => $$('#list .item[aria-current="true"]').map((r) => r.dataset.name);

beforeAll(async () => {
  localStorage.clear();
  localStorage.setItem("selected", "vuefinder");
  localStorage.setItem("mode", "apps");
  localStorage.setItem("tab", "overview");
  localStorage.setItem("showHidden", "1");
  const html = readFileSync(resolve(import.meta.dirname, "../index.html"), "utf8");
  document.documentElement.innerHTML = html.replace(/<!doctype html>/i, "").replace(/<script[\s\S]*?<\/script>|<link[^>]*>/g, "");
  await import("./mock.js");
  w.mockSetup = { resolver: true, ports: true, trusted: true, php: true, shims: true };
  await import("../src/main");
  await wait(150);
});

describe("the app list under refresh", () => {
  test("a hidden app selected, then an equal refresh: list and pane agree", async () => {
    $('#list [data-name="old-blog"]').click();
    await wait(80);
    expect(current()).toEqual(["old-blog"]);
    await wait(550);
    w.refresh();
    await wait(80);
    expect(current()).toEqual([$("#site .site-name").textContent]);
  });

  test("selecting an app whose row is not there builds the list", async () => {
    const app = await import("../src/app");
    $('#list [data-name="notes"]').replaceWith(); // its row is gone, as before a refresh drew it
    app.select("notes");
    expect($('#list [data-name="notes"]')).not.toBeNull();
    expect(current()).toEqual(["notes"]);
    $('#list [data-name="shop"]').click();
    await wait(80);
  });

  test("selecting moves the highlight with aria-current", async () => {
    $('#list [data-name="shop"]').click();
    await wait(80);
    expect(current()).toEqual(["shop"]);
    expect($("#list .sel-hl").dataset.row).toBe("shop");
  });

  test("right-click on the selected row draws nothing and keeps focus on it", async () => {
    const head = $("#site .site-head");
    const row = $('#list [data-name="shop"]');
    $('#list [data-name="vuefinder"]').focus();
    row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait(30);
    expect($("#site .site-head")).toBe(head);
    expect($('#list [data-name="shop"]')).toBe(row);
    expect(document.activeElement).toBe(row);
  });

  test("the right-click menu pops up without git_info, keeps its items, and is closed after use", async () => {
    const names = (items: any[]) => items.map((i) => i.text ?? "—");
    const rightClick = async (name: string) => {
      w.mockCalls.length = 0;
      w.mockMenu = null;
      w.mockMenusClosed = 0;
      $(`#list [data-name="${name}"]`).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
      await wait(40);
    };
    await rightClick("shop");
    expect((w.mockCalls as [string, any][]).filter(([c]) => c === "git_info")).toEqual([]);
    expect(names(w.mockMenu)).toContain("New Worktree…");
    expect(w.mockMenusClosed).toBe(1);
    const hide = (w.mockMenu as any[]).find((i) => i.text === "Hide from Anvil");
    expect(hide).toBeTruthy(); // closed menus' items still carry their actions
    await rightClick("notes");
    expect(names(w.mockMenu)).not.toContain("New Worktree…"); // not a repository
    expect(w.mockMenusClosed).toBe(1);
  });

  test("a menu's items are closed when the next menu is made, not before", async () => {
    $('#list [data-name="shop"]').dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait(40);
    w.mockItemsClosed = 0; // what the menu before it left
    const first = (w.mockMenu as any[]).length + 1; // + the group submenu's items are counted below
    expect(w.mockItemsClosed).toBe(0); // a click may still be on its way
    $('#list [data-name="notes"]').dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait(40);
    expect(w.mockItemsClosed).toBeGreaterThanOrEqual(first); // the items and the submenu's, all of them
  });

  test("a set_secure answer older than a refresh: the row spinner still goes", async () => {
    await wait(550);
    w.mockDelay = { set_secure: 200 };
    $('#list [data-name="shop"]').dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait(30);
    (w.mockMenu as any[]).find((i) => i.text === "Use HTTPS").action();
    await wait(10);
    expect($('#list [data-name="shop"] .spin-dot')).toBeTruthy();
    w.refresh(); // a `changed` arriving while set_secure is in flight
    await wait(400);
    w.mockDelay = {};
    expect($('#list [data-name="shop"] .spin-dot')).toBeNull();
  });
});

describe("a toggle reads one snapshot", () => {
  const asked = (cmd: string) => (w.mockCalls as [string, any][]).filter(([c]) => c === cmd);

  test("the changed signal that comes before the answer asks for no second one", async () => {
    await wait(550);
    w.mockDelay = { set_secure: 100 };
    w.mockCalls.length = 0;
    $('#list [data-name="shop"]').dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait(30);
    (w.mockMenu as any[]).find((i) => i.text === "Use HTTPS").action();
    await wait(10);
    w.refresh(); // what Rust's `changed` does, before the command answers
    await wait(250);
    w.mockDelay = {};
    expect(asked("set_secure")).toHaveLength(1);
    expect(asked("state")).toHaveLength(0);
    // With no command on its way a signal still reads the state.
    await wait(550);
    w.refresh();
    await wait(30);
    expect(asked("state")).toHaveLength(1);
  });
});

describe("a command that is slow to answer", () => {
  test("does not stop a change signal for good: after 2 s it reads the state", async () => {
    await wait(550);
    w.mockDelay = { set_secure: 300 };
    w.mockCalls.length = 0;
    $('#list [data-name="shop"]').dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait(30);
    (w.mockMenu as any[]).find((i) => i.text === "Use HTTPS").action();
    await wait(10);
    const now = Date.now();
    const clock = vi.spyOn(Date, "now").mockReturnValue(now + 2100);
    w.refresh();
    clock.mockRestore();
    await wait(50); // set_secure has not answered yet
    expect((w.mockCalls as [string, any][]).filter(([c]) => c === "state")).toHaveLength(1);
    await wait(400);
    w.mockDelay = {};
    // Past 2 s no refresh was skipped, so the slow answer asks for no extra read.
    expect((w.mockCalls as [string, any][]).filter(([c]) => c === "state")).toHaveLength(1);
  });
});

describe("loads wait for the selection to settle", () => {
  const asked = (cmd: string) => (w.mockCalls as [string, any][]).filter(([c]) => c === cmd);
  const down = () => $("#list").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
  const PER_APP = ["git_info", "touched", "packages", "log_sources", "processes", "agent_activity", "requests_read"];

  test("five quick key presses load only the app they stop on", async () => {
    $('#list [data-name="shop"]').click();
    await wait(400);
    $('#list [data-name="shop"]').focus();
    w.mockCalls.length = 0;
    for (let i = 0; i < 5; i++) down(); // no await between: the loads see one settled selection
    const last = $("#site .site-name").textContent;
    expect(last).not.toBe("shop");
    expect(current()).toEqual([last]); // the panel and the highlight move at once
    await wait(40);
    expect(asked("git_info")).toEqual([]);
    await wait(250);
    expect(asked("git_info")).toEqual([["git_info", { site: last }]]);
    for (const [cmd, args] of w.mockCalls as [string, any][]) if (PER_APP.includes(cmd)) expect(args.site ?? last).toBe(last);
    expect(asked("packages")).toHaveLength(1); // the tab check and the tab's own read share one call
  });

  test("the Resources and Requests tabs read only the app you stop on", async () => {
    $('#list [data-name="shop"]').click();
    await wait(300);
    for (const tabName of ["resources", "requests"]) {
      $(`#site .tabs [data-tab="${tabName}"]`).click();
      await wait(300);
      $('#list [data-name="shop"]').focus();
      w.mockCalls.length = 0;
      for (let i = 0; i < 4; i++) down();
      const last = $("#site .site-name").textContent;
      await wait(300);
      const cmd = tabName === "resources" ? "resources" : "requests_read";
      expect(asked(cmd).map(([, a]) => a.site)).toEqual([last]);
      $('#list [data-name="shop"]').click();
      await wait(300);
    }
    $('#site .tabs [data-tab="overview"]').click();
    await wait(30);
  });

  test("a Resources load for another app does not take the shown app's place", async () => {
    $('#list [data-name="shop"]').click();
    await wait(300);
    $('#site .tabs [data-tab="resources"]').click();
    await wait(300);
    const shopReload = ($(".res-reload") as any).onclick; // reads shop again, as Delete Logs and Caches ends
    const names = $$("#list .item").map((r) => r.dataset.name);
    const start = names[names.length - 5]; // near the end: apps the other tests did not open
    $('#list [data-name="' + start + '"]').click();
    await wait(300);
    $('#list [data-name="' + start + '"]').focus();
    w.mockCalls.length = 0;
    for (let i = 0; i < 3; i++) down();
    const last = $("#site .site-name").textContent;
    shopReload();
    await wait(300);
    expect(asked("resources").map(([, a]) => a.site)).toContain(last);
    $('#site .tabs [data-tab="overview"]').click();
    $('#list [data-name="shop"]').click();
    await wait(300);
  });

  test("a click on the app whose loads wait runs them once", async () => {
    $('#list [data-name="shop"]').click();
    await wait(300);
    $('#list [data-name="shop"]').focus();
    down();
    const next = $("#site .site-name").textContent;
    w.mockCalls.length = 0;
    $(`#list [data-name="${next}"]`).click();
    await wait(300);
    expect(asked("git_info")).toEqual([["git_info", { site: next }]]);
    expect(asked("packages")).toHaveLength(1);
  });

  test("a compose app reached by key lands on Containers when Logs was chosen", async () => {
    const names = $$("#list .item").map((r) => r.dataset.name);
    const before = names[names.indexOf("stack") - 1];
    $('#list [data-name="' + before + '"]').click();
    await wait(300);
    $('#site .tabs [data-tab="logs"]').click();
    await wait(100);
    $('#list [data-name="' + before + '"]').focus();
    down();
    expect($("#site .site-name").textContent).toBe("stack");
    await wait(400);
    expect($("#site .tabs [aria-selected=true]").dataset.tab).toBe("containers");
    $('#site .tabs [data-tab="overview"]').click();
    await wait(30);
  });

  test("a click loads at once", async () => {
    w.mockCalls.length = 0;
    $('#list [data-name="shop"]').click();
    await wait(30);
    expect(asked("git_info")).toEqual([["git_info", { site: "shop" }]]);
  });

  test("an answer for an app no longer shown draws nothing", async () => {
    $('#list [data-name="vuefinder"]').click();
    await wait(300);
    // The first git_info to answer says "stale-shop", the next ones "main".
    let answers = 0;
    w.mockGit = {
      get branch() {
        return answers++ ? "main" : "stale-shop";
      },
    };
    w.mockDelay = { git_info: 120 };
    w.mockCalls.length = 0;
    $('#list [data-name="shop"]').click(); // asks git for shop, slowly
    await wait(20);
    $('#list [data-name="vuefinder"]').click();
    await wait(400);
    w.mockDelay = {};
    delete w.mockGit;
    expect(asked("git_info").map(([, a]) => a.site)).toEqual(["shop", "vuefinder"]);
    expect($("#site .site-name").textContent).toBe("vuefinder");
    expect($('#site [data-panel="git"]').textContent).not.toContain("stale-shop");
    expect($('#site [data-panel="git"]').textContent).toContain("main");
  });

  test("live requests keep coming when the first read is slow", async () => {
    const names = $$("#list .item").map((r) => r.dataset.name);
    const start = names[names.indexOf("vuefinder") - 1];
    $('#list [data-name="' + start + '"]').click();
    await wait(300);
    $('#site .tabs [data-tab="requests"]').click();
    await wait(300);
    for (const slow of [150, 400]) {
      $('#list [data-name="' + start + '"]').focus();
      w.mockDelay = { requests_read: slow };
      down();
      await wait(50);
      w.mockCalls.length = 0;
      await wait(2600);
      expect(asked("requests_tail").length, `first read ${slow} ms`).toBeGreaterThan(0);
      expect($("#site .site-name").textContent).toBe("vuefinder");
      $('#list [data-name="' + start + '"]').click();
      await wait(100);
    }
    w.mockDelay = {};
    $('#site .tabs [data-tab="overview"]').click();
    await wait(30);
  }, 20000);

  test("the Debug tab reads dumps only for the app you stop on", async () => {
    const was = w.mockSnap.sites.map((x: any) => [x, x.dumps, x.can_dump]);
    for (const x of w.mockSnap.sites) Object.assign(x, { dumps: true, can_dump: true });
    w.refresh();
    await wait(100);
    $('#list [data-name="shop"]').click();
    await wait(300);
    $('#site .tabs [data-tab="debug"]').click();
    await wait(300);
    $('#list [data-name="shop"]').focus();
    w.mockCalls.length = 0;
    for (let i = 0; i < 5; i++) down();
    const last = $("#site .site-name").textContent;
    expect(last).not.toBe("shop");
    await wait(300);
    expect(asked("dumps").map(([, a]) => a.site)).toEqual([last]);
    $('#site .tabs [data-tab="overview"]').click();
    for (const [x, d, c] of was) Object.assign(x, { dumps: d, can_dump: c });
    $('#list [data-name="shop"]').click();
    await wait(300);
  });
});
