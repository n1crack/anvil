// How the sidebar's selection highlight travels (placeSel) and where the hover card lands.
// happy-dom has no layout: rows get their offsets from data-top, and the reflow read between
// "start where it lands" and "slide" is spied on to see what the highlight did.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, beforeAll, describe, expect, test, vi } from "vite-plus/test";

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
const ROW = 40;
let app: typeof import("../src/app");

beforeAll(async () => {
  localStorage.clear();
  localStorage.setItem("selected", "vuefinder");
  localStorage.setItem("mode", "apps");
  localStorage.setItem("tab", "overview");
  const html = readFileSync(resolve(import.meta.dirname, "../index.html"), "utf8");
  document.documentElement.innerHTML = html.replace(/<!doctype html>/i, "").replace(/<script[\s\S]*?<\/script>|<link[^>]*>/g, "");
  await import("./mock.js");
  w.mockSetup = { resolver: true, ports: true, trusted: true, php: true, shims: true };
  await import("../src/main");
  app = await import("../src/app");
  await wait(150);
  const num = (name: string, f: (e: HTMLElement) => number) =>
    Object.defineProperty(HTMLElement.prototype, name, {
      configurable: true,
      get() {
        return f(this);
      },
    });
  num("offsetTop", (e) => Number(e.dataset.top ?? 0));
  num("offsetHeight", (e) => (e.classList.contains("hover-card") ? 100 : ROW));
});
afterEach(() => vi.restoreAllMocks());

/** Select `name` by hand at `top`, as the list's own render would, and say what the highlight did. */
function placeAt(name: string, top: number, now: number) {
  vi.spyOn(performance, "now").mockReturnValue(now);
  const list = $("#list");
  const hl = $("#list .sel-hl");
  const log: string[] = [];
  Object.defineProperty(hl, "offsetWidth", {
    configurable: true,
    get: () => (log.push(`${hl.style.transition}|${hl.style.transform}`), 0),
  });
  for (const r of $$("#list .item")) r.setAttribute("aria-current", String(r.dataset.name === name));
  $(`#list .item[data-name="${name}"]`).dataset.top = String(top);
  app.placeSel(list);
  return { log, hl };
}
const at = (y: number) => `translate(0px, ${y}px)`;

describe("the selection highlight", () => {
  test("a short move keeps the slide: no landing first, no override of the curve", () => {
    placeAt("shop", 0, 1000);
    const { log, hl } = placeAt("notes", 2 * ROW, 5000);
    expect(log).toEqual([]);
    expect(hl.style.transition).toBe("");
    expect(hl.style.transform).toBe(at(2 * ROW));
  });

  test("a long move starts two rows short on the side it comes from, then slides", () => {
    placeAt("shop", 0, 1000);
    const down = placeAt("notes", 40 * ROW, 5000);
    expect(down.log).toEqual([`none|${at(38 * ROW)}`]);
    expect(down.hl.style.transition).toBe("");
    expect(down.hl.style.transform).toBe(at(40 * ROW));
    const up = placeAt("shop", 10 * ROW, 9000);
    expect(up.log).toEqual([`none|${at(12 * ROW)}`]);
    expect(up.hl.style.transform).toBe(at(10 * ROW));
  });

  test("moves in quick succession get a short transition with no overshoot", () => {
    placeAt("shop", 0, 1000);
    placeAt("notes", ROW, 5000);
    const { hl } = placeAt("shop", 2 * ROW, 5050);
    expect(hl.style.transition).toBe("transform 0.1s ease-out");
    expect(placeAt("notes", 3 * ROW, 9000).hl.style.transition).toBe("");
  });

  test("a mode switch lands the highlight at once, whatever the distance", async () => {
    app.setMode("services");
    await wait(150);
    $("#list .item").click(); // a service is selected, so the highlight shows in this mode too
    await wait(100);
    app.setMode("apps");
    await wait(150);
    placeAt("shop", 30 * ROW, 1000);
    const log: string[] = [];
    const hl = $("#list .sel-hl");
    Object.defineProperty(hl, "offsetWidth", {
      configurable: true,
      get: () => (log.push(`${hl.style.transition}|${hl.style.transform}`), 0),
    });
    app.setMode("services");
    await wait(150);
    expect($$("#list .item").length).toBeGreaterThan(0);
    expect(log.at(-1)).toBe(`none|${at(0)}`);
    expect(hl.style.transform).toBe(at(0));
    app.setMode("apps");
    await wait(150);
  });

  test("a list without the old row lands at once too", () => {
    placeAt("shop", 30 * ROW, 1000);
    const hl = $("#list .sel-hl");
    hl.dataset.row = "gone-app";
    const { log } = placeAt("notes", 31 * ROW, 5000);
    expect(log).toEqual([`none|${at(31 * ROW)}`]);
  });
});

describe("each mode keeps its own scroll", () => {
  test("a mode comes back where it was left, a first visit starts at the top", async () => {
    const list = $("#list");
    app.setMode("apps");
    await wait(100);
    list.scrollTop = 777;
    app.setMode("services");
    await wait(150);
    expect(list.scrollTop).toBe(0);
    list.scrollTop = 5;
    app.setMode("apps");
    await wait(150);
    expect(list.scrollTop).toBe(777);
  });
});

describe("the hover card", () => {
  const hover = async (name: string, rowTop: number) => {
    const row = $(`#list .item[data-name="${name}"]`);
    vi.spyOn(row, "getBoundingClientRect").mockReturnValue({
      top: rowTop,
      bottom: rowTop + ROW,
      left: 0,
      right: 200,
      width: 200,
      height: ROW,
    } as DOMRect);
    row.dispatchEvent(new MouseEvent("mouseenter"));
    await wait(650);
    return $(".hover-card");
  };

  test("a row near the window's bottom lifts the card inside it", async () => {
    vi.stubGlobal("innerHeight", 300);
    const card = await hover("notes", 290);
    expect(card).not.toBeNull();
    expect(card.style.top).toBe("192px"); // 300 - 100 tall - 8 margin
    $(`#list .item[data-name="notes"]`).dispatchEvent(new MouseEvent("mouseleave"));
    vi.unstubAllGlobals();
  });

  test("a row with room keeps the card at its top, and the list scrolling hides it", async () => {
    vi.stubGlobal("innerHeight", 800);
    const card = await hover("shop", 120);
    expect(card.style.top).toBe("120px");
    $("#list").dispatchEvent(new Event("scroll"));
    expect($(".hover-card")).toBeNull();
    vi.unstubAllGlobals();
  });
});
