// The app list's selection and refresh paths, with Show Hidden Applications on (showHidden is read once at load).
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { beforeAll, describe, expect, test } from "vite-plus/test";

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

describe("loads wait for the selection to settle", () => {
  const asked = (cmd: string) => (w.mockCalls as [string, any][]).filter(([c]) => c === cmd);
  const down = () => $("#list").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
  const PER_APP = ["git_info", "touched", "packages", "log_sources", "processes", "agent_activity", "requests_read"];

  test("five quick key presses load only the app they stop on", async () => {
    $('#list [data-name="shop"]').click();
    await wait(400);
    $('#list [data-name="shop"]').focus();
    w.mockCalls.length = 0;
    for (let i = 0; i < 5; i++) {
      down();
      await wait(15);
    }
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
});
