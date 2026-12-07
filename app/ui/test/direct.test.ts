// A direct askSnap caller (app_ext) overlapped by a later, faster command: its `changed`
// refresh is skipped and its older answer dropped, yet the switch must show its result.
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

test("app_ext overlapped by set_group: the extension it turned on still shows on", async () => {
  const app = await import("../src/app");
  await wait(600);
  const pick = $('[data-panel="settings"] .app-exts select.ext-add') as HTMLSelectElement;
  expect(pick).toBeTruthy();
  w.mockDelay = { app_ext: 900 };
  pick.value = "xdebug";
  pick.dispatchEvent(new Event("change")); // app_ext asked first (n1): builds, then restarts PHP-FPM
  await wait(20);
  await app.call("set_group", { site: "vuefinder", group: null }); // asked later (n2), answers first
  await wait(700);
  // Rust: the config is written, `changed()` evals window.refresh, then the snapshot answers.
  w.mockSnap.sites.find((x: any) => x.name === "shop").ext = ["xdebug"];
  w.refresh();
  await wait(400);
  w.mockDelay = {};
  expect(app.snap!.sites.find((x: any) => x.name === "shop")?.ext).toContain("xdebug");
}, 10000);
