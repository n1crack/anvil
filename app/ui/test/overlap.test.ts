// Two commands overlap: the slower one's answer is older-numbered and dropped, and its
// `changed` signal arrived while a command was in flight. Its result must still show.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { beforeAll, expect, test } from "vite-plus/test";

const w = window as any;
const wait = (ms = 30) => new Promise((r) => setTimeout(r, ms));
w.Option ??= function (text = "", value?: string) {
  const o = document.createElement("option");
  o.textContent = text;
  if (value !== undefined) o.value = value;
  return o;
};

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
  await wait(150);
});

test("slow set_secure overlapped by a fast set_group: its result still shows", async () => {
  const app = await import("../src/app");
  await wait(600);
  const before = app.snap!.sites.find((x: any) => x.name === "shop")?.secure;
  w.mockDelay = { set_secure: 900 };
  w.mockCalls.length = 0;
  // HTTPS toggle on shop (slow: cert + web server restart), as the right-click menu does.
  const slow = app.call("set_secure", { site: "shop", on: !before });
  await wait(20);
  // Another quick action meanwhile (Add to Group from a right-click on another app).
  await app.call("set_group", { site: "vuefinder", group: null });
  await wait(700);
  // Rust: config edited, then `changed()` (window.refresh), then the snapshot answers.
  w.mockSnap.sites.find((x: any) => x.name === "shop").secure = !before;
  w.refresh();
  await slow;
  await wait(100);
  w.mockDelay = {};
  expect(app.snap!.sites.find((x: any) => x.name === "shop")?.secure).toBe(!before);
}, 10000);
