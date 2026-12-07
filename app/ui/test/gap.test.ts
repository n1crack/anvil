// The dropped command's own `changed` signal is held back by the 0.5 s rule,
// not by `acting` (the latest command started over 2 s ago): it is not counted as skipped.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { beforeAll, expect, test } from "vite-plus/test";

const w = window as any;
const wait = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const $ = (sel: string) => document.querySelector(sel) as HTMLElement;
w.Option ??= function (text = "", value?: string) {
  const o = document.createElement("option");
  o.textContent = text;
  if (value !== undefined) o.value = value;
  return o;
};

beforeAll(async () => {
  localStorage.clear();
  localStorage.setItem("selected", "shop");
  localStorage.setItem("mode", "apps");
  localStorage.setItem("tab", "settings");
  const html = readFileSync(resolve(import.meta.dirname, "../index.html"), "utf8");
  document.documentElement.innerHTML = html.replace(/<!doctype html>/i, "").replace(/<script[\s\S]*?<\/script>|<link[^>]*>/g, "");
  await import("./mock.js");
  w.mockSetup = { resolver: true, ports: true, trusted: true, php: true, shims: true };
  await import("../src/main");
  await wait(150);
});

test("app_ext (2.6 s) overlapped by a 2.15 s set_group that answers 0.15 s before app_ext's signal", async () => {
  const app = await import("../src/app");
  await wait(600);
  const pick = $('[data-panel="settings"] .app-exts select.ext-add') as HTMLSelectElement;
  w.mockDelay = { app_ext: 2600, set_group: 2150 };
  pick.value = "xdebug";
  pick.dispatchEvent(new Event("change")); // n1 at t=0
  await wait(10);
  const y = app.call("set_group", { site: "vuefinder", group: null }); // n2 at t=10, answers t≈2160
  await y;
  await wait(150); // t≈2310: actingAt (10) is over 2 s ago, snapAt (2160) under 0.5 s
  w.mockSnap.sites.find((x: any) => x.name === "shop").ext = ["xdebug"];
  w.refresh();
  await wait(500); // app_ext answers at t≈2600 and is dropped
  w.mockDelay = {};
  expect(app.snap!.sites.find((x: any) => x.name === "shop")?.ext).toContain("xdebug");
}, 15000);
