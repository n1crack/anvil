// The main window driven through its DOM, with a mocked backend (test/mock.js).
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, beforeAll, describe, expect, test, vi } from "vite-plus/test";

const w = window as any;
const wait = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const calls = (cmd: string) => (w.mockCalls as [string, any][]).filter(([c]) => c === cmd);
const $ = (sel: string) => document.querySelector(sel) as HTMLElement;
const $$ = (sel: string) => [...document.querySelectorAll(sel)] as HTMLElement[];

async function select(name: string) {
  $(`#list [data-name="${name}"]`).click();
  await wait(80);
}

// happy-dom has no `new Option(text, value)`.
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
  w.mockSetup = { resolver: false, ports: false, trusted: false, php: true, shims: false };
  await import("../src/main");
  await wait(150);
});

describe("setup", () => {
  // The titlebar button only opens the bubble; each step runs from its own button there.
  const step = (name: string) => $$(".setup-pop button").find((b) => b.textContent === name)!;
  afterEach(() => vi.useRealTimers());

  test("one button opens the steps; the password is said before Set up Anvil runs", async () => {
    w.mockSetup.php = false;
    (w as any).refresh();
    await wait(80);
    expect($$("#setup button").map((b) => b.textContent)).toEqual(["Set up Anvil"]);
    $("#setup .setup-go").click();
    await wait();
    expect(calls("setup_fix")).toEqual([]);
    expect($$(".setup-pop button").map((b) => b.textContent)).toEqual(["Set up Anvil", "Install PHP"]);
    expect($(".setup-pop p").textContent).toContain("Asks for your administrator password");
    expect(document.activeElement).toBe(step("Set up Anvil"));
    w.mockSetup.trusted = false;
    step("Set up Anvil").click();
    await wait(80);
    expect($(".setup-pop")).toBeNull();
    expect(calls("setup_fix").map(([, a]) => a.step)).toEqual(["all", "trust"]);
    expect($$("#setup button").map((b) => b.textContent)).toEqual(["Install PHP"]);
    w.mockSetup.php = true;
    (w as any).refresh();
    await wait(80);
    expect($("#setup").hidden).toBe(true);
  });

  test("another program on .test or ports 80/443 is said under Set up Anvil", async () => {
    const line = "Port 80 is used by nginx (/opt/homebrew/bin/nginx). Quit it so .test addresses reach Anvil.";
    Object.assign(w.mockSetup, { resolver: false, conflicts: [line] });
    (w as any).refresh();
    await wait(80);
    $("#setup .setup-go").click();
    await wait();
    expect($$(".setup-pop .setup-conflict").map((p) => p.textContent)).toEqual([line]);
    document.body.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    Object.assign(w.mockSetup, { resolver: true, conflicts: undefined });
    (w as any).refresh();
    await wait(80);
  });

  test("several installs left: Finish setup with their count", async () => {
    Object.assign(w.mockSetup, { node: false, git: false });
    (w as any).refresh();
    await wait(80);
    expect($$("#setup button").map((b) => b.textContent)).toEqual(["Finish setup (2)"]);
    Object.assign(w.mockSetup, { node: true, git: true });
  });

  test("Install Git where Anvil can install it (git false), and nowhere else", async () => {
    w.mockSetup.git = false;
    (w as any).refresh();
    await wait(80);
    expect($$("#setup button").map((b) => b.textContent)).toEqual(["Install Git"]);
    w.mockDelay = { setup_fix: 60 };
    $("#setup button").click();
    step("Install Git").click();
    await wait(10);
    expect($("#setup button").textContent).toBe("Installing Git…");
    w.mockSetup.git = true;
    await wait(120);
    w.mockDelay = {};
    expect(calls("setup_fix").at(-1)![1]).toEqual({ step: "git" });
    expect($("#setup").hidden).toBe(true);
  });

  test("a refresh reads setup once its snapshot, which looks for new apps, is back", async () => {
    await wait(600); // past the half second a snapshot is fresh for
    w.mockDelay = { state: 40 };
    const before = w.mockCalls.length;
    (w as any).refresh();
    await wait(10);
    const asked = () => (w.mockCalls as [string][]).slice(before).map(([c]) => c);
    expect(asked()).toContain("state");
    expect(asked()).not.toContain("setup_status");
    w.mockDelay = {};
    await wait(60);
    expect(asked().indexOf("setup_status")).toBeGreaterThan(asked().indexOf("state"));
  });

  test("a step refused at once gets its button back, though the status read before it answers last", async () => {
    w.mockSetup.git = false;
    (w as any).refresh();
    await wait(80);
    // The read taken as the step starts answers after the one taken once it failed.
    w.mockDelay = { setup_status: 60 };
    w.mockFail = { setup_fix: "Install Git with the Xcode command line tools: xcode-select --install" };
    $("#setup button").click();
    step("Install Git").click();
    w.mockDelay = {};
    await wait(120);
    delete w.mockFail;
    expect($$("#setup button").map((b) => b.textContent)).toEqual(["Install Git"]);
    expect($("#error-text").textContent).toContain("xcode-select --install");
    $("#error-close").click();
    w.mockSetup.git = true;
    (w as any).refresh();
    await wait(80);
  });

  test("a window refresh while Set up Anvil runs, the certificate's own prompt too, keeps it running", async () => {
    Object.assign(w.mockSetup, { resolver: false, trusted: false });
    (w as any).refresh();
    await wait(80);
    w.mockDelay = { setup_fix: 60 };
    $("#setup button").click();
    step("Set up Anvil").click();
    const said = async () => {
      (w as any).refresh();
      await wait(15);
      const b = $("#setup button") as HTMLButtonElement;
      return [b.textContent, b.disabled];
    };
    await wait(10);
    expect(await said()).toEqual(["Setting up…", true]); // the administrator password
    await wait(60);
    expect(
      calls("setup_fix")
        .map(([, a]) => a.step)
        .slice(-2),
    ).toEqual(["all", "trust"]);
    expect(await said()).toEqual(["Setting up…", true]); // the login keychain's
    await wait(80);
    w.mockDelay = {};
    expect($("#setup").hidden).toBe(true);
  });

  test("Install Node.js when an app needs it and none is installed", async () => {
    w.mockSetup.node = false;
    (w as any).refresh();
    await wait(80);
    expect($$("#setup button").map((b) => b.textContent)).toEqual(["Install Node.js"]);
    w.mockDelay = { setup_fix: 60 };
    $("#setup button").click();
    step("Install Node.js").click();
    await wait(10);
    expect($("#setup button").textContent).toBe("Installing Node.js…");
    w.mockSetup.node = true;
    await wait(120);
    w.mockDelay = {};
    expect(calls("setup_fix").at(-1)![1]).toEqual({ step: "node" });
    expect($("#setup").hidden).toBe(true);
  });

  test("Install Command Line Tools opens Apple's installer; the row asks every 5 s until they're in, then goes", async () => {
    w.mockSetup.clt = false;
    (w as any).refresh();
    await wait(80);
    expect($$("#setup button").map((b) => b.textContent)).toEqual(["Install Command Line Tools"]);
    $("#setup button").click();
    await wait();
    expect($(".setup-pop p").textContent).toBe("Apple's command line tools, which Rust apps build with. Apple's installer asks.");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    step("Install Command Line Tools").click();
    await vi.advanceTimersByTimeAsync(10);
    expect(calls("setup_fix").at(-1)![1]).toEqual({ step: "clt" });
    expect($("#setup button").textContent).toBe("Open Installer");
    $("#setup button").click();
    await vi.advanceTimersByTimeAsync(10);
    expect($(".setup-pop p").textContent).toBe("Apple's installer is open. Once it has installed the tools, Rust apps build.");
    step("Open Installer").click(); // Apple's installer again, behind other windows
    await vi.advanceTimersByTimeAsync(10);
    expect(calls("setup_fix").at(-1)![1]).toEqual({ step: "clt" });
    const asked = calls("setup_status").length;
    await vi.advanceTimersByTimeAsync(5000);
    expect(calls("setup_status")).toHaveLength(asked + 1);
    expect($("#setup button").textContent).toBe("Open Installer");
    // A window that can't be seen skips its turns, and asks again once it can be.
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    try {
      await vi.advanceTimersByTimeAsync(20000);
      expect(calls("setup_status")).toHaveLength(asked + 1);
    } finally {
      hidden.mockRestore();
    }
    await vi.advanceTimersByTimeAsync(5000);
    expect(calls("setup_status")).toHaveLength(asked + 2);
    w.mockSetup.clt = true;
    await vi.advanceTimersByTimeAsync(5000);
    expect($("#setup").hidden).toBe(true);
    // No row, no timer.
    await vi.advanceTimersByTimeAsync(20000);
    expect(calls("setup_status")).toHaveLength(asked + 3);
    vi.useRealTimers();
  });
});

describe("sidebar menu", () => {
  test("Open Folder comes first, for every kind, and shows that app's folder in Finder", async () => {
    for (const name of ["shop", "stack"]) {
      $(`#list [data-name="${name}"]`).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
      await wait(80);
      const item = (w.mockMenu as any[])[0];
      expect(item.text).toBe("Open Folder");
      item.action();
      await wait();
      expect(calls("open").at(-1)![1]).toEqual({ site: name, target: "finder" });
    }
  });
});

describe("https", () => {
  test("the Settings tab's HTTPS switch turns it on or off with a spinner, the header lock following; none for Compose", async () => {
    await select("shop");
    const box = $("#app-https") as HTMLInputElement;
    expect(box.checked).toBe(true);
    expect(box.closest(".row")!.querySelector("dt small")!.textContent).toBe("A trusted local certificate; http:// redirects to https://");
    expect($("#site .site-meta .lock.on")).not.toBeNull();
    w.mockDelay = { set_secure: 200 };
    box.checked = false;
    box.dispatchEvent(new Event("change"));
    await wait(40);
    expect(box.disabled).toBe(true);
    expect(($(".https-cell .securing") as HTMLElement).hidden).toBe(false);
    expect($(".https-cell .securing").textContent).toBe("Turning off…");
    await wait(300);
    w.mockDelay = {};
    expect(calls("set_secure").at(-1)![1]).toEqual({ site: "shop", on: false });
    const now = $("#app-https") as HTMLInputElement;
    expect([now.checked, now.disabled]).toEqual([false, false]);
    expect(($(".https-cell .securing") as HTMLElement).hidden).toBe(true);
    // Plain HTTP: a red open lock.
    expect($("#site .site-meta .lock.off")).not.toBeNull();
    now.checked = true;
    now.dispatchEvent(new Event("change"));
    await wait(80);
    expect($("#site .site-meta .lock.on")).not.toBeNull();
    await select("stack");
    expect($("#app-https")).toBeNull();
    // Nor PHP settings: a Compose app runs no PHP of Anvil's.
    expect(($('[data-panel="settings"] .group.php-only') as HTMLElement).hidden).toBe(true);
  });

  test("Remove Link… asks in a bubble, naming the settings that go, before it removes", async () => {
    const { snap } = await import("../src/app");
    const linked = w.mockSite("blog", "laravel", { linked: true, path: "/Users/x/Code/blog", parked_in: null });
    w.mockSnap.sites.push(linked);
    snap.sites.push(structuredClone(linked));
    $("#search").dispatchEvent(new Event("input"));
    await wait();
    $(`#list [data-name="blog"]`).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait(80);
    (w.mockMenu as any[]).find((i) => i.text === "Remove Link…").action();
    await wait();
    expect(calls("remove_site")).toEqual([]);
    expect($(".pop-confirm p").textContent).toContain(
      "its settings here are deleted: PHP version, HTTPS, php.ini and extensions. Its folder stays.",
    );
    ($(".pop-confirm .primary") as HTMLElement).click();
    await wait(80);
    expect(calls("remove_site")).toEqual([["remove_site", { site: "blog" }]]);
    expect($(`#list [data-name="blog"]`)).toBeNull();
    // Later tests count remove_site from none.
    w.mockCalls.splice(0, Infinity, ...w.mockCalls.filter(([c]) => c !== "remove_site"));
  });

  test("the row shows a spinner while HTTPS is turned on or off", async () => {
    w.mockDelay = { set_secure: 200 };
    $(`#list [data-name="shop"]`).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait(80);
    const item = (w.mockMenu as any[]).find((i) => i.text === "Use HTTPS");
    expect(item.checked).toBe(true);
    item.action();
    await wait(40);
    expect($(`#list [data-name="shop"] .spin-dot`)).toBeTruthy();
    await wait(300);
    expect($(`#list [data-name="shop"] .spin-dot`)).toBeNull();
    w.mockDelay = {};
  });
});

describe("web root", () => {
  test("the Settings tab's Web root: detected as the placeholder, set inline, a refusal under it, Reset; none for proxied or Compose apps", async () => {
    await select("shop");
    const input = () => $("#app-root") as HTMLInputElement;
    const reset = () => $(".root-reset");
    const fail = () => $(".root-error");
    expect([input().value, input().placeholder, reset().hidden, fail().hidden]).toEqual(["", "public (detected)", true, true]);
    input().value = " web ";
    input().dispatchEvent(new Event("change"));
    await wait(80);
    expect(calls("set_root").at(-1)![1]).toEqual({ site: "shop", dir: "web" });
    expect([input().value, reset().hidden]).toEqual(["web", false]);
    expect($('[data-field="root"]').textContent).toBe("~/Sites/shop/web");

    input().value = "dist";
    input().dispatchEvent(new Event("change"));
    await wait(80);
    expect(fail().textContent).toBe("dist isn't a folder in /Users/x/Sites/shop");
    expect(fail().hidden).toBe(false);
    expect($("#error").hidden).toBe(true);
    expect(input().value).toBe("dist");

    reset().click();
    await wait(80);
    expect(calls("set_root").at(-1)![1]).toEqual({ site: "shop", dir: null });
    expect([input().value, reset().hidden, fail().hidden]).toEqual(["", true, true]);

    await select("vuefinder");
    expect((input().closest(".row") as HTMLElement).hidden).toBe(true);
    await select("stack");
    expect(input()).toBeNull();
  });
});

describe("tab scroll", () => {
  test("another tab starts at its top, not where the last one was scrolled to", async () => {
    await select("shop");
    $('.tabs [data-tab="settings"]').click();
    const site = $("#site");
    site.scrollTop = 300;
    expect(site.scrollTop).toBe(300); // happy-dom keeps it, so the check below means something
    $('.tabs [data-tab="settings"]').click(); // the same tab: stays
    expect(site.scrollTop).toBe(300);
    $('.tabs [data-tab="overview"]').click();
    expect(site.scrollTop).toBe(0);
  });
});

describe("app extensions", () => {
  const exts = () =>
    $$('[data-panel="settings"] .app-exts .ver-ext').map((l) => {
      const input = l.querySelector("input") as HTMLInputElement;
      return { name: l.querySelector(".ver-ext-name")?.textContent, on: input.checked, held: input.disabled, text: l.textContent };
    });
  const pick = () => $('[data-panel="settings"] .app-exts select.ext-add') as HTMLSelectElement;
  const options = () => [...pick().options].map((o) => [o.value, o.textContent, o.disabled]);
  const add = (name: string) => {
    pick().value = name;
    pick().dispatchEvent(new Event("change"));
  };
  const flip = (name: string) =>
    (
      $$('[data-panel="settings"] .app-exts .ver-ext')
        .find((l) => l.textContent?.startsWith(name))!
        .querySelector("input") as HTMLInputElement
    ).click();

  test("app_tab_extensions: the ones on as switches, the rest in Add; the version's held on; Building… and errors inline", async () => {
    w.mockSnap.php_ext = { "8.4": ["apcu"] };
    w.mockDelay = { app_ext: 100 };
    try {
      await wait(550); // refresh reads the state again only half a second after the last read
      w.refresh();
      await wait(80);
      await select("shop");
      expect($('[data-panel="settings"] .app-exts-row dt').firstChild!.textContent).toBe("Extensions");
      expect($('[data-panel="settings"] .app-exts-row').closest(".group")!.previousElementSibling!.textContent).toBe("PHP");
      expect(exts().map((e) => [e.name, e.on, e.held])).toEqual([["apcu", true, true]]);
      // Without Homebrew's ImageMagick: in Add, saying what to install, not pickable.
      expect(options()).toEqual([
        ["", "Add an extension…", false],
        ["xdebug", "xdebug", false],
        ["pcov", "pcov", false],
        ["igbinary", "igbinary", false],
        ["msgpack", "msgpack", false],
        ["mongodb", "mongodb", false],
        ["memcached", "memcached", false],
        ["imagick", "imagick — Needs ImageMagick from Homebrew: brew install imagemagick", true],
      ]);
      add("xdebug");
      await wait(10);
      expect(calls("app_ext").at(-1)![1]).toEqual({ site: "shop", name: "xdebug", on: true });
      expect(exts()[0]).toMatchObject({ text: "xdebugBuilding…", held: true });
      await wait(150);
      expect(exts()[0]).toMatchObject({ on: true, held: false, text: "xdebug" });
      expect(w.mockSnap.sites.find((s: any) => s.name === "shop").ext).toEqual(["xdebug"]);

      delete w.mockDelay.app_ext;
      w.mockExtError = "Building pcov failed — it needs the Xcode Command Line Tools: xcode-select --install";
      add("pcov");
      await wait(80);
      const error = $('[data-panel="settings"] .app-ext-error');
      expect(error.textContent).toContain("xcode-select --install");
      expect([...error.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["Install command line tools"]);
      // The failed one stays where it was picked, off, to try again.
      expect(exts().map((e) => [e.name, e.on])).toEqual([
        ["xdebug", true],
        ["pcov", false],
        ["apcu", true],
      ]);
      expect($$('[role="alert"]:not([hidden]), .toast:not([hidden])').length).toBe(0);
      delete w.mockExtError;

      flip("xdebug");
      await wait(80);
      expect(calls("app_ext").at(-1)![1]).toEqual({ site: "shop", name: "xdebug", on: false });
      expect($('[data-panel="settings"] .app-ext-error')).toBeNull();

      // No PHP of Anvil's: no line.
      await select("vuefinder");
      expect($('[data-panel="settings"] .app-exts-row')).toBeNull();
    } finally {
      w.mockSnap.php_ext = {};
      w.mockDelay = {};
      delete w.mockExtError;
    }
  });

  test("app_ext_not_built: one on without a build for the app's PHP shows off, Not built; on builds it", async () => {
    const shop = w.mockSnap.sites.find((s: any) => s.name === "shop");
    w.mockSnap.php_ext = { "8.4": ["apcu"] };
    w.mockSnap.php_ext_built = { "8.4": [] };
    shop.ext = ["xdebug"];
    try {
      await wait(550);
      w.refresh();
      await wait(80);
      await select("shop");
      const xdebug = exts().find((e) => e.name === "xdebug");
      const apcu = exts().find((e) => e.name === "apcu");
      expect(xdebug).toMatchObject({ on: false, held: false, text: "xdebugNot built" });
      expect(apcu).toMatchObject({ on: false, held: true, text: "apcuNot built" });
      flip("xdebug");
      await wait(10);
      expect(calls("app_ext").at(-1)![1]).toEqual({ site: "shop", name: "xdebug", on: true });
    } finally {
      w.mockSnap.php_ext = {};
      w.mockSnap.php_ext_built = {};
      shop.ext = [];
    }
  });
});

describe("sidebar", () => {
  test("an app's dot: green while anything of it runs, amber while starting, red after a crash", async () => {
    w.mockSnap.app_states = { shop: "running", vuefinder: "starting", notes: "crashed" };
    await wait(550); // refresh reads the state again only half a second after the last read
    w.refresh();
    await wait(80);
    const badge = (name: string) => $(`#list [data-name="${name}"] .run-badge`);
    expect(badge("shop").className).toBe("run-badge on");
    expect(badge("vuefinder").className).toBe("run-badge warm");
    expect([badge("notes").className, badge("notes").title]).toEqual(["run-badge bad", "A process crashed"]);
    w.mockSnap.app_states = {};
    await wait(550);
    w.refresh();
    await wait(80);
    expect(badge("shop")).toBeNull();
  });

  test("a tile shows its kind's glyph, no letter, until the app's own icon replaces it", async () => {
    const tile = (name: string) => $(`#list [data-name="${name}"] .mark`);
    // The mock's `icon` answers null: the glyph stays.
    for (const name of ["shop", "notes", "vuefinder", "stack"]) {
      expect(tile(name).querySelector("svg")).toBeTruthy();
      expect(tile(name).textContent).toBe("");
    }
    // Each kind its own glyph: Laravel, a folder, Vite and Compose all differ.
    const drawn = ["shop", "notes", "vuefinder", "stack"].map((n) => tile(n).querySelector("svg")!.innerHTML);
    expect(new Set(drawn).size).toBe(4);
    // The header's big tile too.
    await select("vuefinder");
    expect($("#site .site-title .mark svg")).toBeTruthy();
    expect($("#site .site-title .mark").textContent).toBe("");
    // A kind without a glyph of its own gets the generic box; PHP frameworks share PHP's.
    const { kindGlyph } = await import("../src/icons");
    expect(kindGlyph("go").innerHTML).toBe(kindGlyph("something-new").innerHTML);
    expect(kindGlyph("symfony").innerHTML).toBe(kindGlyph("php").innerHTML);
    expect(kindGlyph("php").getAttribute("stroke")).toBe("currentColor");
    // An icon found replaces the glyph.
    const { icons } = await import("../src/app");
    icons.set("shop", "data:image/png;base64,iVBORw0KGgo=");
    await wait(550); // refresh reads the state again only half a second after the last read
    w.refresh();
    await wait(80);
    expect(tile("shop").querySelector("img")).toBeTruthy();
    expect(tile("shop").querySelector("svg")).toBeNull();
    icons.set("shop", null);
  });

  test("while an app starts only the dots are asked for and redrawn, until it answers", async () => {
    w.mockSnap.app_states = { vuefinder: "starting" };
    await wait(550);
    w.refresh();
    await wait(80);
    const { checkStarting } = await import("../src/app");
    const badge = (name: string) => $(`#list [data-name="${name}"] .run-badge`);
    const shopRow = $('#list [data-name="shop"]');
    const states = calls("state").length;
    w.mockSnap.app_states = { vuefinder: "running", shop: "crashed" };
    await checkStarting();
    expect(calls("run_states").length).toBeGreaterThan(0);
    expect(calls("state").length).toBe(states);
    expect(badge("vuefinder").className).toBe("run-badge on");
    expect([badge("shop").className, badge("shop").title]).toEqual(["run-badge bad", "A process crashed"]);
    // The rows themselves stay: nothing else of the list is drawn again.
    expect($('#list [data-name="shop"]')).toBe(shopRow);
    // Nothing starts any more: no more asking.
    const asked = calls("run_states").length;
    await checkStarting();
    expect(calls("run_states").length).toBe(asked);
    w.mockSnap.app_states = {};
    await wait(550);
    w.refresh();
    await wait(80);
  });
});

describe("overview", () => {
  test("uptime formats", async () => {
    const { uptime } = await import("../src/processes");
    expect([uptime(59), uptime(3600 + 61), uptime(600)]).toEqual(["0:59", "1:01:01", "10:00"]);
  });

  test("a Windows program that couldn't start says why, not a 10-digit code", async () => {
    const { exitWord } = await import("../src/processes");
    // 0xC0000135 and 0xC0000139 as Rust's i32 exit code.
    expect([exitWord(-1073741515), exitWord(-1073741511), exitWord(1), exitWord(null)]).toEqual([
      "a DLL is missing",
      "a DLL is too old",
      "exited 1",
      "ended by a signal",
    ]);
  });

  test("a Dev card with a row per process, its header opens Dev; no command lists", async () => {
    await select("vuefinder");
    const card = $(".run-card");
    expect(card.querySelector(".run-card-title")!.textContent).toBe("Dev · 3 processes");
    expect($$(".run-card .proc .dot").map((d) => d.className)).toEqual(["dot ", "dot on", "dot "]);
    // docs:dev runs with no start time known: "running", not "stopped" beside a green dot.
    expect($$(".run-card .proc-end").map((e) => e.textContent)).toEqual(["stopped", "running", "stopped"]);
    expect($$("#site .res-sub").map((h) => h.textContent)).not.toContain("Commands");
    expect($('#site .facts [data-field="path"]').textContent).toBe("~/Sites/vuefinder");
    (card.querySelector(".run-card-head") as HTMLElement).click();
    await wait(80);
    expect($('.tabs [data-tab="dev"]').getAttribute("aria-selected")).toBe("true");
    $('.tabs [data-tab="overview"]').click();
  });

  test("dev card lists processes: uptime ticks, a crash says how it ended, with Restart", async () => {
    await select("shop");
    const procs = $$(".run-card .proc");
    expect(procs).toHaveLength(3);
    expect($(".run-card .run-card-count").textContent).toBe("1 running · 1 crashed");
    const [queue, logs, vite] = procs;
    expect(queue.querySelector(".cmd")!.textContent).toBe("php artisan queue:listen --tries=1");
    expect(queue.querySelector("[data-started]")!.textContent).toMatch(/^2:1\d:\d\d$/);
    expect(logs.classList.contains("crashed")).toBe(true);
    expect(logs.textContent).toContain("exited 1");
    expect(vite.querySelector("[data-started]")).toBeNull();
    const restart = logs.querySelector("button")!;
    expect(restart.textContent).toBe("Restart");
    restart.click();
    await wait(80);
    expect(calls("process_run").at(-1)![1]).toMatchObject({ site: "shop", name: "logs", action: "restart" });
    expect($('.tabs [data-tab="overview"]').getAttribute("aria-selected")).toBe("true");
  });

  test("one ticker: only on the Overview, one across app switches", async () => {
    await select("notes");
    // The uptime intervals really alive, by handle: a stray second one would count.
    const live = new Set<number>();
    const [set, clear] = [window.setInterval, window.clearInterval];
    w.setInterval = (fn: any, ms?: number, ...a: any[]) => {
      const h = set(fn, ms, ...a);
      if (fn?.name === "tickUptime") live.add(h);
      return h;
    };
    w.clearInterval = (h?: number) => {
      live.delete(h!);
      clear(h);
    };
    try {
      for (const n of ["vuefinder", "shop", "notes", "stack", "shop"]) await select(n);
      // Drawn again and ticked while it runs: still the one.
      await select("shop");
      await wait(1100);
      expect(live.size).toBe(1);
      $('.tabs [data-tab="dev"]').click();
      await wait();
      expect(live.size).toBe(0);
      $('.tabs [data-tab="overview"]').click();
      await wait();
      expect(live.size).toBe(1);
      await select("notes");
      expect(live.size).toBe(0);
    } finally {
      [w.setInterval, w.clearInterval] = [set, clear];
    }
  });

  test("a hidden Database row draws no edge above the first shown row", async () => {
    const style = document.createElement("style");
    style.textContent = readFileSync(resolve(import.meta.dirname, "../style.css"), "utf8");
    document.head.append(style);
    try {
      await select("shop");
      const rows = $$('#site [data-panel="overview"] .group > .row:not([hidden])');
      expect($('#site [data-panel="overview"] .db-row').hidden).toBe(true);
      expect(rows[0].classList.contains("mail-row")).toBe(true);
      expect(getComputedStyle(rows[0]).borderTopStyle).not.toBe("solid");
    } finally {
      style.remove();
    }
  });

  test("long names truncate", async () => {
    const shop = structuredClone(w.mockOv.shop);
    w.mockOv.shop.rows[1].command = "x".repeat(200);
    try {
      await select("notes");
      await select("shop");
      const cmd = $(".run-card .proc .cmd");
      expect(cmd.textContent).toHaveLength(200);
      // The page has no stylesheet here: the rule is read from style.css.
      const css = readFileSync(resolve(import.meta.dirname, "../style.css"), "utf8");
      expect(css).toMatch(/\.run-card \.cmd,[^{]*\{[^}]*text-overflow: ellipsis/);
      const card = $(".run-card");
      expect(card.scrollWidth).toBeLessThanOrEqual(card.clientWidth);
    } finally {
      w.mockOv.shop = shop;
    }
  });

  test("the header says what runs and opens Dev; Dev's Start leaves out what Dev start does", async () => {
    await select("vuefinder");
    expect($("#site [data-all]")).toBeNull();
    // Configure in the bar; Start or Stop in All's row, ▶ or ■ in each process's; Run
    // lives with the commands.
    expect($$(".dev-bar button").map((b) => b.className)).toEqual(["dev-configure"]);
    expect($('.dev-item[data-key="all"] .dev-all').className).toBe("dev-all dev-stop dev-act");
    expect($$(".dev-item .dev-proc").length).toBe(w.mockOv.vuefinder.rows.length);
    expect($(".dev-list .dev-cmds .dev-cmds-head .dev-run")).not.toBeNull();
    const ov = w.mockOv.vuefinder;
    const before = structuredClone(ov.rows);
    for (const r of ov.rows) r.running = false;
    await select("shop");
    await select("vuefinder");
    expect($(".dev-list .dev-all").textContent).toBe("Start");
    expect($(".dev-list .dev-all").className).toBe("dev-all dev-start dev-act");
    for (const r of ov.rows) r.running = r.id !== "docs-site";
    ov.rows.find((r) => r.id === "docs-site").manual = true;
    await select("shop");
    await select("vuefinder");
    expect($(".dev-list .dev-all").textContent).toBe("Stop");
    expect($("#site .state-text").textContent).toBe("2 running");
    ($("#site .state-link") as HTMLElement).click();
    await wait(80);
    expect($('.tabs [data-tab="dev"]').getAttribute("aria-selected")).toBe("true");
    // Stop: "Stopping…" with a spinner while it works, then Dev stop for everything.
    const n = calls("process_run").length;
    w.mockDelay = { process_run: 60 };
    ($(".dev-list .dev-all") as HTMLElement).click();
    await wait(10);
    expect($(".dev-list .dev-all").textContent).toBe("Stopping…");
    expect($(".dev-list .dev-all .spin-dot")).not.toBeNull();
    await wait(120);
    w.mockDelay = {};
    expect(calls("process_run").slice(n)[0][1]).toEqual({ site: "vuefinder", name: null, action: "stop" });
    expect($(".dev-list .dev-all").textContent).toBe("Stop");
    ov.rows = before;
    $('.tabs [data-tab="overview"]').click();
    await select("shop");
  });
});

describe("dev", () => {
  const devTab = () => $('.tabs [data-tab="dev"]');
  const chosen = () => $(".dev-item[aria-selected=true]")?.dataset.key;
  const item = (key: string) => $(`.dev-item[data-key="${key}"]`);
  const lines = () => $$(".dev-out .dev-line").map((l) => l.textContent);

  test("the list: All, each process in its color, then the runs with how they ended", async () => {
    w.mockLogs = { app: "server up\n", "proc:docs-site": "" };
    await select("vuefinder");
    devTab().click();
    await wait(80);
    expect(devTab().textContent).toBe("Dev");
    expect($('[data-panel="dev"]').hidden).toBe(false);
    expect(chosen()).toBe("all");
    expect($$(".dev-item").map((i) => i.dataset.key)).toEqual([
      "all",
      "app",
      "proc:docs-dev",
      "proc:docs-site",
      "once:test",
      "once:preview",
      "once:format",
    ]);
    const named = (key: string) => item(key).querySelector(".dev-name")!.className;
    expect([named("all"), named("app"), named("proc:docs-dev"), named("proc:docs-site")]).toEqual([
      "dev-name",
      "dev-name pc0",
      "dev-name pc1",
      "dev-name pc2",
    ]);
    // The runs sit in a box of their own below the processes.
    expect($$(".dev-list > .dev-card").length).toBe(2);
    expect($(".dev-cmds").contains(item("once:test"))).toBe(true);
    // A run's status sits in the dot column: a spinner, then a check or a cross (the code in its tooltip).
    expect(item("once:test").querySelector(".dev-status .spin-dot")).not.toBeNull();
    expect(item("once:preview").firstElementChild!.className).toBe("dev-status ok");
    expect(item("once:preview").querySelector(".dev-status svg")).not.toBeNull();
    const bad = item("once:format").firstElementChild as HTMLElement;
    expect([bad.className, bad.title]).toEqual(["dev-status bad", "exited 1"]);
    expect(item("app").firstElementChild!.className).toContain("dot");
  });

  test("All merges the processes' lines, each tagged with its name in its color", async () => {
    await wait(600);
    expect(lines()).toContain("dev       │ server up");
    expect(lines().some((l) => l!.startsWith("docs:dev  │ ✓ built in"))).toBe(true);
    const tag = (name: string) => $$(".dev-out .dev-tag").find((t) => t.textContent!.startsWith(`${name} `))!.className;
    expect(tag("dev")).toBe("dev-tag pc0");
    expect(tag("docs:dev")).toBe("dev-tag pc1");
  });

  test("one process: colored output, new output appended without redrawing, \\r redraws the last line", async () => {
    w.mockLogs["proc:docs-dev"] = "\x1b[32mready\x1b[39m in 412 ms\n12%\r50%";
    item("proc:docs-dev").click();
    await wait(600);
    expect(chosen()).toBe("proc:docs-dev");
    expect($(".dev-head .console-title").textContent).toBe("docs:dev");
    expect($(".dev-head .dev-cmd").textContent).toBe("npm run docs:dev");
    expect($(".dev-out span.ansi2").textContent).toBe("ready");
    expect(lines()).toEqual(["ready in 412 ms", "50%"]);
    const first = $(".dev-out .dev-line");
    w.mockLogs["proc:docs-dev"] += "\r100%\nwatching for changes\n";
    await wait(600);
    expect(lines()).toEqual(["ready in 412 ms", "100%", "watching for changes"]);
    expect($(".dev-out .dev-line")).toBe(first);
    expect($(".dev-empty").hidden).toBe(true);
  });

  test("Restart in the pane restarts that process", async () => {
    const before = calls("process_run").length;
    ($('.dev-head [aria-label="Restart docs:dev"]') as HTMLElement).click();
    await wait();
    expect(
      calls("process_run")
        .slice(before)
        .map(([, a]) => a),
    ).toEqual([{ site: "vuefinder", name: "docs-dev", action: "restart" }]);
  });

  test("a right-click offers Stop, Restart, Open in Browser, Edit Address and Clear; Clear empties it", async () => {
    item("proc:docs-dev").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait();
    const menu = w.mockMenu as any[];
    expect(menu.map((i) => i.text ?? i.item)).toEqual(["Stop", "Restart", "Open in Browser", "Edit Address…", "Separator", "Clear"]);
    menu.find((i) => i.text === "Clear").action();
    await wait();
    expect(calls("log_clear").at(-1)![1]).toEqual({ site: "vuefinder", source: "proc:docs-dev" });
    expect(lines()).toEqual([]);
  });

  test("Edit Address… is the prompt sheet: the label, what it opens, Save", async () => {
    item("proc:docs-dev").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait();
    (w.mockMenu as any[]).find((i) => i.text === "Edit Address…").action();
    await wait();
    expect(($("#ask") as HTMLDialogElement).open).toBe(true);
    expect([$("#ask-label").textContent, $("#ask-name").textContent, $("#ask-ok").textContent]).toEqual([
      "Address of docs:dev",
      "Label",
      "Save",
    ]);
    const input = $("#ask-input") as HTMLInputElement;
    input.value = "manual";
    input.dispatchEvent(new Event("input"));
    expect($("#ask-hint").textContent).toMatch(/^Opens vuefinder--manual\./);
    $("#ask-form").dispatchEvent(new Event("submit"));
    await wait(80);
    expect(calls("set_process").at(-1)![1]).toEqual({ site: "vuefinder", id: "docs-dev", host: "manual" });
    expect(($("#ask") as HTMLDialogElement).open).toBe(false);
    // Empty: back to the automatic label, as the sheet says.
    item("proc:docs-dev").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait();
    (w.mockMenu as any[]).find((i) => i.text === "Edit Address…").action();
    await wait();
    expect($("#ask-hint").textContent).toBe("Empty: back to the automatic label");
    $("#ask-form").dispatchEvent(new Event("submit"));
    await wait(80);
    expect(calls("set_process").at(-1)![1]).toEqual({ site: "vuefinder", id: "docs-dev", resetHost: true });
    expect(($("#ask") as HTMLDialogElement).open).toBe(false);
  });

  test("↓ moves the selection; a stopped process says Not running, with a small ▶", async () => {
    $(".dev-list").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    await wait(600);
    expect(chosen()).toBe("proc:docs-site");
    expect($(".dev-empty").hidden).toBe(false);
    expect($(".dev-empty").textContent).toContain("Not running");
    const before = calls("process_run").length;
    ($('.dev-empty [aria-label="Start docs:site"]') as HTMLElement).click();
    await wait();
    expect(calls("process_run").slice(before)[0][1]).toEqual({ site: "vuefinder", name: "docs-site", action: "start" });
  });

  test("a start says how many characters the output pane fits (COLUMNS, LINES)", async () => {
    const out = $(".dev-out");
    Object.defineProperty(out, "clientWidth", { value: 660, configurable: true });
    Object.defineProperty(out, "clientHeight", { value: 480, configurable: true });
    const rect = HTMLElement.prototype.getBoundingClientRect;
    HTMLElement.prototype.getBoundingClientRect = function () {
      return { ...rect.call(this), width: 132, height: 16 }; // 20 chars of 6.6 px, 16 px lines
    };
    try {
      const before = calls("process_run").length;
      ($('.dev-empty [aria-label="Start docs:site"]') as HTMLElement).click();
      await wait();
      expect(calls("process_run").slice(before)[0][1]).toEqual({
        site: "vuefinder",
        name: "docs-site",
        action: "start",
        columns: 100,
        lines: 30,
      });
    } finally {
      HTMLElement.prototype.getBoundingClientRect = rect;
      delete (out as any).clientWidth;
      delete (out as any).clientHeight;
    }
  });

  test("Run ▾ lists the one-off scripts only, and runs one after a confirm", async () => {
    $(".dev-cmds .dev-run").click();
    const names = $$(".dev-run-menu .dev-run-name").map((n) => n.textContent);
    // Each source titled, even alone, in its color: package.json Node's green.
    const groups = $$(".dev-run-menu .dev-run-group");
    expect(groups.map((g) => g.textContent)).toEqual([...new Set(w.mockOv.vuefinder.commands.map((c) => c.source))]);
    expect(groups.find((g) => g.textContent === "package.json")?.classList.contains("pc4")).toBe(true);
    expect(names).toEqual(w.mockOv.vuefinder.commands.map((c) => c.name));
    expect(names).not.toContain("docs:dev");
    const build = $$(".dev-run-item").find((b) => b.querySelector(".dev-run-name")!.textContent === "build")!;
    // The script is the tooltip: the menu stays a short list of names.
    expect(build.title).toBe("vite build");
    expect(build.textContent).toBe("build");
    build.click();
    await wait();
    expect(calls("command_run")).toHaveLength(0);
    const pop = $(".pop-confirm");
    expect(pop.textContent).toContain("Run npm run build?");
    (pop.querySelector(".primary") as HTMLElement).click();
    await wait(80);
    expect(calls("command_run").map(([, a]) => a)).toEqual([{ site: "vuefinder", id: "build" }]);
    expect(chosen()).toBe("once:build");
    expect($(".dev-head .dev-cmd").textContent).toBe("npm run build");
  });

  test("a run's × dismisses it", async () => {
    (item("once:preview").querySelector(".dev-dismiss") as HTMLElement).click();
    await wait(80);
    expect(calls("once_stop").at(-1)![1]).toEqual({ site: "vuefinder", id: "preview" });
    expect(item("once:preview")).toBeNull();
  });

  test("Configure: changes wait for Done; Cancel drops them and closes", async () => {
    const open = async () => {
      $(".dev-bar .dev-configure").click();
      await wait();
    };
    const names = () => $$(".dev-conf-table .dev-conf-name").map((n) => n.textContent);
    const box = (aria: string) => $(`.dev-conf [aria-label="${aria}"]`) as HTMLInputElement;
    const foot = (t: string) => $$(".dev-conf-foot button").find((b) => b.textContent === t)! as HTMLButtonElement;
    const type = (aria: string, v: string) => {
      box(aria).value = v;
      box(aria).dispatchEvent(new Event("input"));
    };
    const saved = () => calls("set_process").length + calls("process_add").length;

    await open();
    expect($(".dev-main").hidden).toBe(true);
    // Table | JSON at the right end of the toolbar, where Start or Stop was.
    expect($(".dev-bar").lastElementChild!.classList.contains("dev-conf-mode")).toBe(true);
    expect(names()).toEqual(["dev", "docs:dev", "docs:site"]);
    expect(box("dev in Dev start").disabled).toBe(true);
    expect($('.dev-conf [aria-label="Remove dev"]')).toBeNull();

    // Edits, a switch and a new process: nothing is saved until Done.
    const before = saved();
    type("Command for docs:dev", "npm run docs:dev -- --open");
    box("docs:site in Dev start").click();
    foot("+ Add process").click();
    type("Name of the new process", "worker");
    type("Command of the new process", "node worker.js");
    box("Command of the new process").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    await wait();
    expect(names()).toEqual(["dev", "docs:dev", "docs:site", "worker"]);
    expect(saved()).toBe(before);
    foot("Done").click();
    await wait();
    expect(
      calls("set_process")
        .slice(-2)
        .map((c) => c[1]),
    ).toEqual([
      { site: "vuefinder", id: "docs-dev", command: "npm run docs:dev -- --open" },
      { site: "vuefinder", id: "docs-site", manual: true },
    ]);
    expect(calls("process_add").at(-1)![1]).toEqual({ site: "vuefinder", name: "worker", command: "node worker.js" });
    expect($(".dev-conf").hidden).toBe(true);

    // Cancel drops the changes and closes Configure.
    await open();
    const after = saved();
    type("Command for docs:site", "something else");
    foot("Cancel").click();
    await wait();
    expect($(".dev-conf").hidden).toBe(true);
    expect(saved()).toBe(after);

    // Closing from the toolbar with changes asks first.
    await open();
    type("Command for docs:site", "something else");
    $(".dev-bar .dev-configure").click();
    expect($(".dev-conf").hidden).toBe(false);
    ($(".pop-confirm .primary") as HTMLElement).click();
    await wait();
    expect($(".dev-conf").hidden).toBe(true);
    expect(saved()).toBe(after);

    // An empty command is refused inline, not in a toast, and Configure stays open.
    await open();
    type("Command for docs:site", " ");
    foot("Done").click();
    await wait();
    expect($(".dev-conf-error").textContent).toBe("docs:site: a command is needed");
    expect($(".toast")).toBeNull();
    expect(saved()).toBe(after);

    const reset = foot("Reset to detected");
    reset.click();
    expect(calls("processes_reset")).toHaveLength(0);
    ($(".pop-confirm .primary") as HTMLElement).click();
    await wait();
    expect(calls("processes_reset")).toHaveLength(1);
    expect(names()).toEqual(["dev", "docs:dev", "docs:site"]);

    // JSON: the same processes in an editor, the same Cancel and Done.
    ($('.dev-conf-mode [data-id="json"]') as HTMLElement).click();
    await wait(400);
    expect($(".dev-conf-table")).toBeNull();
    const editor = $(".dev-json-editor .cm-content");
    expect(editor).toBeTruthy();
    expect(JSON.parse(editor.textContent!.replace(/\s+/g, " ")).map((x) => x.name)).toEqual(["dev", "docs:dev", "docs:site"]);
    expect($$(".dev-json .dev-conf-foot button").map((b) => b.textContent)).toEqual(["Format", "Cancel", "Done"]);
    foot("Cancel").click();
    await wait();
    expect($(".dev-main").hidden).toBe(false);
    expect($(".dev-conf").hidden).toBe(true);
  });

  test("keys act with the focus in the list or output, never in a field nor with ⌘", async () => {
    const key = (at: HTMLElement, k: string, o = {}) => at.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, ...o }));
    const runs = (from: number) =>
      calls("process_run")
        .slice(from)
        .map(([, a]) => [a.name, a.action]);
    const list = $(".dev-list");
    const out = $(".dev-out");
    // The line, and when the pane is too narrow for it Keys, which opens them as a card.
    expect($(".dev-keys .dev-keys-full").textContent).toBe("↑↓ select · s start · x stop · r restart · q stop all · c clear");
    const card = $(".dev-keys-card") as HTMLElement;
    expect(card.hidden).toBe(true);
    ($(".dev-keys-short") as HTMLElement).click();
    expect(card.hidden).toBe(false);
    expect($$(".dev-keys-card kbd").map((k) => k.textContent)).toEqual(["↑↓", "s", "x", "r", "q", "c"]);
    document.body.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    expect(card.hidden).toBe(true);
    expect(out.tabIndex).toBe(0);
    $('.tabs [data-tab="overview"]').click();
    devTab().click();
    await wait(80);
    expect(document.activeElement).toBe(list);

    item("app").click();
    await wait(80);
    key(list, "j");
    await wait(80);
    expect(chosen()).toBe("proc:docs-dev");
    key(out, "k");
    await wait(80);
    expect(chosen()).toBe("app");
    key(list, "ArrowDown");
    await wait(80);
    expect(chosen()).toBe("proc:docs-dev");

    // A modifier, a field (in the pane or elsewhere): not the pane's keys.
    let before = calls("process_run").length;
    key(list, "j", { metaKey: true });
    key(list, "x", { ctrlKey: true });
    const field = document.createElement("input");
    $(".dev-head").append(field);
    key(field, "x");
    key(field, "j");
    field.remove();
    key($("#search") ?? document.body, "x");
    await wait(80);
    expect(chosen()).toBe("proc:docs-dev");
    expect(runs(before)).toEqual([]);

    // docs:dev runs: x stops, s does nothing, r restarts; c clears its output.
    key(out, "s");
    key(out, "x");
    key(list, "r");
    await wait(80);
    expect(runs(before)).toEqual([
      ["docs-dev", "stop"],
      ["docs-dev", "restart"],
    ]);
    key(list, "c");
    await wait();
    expect(calls("log_clear").at(-1)![1]).toEqual({ site: "vuefinder", source: "proc:docs-dev" });

    // docs:site is stopped: s starts it.
    key(list, "j");
    await wait(80);
    before = calls("process_run").length;
    key(list, "x");
    key(list, "s");
    await wait(80);
    expect(runs(before)).toEqual([["docs-site", "start"]]);

    // All: r restarts what runs, q is the header's Stop.
    item("all").click();
    await wait(80);
    before = calls("process_run").length;
    key(list, "r");
    key(list, "q");
    await wait(80);
    expect(runs(before)).toEqual([
      ["docs-dev", "restart"],
      [null, "stop"],
    ]);
  });

  test("a crashed process has a red dot; a folder has no Dev tab", async () => {
    w.mockOv.shop.rows[1].starting = true;
    await select("shop");
    expect(item("proc:logs").querySelector(".dot.bad")).not.toBeNull();
    // Starting is amber, as in the sidebar; All is red while one has crashed, also then.
    expect(item("proc:queue").querySelector(".dot.amber")).not.toBeNull();
    expect(item("all").querySelector(".dot.bad")).not.toBeNull();
    w.mockOv.shop.rows[1].starting = false;
    // A crash says how it ended; its ✕ dismisses, the ■ only stops.
    item("proc:logs").click();
    await wait(80);
    expect($(".dev-head .dev-exit.bad").textContent).toBe("exited 1");
    const dismiss = $$(".dev-head button").find((b) => b.getAttribute("aria-label") === "Dismiss logs")!;
    expect(dismiss.querySelector("path")!.getAttribute("d")).toBe("M4.5 4.5l7 7M11.5 4.5l-7 7");
    item("all").click();
    await wait(40);
    await select("notes");
    expect(devTab().hidden).toBe(true);
    expect($('.tabs [data-tab="overview"]').getAttribute("aria-selected")).toBe("true");
    w.mockLogs = null;
  });

  test("All's heading counts the crashed processes beside the running ones", async () => {
    await select("shop");
    devTab().click();
    await wait(80);
    expect(chosen()).toBe("all");
    expect($(".dev-head .dev-cmd").textContent).toBe("1 of 3 running");
    expect($(".dev-head .dev-exit.bad").textContent).toBe("1 crashed");
    item("proc:queue").click();
    await wait(80);
    expect($(".dev-head .dev-exit")).toBeNull();
    item("all").click();
    await wait(80);
  });
});

describe("containers", () => {
  const tabBtn = () => $('.tabs [data-tab="containers"]');
  const item = (key: string) => $(`.containers .dev-item[data-key="${key}"]`);
  const lines = () => $$('[data-panel="containers"] .dev-line').map((l) => l.textContent);
  const keyDown = (key: string) => $(".containers .dev-list").dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
  let saved: any;

  test("the Overview has a Containers card with a row each, whose header opens the tab", async () => {
    saved = structuredClone(w.mockOv.stack);
    await select("stack");
    const card = $(".run-card");
    const line = card.querySelector(".run-card-head") as HTMLElement;
    expect(card.querySelector(".run-card-title")!.textContent).toBe("Containers · 4");
    expect(card.querySelector(".run-card-count")!.textContent).toBe("3 running · 1 crashed");
    // The header counts the exited worker as crashed: red, never green.
    expect($("#site .state-text").textContent).toBe("3 running · 1 crashed");
    expect($("#site .run-box .dot").className).toBe("dot bad");
    expect($$(".run-card .proc .dot").map((d) => d.className)).toEqual(["dot on", "dot on", "dot amber", "dot bad"]);
    expect($$(".run-card .proc.crashed").map((p) => p.querySelector(".proc-name")!.textContent)).toEqual(["worker"]);
    expect($$(".run-card [data-started], .run-card .proc button")).toHaveLength(0);
    expect($('.tabs [data-tab="dev"]').hidden).toBe(true);
    expect(tabBtn().hidden).toBe(false);
    line.click();
    await wait(80);
    expect(tabBtn().getAttribute("aria-selected")).toBe("true");
  });

  test("the list: All, then each service with its state, port and health", async () => {
    expect($$(".containers .dev-item").map((i) => i.dataset.key)).toEqual(["all", "web", "db", "cache", "worker"]);
    const dot = (k: string) => item(k).firstElementChild!.className;
    expect([dot("web"), dot("db"), dot("cache"), dot("worker")]).toEqual(["dot on", "dot on", "dot amber", "dot bad"]);
    // All: a crash wins over the running ones, as in Dev and the sidebar.
    expect(dot("all")).toBe("dot bad");
    expect($('[data-panel="containers"] .dev-head .dev-exit.bad').textContent).toBe("1 crashed");
    expect(item("db").querySelector(".dev-exit")!.textContent).toBe(":5432 · healthy");
    expect(item("worker").querySelector(".dev-exit")!.textContent).toBe("exited 1");
    // Start, as in Dev: something is down. No Run nor Configure.
    expect($$(".containers .dev-bar button").map((b) => b.className)).toEqual(["dev-all dev-start"]);
  });

  test("All merges the logs by time, each line tagged with its service in its color", async () => {
    await wait(50);
    const l = lines();
    expect(l[0]).toBe("db     │ PostgreSQL init process complete; ready for start up.");
    expect(l[1]).toBe("web    │ /docker-entrypoint.sh: Configuration complete; ready for start up");
    expect(l.at(-1)).toBe('web    │ 172.18.0.1 - - [17/Oct/2026:10:00:12 +0000] "GET /favicon.ico HTTP/1.1" 404 153');
    const tag = $$('[data-panel="containers"] .dev-tag').find((t) => t.textContent!.startsWith("db "))!;
    expect(tag.className).toBe("dev-tag pc1");
    // Then only what came after the last line read.
    const n = calls("container_log_read").length;
    await wait(1100);
    const next = calls("container_log_read")
      .slice(n)
      .find(([, a]) => a.service === "web")![1];
    expect(next.after).toBe(w.mockContainerLogs.web.length);
    expect(lines()).toHaveLength(l.length);
  });

  test("one container: its log, colored; keys start, stop, restart and clear", async () => {
    item("worker").click();
    await wait(50);
    expect(lines()).toEqual(["Starting queue worker", "Error: connect ECONNREFUSED 172.18.0.3:6379", "exited with code 1"]);
    expect($('[data-panel="containers"] .dev-out span.ansi1').textContent).toBe("Error:");
    expect($('[data-panel="containers"] .dev-head .dev-cmd').textContent).toBe("exited 1");
    const n = calls("container_run").length;
    keyDown("x"); // already stopped: nothing
    keyDown("s");
    await wait(50);
    keyDown("r");
    keyDown("x"); // still restarting: nothing
    await wait(50);
    keyDown("x");
    await wait(50);
    expect(
      calls("container_run")
        .slice(n)
        .map(([, a]) => [a.service, a.action]),
    ).toEqual([
      ["worker", "start"],
      ["worker", "restart"],
      ["worker", "stop"],
    ]);
    keyDown("c");
    expect(lines()).toEqual([]);
    keyDown("ArrowUp");
    await wait(50);
    expect($(".containers .dev-item[aria-selected=true]").dataset.key).toBe("cache");
  });

  test("a right-click offers Stop, Restart and Open in Browser on its port", async () => {
    item("web").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait();
    const menu = w.mockMenu as any[];
    expect(menu.map((i) => i.text ?? i.item)).toEqual(["Stop", "Restart", "Separator", "Open in Browser"]);
    menu.at(-1).action();
    await wait();
    expect(calls("open_url").at(-1)![1]).toEqual({ url: "http://localhost:8080" });
  });

  test("Start and Stop in the toolbar run compose for the project, never down; q stops all", async () => {
    const n = calls("containers_run").length;
    w.mockDelay = { containers_run: 60 };
    $(".containers .dev-bar .dev-all").click();
    await wait(10);
    expect($(".containers .dev-bar .dev-all").textContent).toBe("Starting…");
    expect($(".containers .dev-bar .spin-dot")).not.toBeNull();
    await wait(120);
    w.mockDelay = {};
    expect($(".containers .dev-bar .dev-all").textContent).toBe("Stop");
    keyDown("q");
    await wait(50);
    expect(
      calls("containers_run")
        .slice(n)
        .map(([, a]) => a.action),
    ).toEqual(["start", "stop"]);
    expect(JSON.stringify(w.mockCalls)).not.toMatch(/"down"|"rm"/);
  });

  test("leaving the tab ends Anvil's log streams; back, they read from the start", async () => {
    const n = calls("container_logs_stop").length;
    $('.tabs [data-tab="overview"]').click();
    await wait(1100);
    expect(calls("container_logs_stop").length).toBe(n + 1);
    const m = calls("container_log_read").length;
    tabBtn().click();
    await wait(50);
    expect(calls("container_log_read").slice(m)[0][1].after).toBe(0);
  });

  test("⌘3 and the header's state open Containers when the app has no Dev", async () => {
    $('.tabs [data-tab="overview"]').click();
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "3", metaKey: true, bubbles: true }));
    await wait();
    expect(tabBtn().getAttribute("aria-selected")).toBe("true");
    $('.tabs [data-tab="overview"]').click();
    ($("#site .run-box .state") as HTMLElement).click();
    await wait();
    expect(tabBtn().getAttribute("aria-selected")).toBe("true");
    w.mockOv.stack = saved;
    $('.tabs [data-tab="overview"]').click();
    await select("shop");
    expect(tabBtn().hidden).toBe(true);
  });

  test("a compose file that can't be read: one muted Overview line, no tab, the message on a click", async () => {
    const error =
      "no port specified: :<empty>\ndocker-compose.yml needs variables that aren't set (DB_PASSWORD, DB_USERNAME, MEILISEARCH_PORT…). Copy .env.docker.example to .env.docker?";
    const shop = structuredClone(w.mockOv.shop);
    Object.assign(w.mockOv.shop, { containers: null, docker_error: error, compose_file: "docker-compose.yml" });
    try {
      await select("stack");
      await select("shop");
      const line = $$(".procs .dev-summary").find((b) => b.textContent!.startsWith("Containers"))!;
      expect(line.textContent).toBe("Containers" + "can’t read docker-compose.yml");
      expect(line.querySelector(".error-text")).toBeNull();
      expect(line.title).toBe(error);
      expect(tabBtn().hidden).toBe(true);
      const detail = $(".procs .dev-summary-detail");
      expect(detail.hidden).toBe(true);
      line.click();
      await wait();
      expect(tabBtn().getAttribute("aria-selected")).not.toBe("true");
      expect(detail.hidden).toBe(false);
      expect(detail.textContent).toBe(error);
      // Readable again: the tab is back.
      Object.assign(w.mockOv.shop, { containers: [], docker_error: null });
      await select("stack");
      await select("shop");
      expect(tabBtn().hidden).toBe(false);
    } finally {
      w.mockOv.shop = shop;
      await select("stack");
      await select("shop");
    }
  });

  test("stamped: docker's times sort as text; only lines after `since`", async () => {
    const { stamped } = await import("../src/containers");
    const raw = "2026-10-17T10:00:01.5Z a\n2026-10-17T10:00:01.123456789Z b\ncontinued\n2026-10-17T10:00:02Z c\n";
    expect(stamped(raw, null).map((l) => [l.at, l.text])).toEqual([
      ["2026-10-17T10:00:01.500000000", "a"],
      ["2026-10-17T10:00:01.123456789", "b"],
      ["2026-10-17T10:00:01.123456789", "continued"],
      ["2026-10-17T10:00:02.000000000", "c"],
    ]);
    expect(stamped(raw, "2026-10-17T10:00:01.5Z").map((l) => l.text)).toEqual(["c"]);
    expect(stamped("", "2026-10-17T10:00:01.5Z")).toEqual([]);
  });
});

describe("audit fixes", () => {
  test("a folder shows no lock, only its grey folder, nor 'Runs on', even with an old HTTPS flag", async () => {
    await select("notes");
    expect($('#list [data-name="notes"] .lock:not(.none)')).toBeNull();
    expect($(`#list [data-name="vuefinder"] .lock`)).not.toBeNull();
    expect($('[data-field="runtime"]')).toBeNull();
    expect($('[data-field="path"]').textContent).toBe("~/Sites/notes");
  });

  test("adding a folder or creating an app selects it without a toast", async () => {
    const open = w.__TAURI__.dialog.open;
    w.__TAURI__.dialog.open = async () => "/Users/x/Sites/notes";
    w.mockParked = { project: "laravel", apps: 0 }; // the folder chosen is a project
    await select("shop");
    ($("#new-existing") as HTMLElement).click();
    await wait(80);
    w.__TAURI__.dialog.open = open;
    delete w.mockParked;
    expect($('#list [data-name="notes"]').getAttribute("aria-current")).toBe("true");
    expect($(".toast")).toBeNull();

    await select("shop");
    ($("#new-name") as HTMLInputElement).value = "notes";
    const parent = $("#new-parent") as HTMLSelectElement;
    parent.append(new w.Option("~/Sites", "/Users/x/Sites"));
    parent.value = "/Users/x/Sites";
    $("#new-form").dispatchEvent(new Event("submit", { cancelable: true }));
    await wait(80);
    expect(calls("create_app")).toHaveLength(1);
    $("#new-done").click();
    await wait();
    expect($('#list [data-name="notes"]').getAttribute("aria-current")).toBe("true");
    expect($(".toast")).toBeNull();
  });

  test("Add Folder…: a project folder becomes one app, selected; an empty one is said", async () => {
    const open = w.__TAURI__.dialog.open;
    w.__TAURI__.dialog.open = async () => "/Users/x/Code/shop";
    const addFolder = async () => {
      $("#add").click();
      await wait();
      const items = w.mockMenu.map((i) => i.text).filter(Boolean);
      expect(items).toEqual(["New Application…", "Add Folder…"]);
      await w.mockMenu.find((i) => i.text === "Add Folder…").action();
      await wait(80);
    };
    w.mockParked = { project: "laravel", apps: 0 };
    await addFolder();
    expect(calls("link_folder").at(-1)![1]).toEqual({ path: "/Users/x/Code/shop" });
    expect($(".parked-note")).toBeNull();
    expect($('#list [data-name="notes"]').getAttribute("aria-current")).toBe("true");

    w.mockParked = { project: null, apps: 0 };
    const linked = calls("link_folder").length;
    await addFolder();
    expect(calls("link_folder")).toHaveLength(linked);
    expect($("#list .parked-note p").textContent).toContain("~/Code/shop has no applications yet");
    ($("#list .parked-close") as HTMLElement).click();
    expect($(".parked-note")).toBeNull();
    delete w.mockParked;
    w.__TAURI__.dialog.open = open;
  });

  test("a folder dragged onto the window: framed while over it, added when dropped", async () => {
    const drag = (payload) => w.mockDragDrop({ payload });
    drag({ type: "enter", paths: ["/Users/x/Code/a"] });
    expect(document.body.classList.contains("dropping")).toBe(true);
    drag({ type: "over" });
    expect(document.body.classList.contains("dropping")).toBe(true);
    drag({ type: "leave" });
    expect(document.body.classList.contains("dropping")).toBe(false);

    // Each one dropped is added, in order.
    const before = calls("park_folder").length;
    drag({ type: "enter", paths: ["/Users/x/Code/a", "/Users/x/Code/b"] });
    drag({ type: "drop", paths: ["/Users/x/Code/a", "/Users/x/Code/b"] });
    expect(document.body.classList.contains("dropping")).toBe(false);
    await wait(80);
    expect(
      calls("park_folder")
        .slice(before)
        .map((c) => c[1].path),
    ).toEqual(["/Users/x/Code/a", "/Users/x/Code/b"]);

    // A file isn't added: why, over the list.
    w.mockFail = { park_folder: "notes.txt is a file, not a folder" };
    drag({ type: "drop", paths: ["/Users/x/notes.txt"] });
    await wait(80);
    expect($("#error-text").textContent).toBe("notes.txt is a file, not a folder");
    w.mockFail = null;
    ($("#error-close") as HTMLElement | null)?.click();
  });

  test("New application: a folder can be chosen with nothing parked", async () => {
    const { snap } = await import("../src/app");
    const { openNewApp } = await import("../src/newapp");
    const open = w.__TAURI__.dialog.open;
    const { paths, sites } = snap;
    snap.paths = [];
    snap.sites = [];
    w.__TAURI__.dialog.open = async () => "/Users/x/Elsewhere";
    openNewApp();
    const parent = $("#new-parent") as HTMLSelectElement;
    // Choose a folder… isn't the one selected, so picking it is a change.
    expect(parent.value).toBe("");
    expect(parent.options[parent.options.length - 1].value).toBe("choose");
    parent.value = "choose";
    parent.dispatchEvent(new Event("change"));
    await wait(20);
    expect(parent.value).toBe("/Users/x/Elsewhere");
    expect([...parent.options].map((o) => o.value)).not.toContain("");
    w.__TAURI__.dialog.open = open;
    snap.paths = paths;
    snap.sites = sites;
    ($("#new-app") as HTMLDialogElement).close();
  });

  test("Copy says Copied on the button for a moment, not in a toast", async () => {
    $('.modes [data-mode="services"]').click();
    await wait(80);
    const copy = $(".svc-copy");
    copy.click();
    await wait();
    expect(copy.textContent).toBe("Copied");
    expect($(".toast")).toBeNull();
    await wait(1600);
    // The copy icon again.
    expect(copy.textContent!.trim()).toBe("");
    expect(copy.querySelector("svg")).not.toBeNull();
    $('.modes [data-mode="apps"]').click();
  });

  test("Applications and Services are one Tab stop; the arrow keys switch, as the app's tabs do", async () => {
    const [apps, svcs] = ["apps", "services"].map((m) => $(`.modes [data-mode="${m}"]`));
    expect([apps.tabIndex, svcs.tabIndex]).toEqual([0, -1]);
    $(".modes").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    await wait(80);
    expect(svcs.getAttribute("aria-selected")).toBe("true");
    expect([apps.tabIndex, svcs.tabIndex, document.activeElement === svcs]).toEqual([-1, 0, true]);
    $(".modes").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }));
    await wait(80);
    expect(apps.getAttribute("aria-selected")).toBe("true");
  });
});

describe("service page", () => {
  const show = async (id: string) => {
    $('.modes [data-mode="services"]').click();
    await wait(40);
    $(`#list [data-name="${id}"]`).click();
    await wait(80);
  };
  const log = () => $('[data-svc-open="log"]');

  test("no Log section; the log icon opens Processes on that service, or says Not running", async () => {
    await show("cache");
    expect($$("#site .res-sub").map((h) => h.textContent)).not.toContain("Log");
    expect($("#site .svc-log")).toBeNull();
    expect(log().title).toBe("Show the log in Processes");
    log().click();
    await wait();
    expect(calls("show_processes").at(-1)![1]).toEqual({ select: "service:cache" });
    const n = calls("show_processes").length;
    await show("postgres");
    expect(log().title).toBe("Not running");
    expect(log().getAttribute("aria-disabled")).toBe("true");
    log().click();
    await wait();
    expect(calls("show_processes")).toHaveLength(n);
  });

  const texts = () => (w.mockMenu as any[]).map((i) => i.text ?? i.item);
  const rightClick = async (id: string) => {
    $(`#list [data-name="${id}"]`).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
    await wait();
  };
  const menuItem = (text: string) => (w.mockMenu as any[]).find((i) => i.text === text);

  test("a service row's right-click menu: Stop or Start, Restart, its client, data, log, Rename and Remove last", async () => {
    await show("cache");
    await rightClick("mysql");
    expect($('#list [data-name="mysql"]').getAttribute("aria-current")).toBe("true");
    expect(texts()).toEqual([
      "Stop",
      "Restart",
      "Separator",
      "Open in TablePlus",
      "Show Data in Finder",
      "Show Log in Processes",
      "Separator",
      "Rename…",
      "Remove Service…",
    ]);
    menuItem("Show Log in Processes").action();
    await wait();
    expect(calls("show_processes").at(-1)![1]).toEqual({ select: "service:mysql" });
    menuItem("Restart").action();
    await wait();
    expect(calls("service_run").at(-1)![1]).toEqual({ id: "mysql", action: "restart" });
    // A stopped one: Start, no Restart and no log.
    await rightClick("postgres");
    expect(texts()).toEqual(["Start", "Separator", "Show Data in Finder", "Separator", "Rename…", "Remove Service…"]);
    (w.mockMenu as any[])[0].action();
    await wait();
    expect(calls("service_run").at(-1)![1]).toEqual({ id: "postgres", action: "start" });
    // A Docker container: run by docker, no data folder or log of Anvil's.
    await rightClick("mongo");
    expect(texts()).toEqual(["Stop", "Restart", "Separator", "Rename…", "Remove Service…"]);
    // A server elsewhere: nothing to start; its database app.
    await rightClick("shared-db");
    expect(texts()).toEqual(["Open in TablePlus", "Separator", "Rename…", "Remove Service…"]);
  });

  test("Rename… makes the name a field: Return renames, a taken name says why under it", async () => {
    await show("cache");
    await rightClick("cache");
    menuItem("Rename…").action();
    const field = $("#site .site-name-edit") as HTMLInputElement;
    expect(document.activeElement).toBe(field);
    expect(field.value).toBe("cache");
    field.value = "Queue Store";
    field.dispatchEvent(new Event("input"));
    expect(field.value).toBe("queue-store");
    field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    await wait(60);
    expect(calls("rename_service").at(-1)![1]).toEqual({ id: "cache", name: "queue-store" });
    expect($('#list [data-name="queue-store"]').getAttribute("aria-current")).toBe("true");
    expect($("#site .site-name").textContent).toBe("queue-store");
    // Esc keeps the name; a taken one is said where the name is.
    await rightClick("queue-store");
    menuItem("Rename…").action();
    ($("#site .site-name-edit") as HTMLInputElement).dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await wait();
    expect($("#site .site-name").textContent).toBe("queue-store");
    menuItem("Rename…").action();
    const again = $("#site .site-name-edit") as HTMLInputElement;
    again.value = "mysql";
    again.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    await wait(60);
    expect($("#site .site-name").textContent).toBe("queue-store");
    expect($("#site .run-error").textContent).toBe("There's already a service called mysql");
    w.mockServices.find((s) => s.id === "queue-store").id = "cache";
    w.loadServices();
    await wait();
  });

  test("an external server: no Start or Stop, green while it answers, its .env lines", async () => {
    await show("shared-db");
    const row = $('#list [data-name="shared-db"]');
    expect(row.querySelector(".sub")!.textContent).toBe("MySQL at db.example.com:3306");
    expect(row.querySelector(".run-badge.on")).not.toBeNull();
    expect($(".state-text").textContent).toBe("Reachable");
    expect([$('[data-svc="start"]').hidden, $('[data-svc="stop"]').hidden]).toEqual([true, true]);
    expect([$('[data-svc-open="data"]').hidden, $('[data-svc-open="log"]').hidden]).toEqual([true, true]);
    expect(($("#svc-port-edit").closest(".row") as HTMLElement).hidden).toBe(true);
    expect($(".svc-env").textContent).toContain("DB_HOST=db.example.com");
    expect($(".svc-write button").textContent).toBe("Write to shop’s .env…");
    expect($(".svc-contents").textContent).toBe("");
    // It stops answering: the next poll greys the dot.
    const svc = w.mockServices.find((s) => s.id === "shared-db");
    svc.running = false;
    const { pollOutside } = await import("../src/services");
    await pollOutside();
    expect($('#list [data-name="shared-db"] .run-badge')).toBeNull();
    expect($(".state-text").textContent).toBe("Not reachable");
    svc.running = true;
    await pollOutside();
    // A Docker one: the image and port under its name; Start and Stop as Anvil's own.
    await show("mongo");
    expect($('#list [data-name="mongo"] .sub').textContent).toBe("mongo:7 on port 27017");
    expect($(".meta").textContent).toContain("Docker image");
    expect($('[data-svc="stop"]').hidden).toBe(false);
    expect(($(".connect-head") as HTMLElement).hidden).toBe(true);
    // Removing an adopted container only forgets it.
    await show("legacy-db");
    $(".svc-remove").click();
    await wait();
    expect($(".pop-confirm > :first-child").textContent).toBe("Remove legacy-db from Anvil? Its container stays in Docker as it is.");
    expect($$(".pop-confirm button").map((b) => b.textContent)).toEqual(["Cancel", "Remove"]);
    $$(".pop-confirm button")
      .find((b) => b.textContent === "Cancel")!
      .click();
    $('.modes [data-mode="apps"]').click();
    await wait(40);
  });

  test("Redis: keys and memory on one line that opens to the keys", async () => {
    await show("cache");
    const sum = $(".svc-summary");
    expect(sum.textContent).toBe("12 keys · 911 KB memory");
    expect($$(".svc-contents .proc").length).toBe(1);
    sum.click();
    await wait();
    expect($(".svc-summary").getAttribute("aria-expanded")).toBe("true");
    expect($$(".svc-sub .proc-name").map((n) => n.textContent)).toEqual(["db0"]);
    expect($(".svc-sub .danger").textContent).toBe("Flush All…");
    expect($(".svc-contents-head").hidden).toBe(true);
  });

  test("MySQL: Databases kept; one client is an icon in the header, several a row", async () => {
    await show("mysql");
    expect($(".svc-contents-head").hidden).toBe(false);
    expect($$(".svc-contents .proc-name").map((n) => n.textContent)).toContain("shop");
    const client = $('[data-svc-open="client"]');
    expect([client.hidden, client.title]).toEqual([false, "Open in TablePlus"]);
    expect($(".svc-clients").hidden).toBe(true);
    client.click();
    await wait();
    expect(calls("open_in_client").at(-1)![1]).toEqual({ id: "mysql", client: "TablePlus", database: null });
    const svc = w.mockServices.find((s) => s.id === "mysql");
    svc.clients = ["TablePlus", "Sequel Ace"];
    w.loadServices();
    await show("cache");
    await show("mysql");
    expect($('[data-svc-open="client"]').hidden).toBe(true);
    expect($$(".svc-clients button").map((b) => b.textContent)).toEqual(["TablePlus", "Sequel Ace"]);
    // On a database: Open With… asks which, and opens that database there.
    const openWith = $$(".svc-contents .svc-row")
      .find((r) => r.querySelector(".proc-name")?.textContent === "blog")!
      .querySelector<HTMLElement>("button:last-child")!;
    expect(openWith.textContent).toBe("Open With…");
    openWith.click();
    await wait();
    expect((w.mockMenu as any[]).map((i) => i.text)).toEqual(["TablePlus", "Sequel Ace"]);
    (w.mockMenu as any[])[1].action();
    await wait();
    expect(calls("open_in_client").at(-1)![1]).toEqual({ id: "mysql", client: "Sequel Ace", database: "blog" });
    svc.clients = ["TablePlus"];
    w.loadServices();
    expect($(".svc-remove").textContent).toBe("Remove Service…");
    $('.modes [data-mode="apps"]').click();
    await wait(40);
  });

  test("Databases are read again on refresh and on coming back; a name being typed stays", async () => {
    const names = () => $$(".svc-contents .proc-name").map((n) => n.textContent);
    await show("mysql");
    expect(names()).not.toContain("made_outside");
    w.mockDatabases = [["made_outside", 1024]];
    try {
      ($(".svc-new input") as HTMLInputElement).value = "half";
      $(".svc-reload").click();
      await wait();
      expect(names()).toContain("made_outside");
      expect(($(".svc-new input") as HTMLInputElement).value).toBe("half");
      expect($(".svc-reload").classList.contains("spinning")).toBe(false);
      w.mockDatabases = [["made_later", 1024]];
      w.dispatchEvent(new Event("focus"));
      await wait();
      expect(names()).toContain("made_later");
    } finally {
      delete w.mockDatabases;
    }
    $('.modes [data-mode="apps"]').click();
    await wait(40);
  });

  test("Applications says it changes no .env; Write to .env asks with the keys and says how it went", async () => {
    const elsewhere = w.mockSite("notes2", "laravel", { linked: true, path: "/Users/x/Elsewhere/notes2", parked_in: null });
    w.mockSnap.sites.push(elsewhere);
    const { call } = await import("../src/app");
    try {
      await call("state");
      await show("mysql");
      expect($(".svc-apps-hint").textContent).toContain("Linking doesn’t change their .env");
      // A linked app can be picked; an alias (admin.shop: shop's folder) can't.
      const picks = $$("#site .svc-apps select option").map((o) => o.textContent);
      expect(picks).toContain("notes2.test");
      expect(picks).not.toContain("admin.shop.test");
      // A linked app is a button: the keyboard reaches it.
      expect($$("#site .svc-apps .chip-go").map((b) => b.textContent)).toContain("shop.test");
      const write = $(".svc-write button");
      expect(write.textContent).toBe("Write to shop’s .env…");
      write.click();
      await wait();
      expect($(".pop-confirm p").textContent).toBe(
        "Set DB_CONNECTION, DB_HOST, DB_PORT, DB_USERNAME, DB_PASSWORD in shop’s .env? Its other lines stay.",
      );
      expect(calls("service_write_env")).toEqual([]);
      $$(".pop-confirm button")
        .find((b) => b.textContent === "Write")!
        .click();
      await wait();
      expect(calls("service_write_env").at(-1)![1]).toEqual({ id: "mysql", site: "shop", database: null });
      expect($(".svc-write .muted").textContent).toBe("Written. Running processes get it when they restart.");
      // A missing .env is created: from the example or alone, and git's part when it doesn't ignore it.
      const again = async (made) => {
        w.mockEnvWritten = { keys: [], from: null, git_ignores: null, ...made };
        $(".svc-write button").click();
        await wait();
        $$(".pop-confirm button")
          .find((b) => b.textContent === "Write")!
          .click();
        await wait();
        return $(".svc-write .muted").textContent;
      };
      expect(await again({ created: true, from: ".env.example", git_ignores: false })).toBe(
        "Created .env from .env.example and set the keys. Running processes get it when they restart. Git doesn't ignore .env yet; add it to .gitignore.",
      );
      expect(await again({ created: true, git_ignores: true })).toBe(
        "Created .env with these keys. Running processes get it when they restart.",
      );
    } finally {
      w.mockEnvWritten = undefined;
      w.mockSnap.sites.pop();
      await call("state");
    }
  });

  test("Drop and Remove ask in a bubble, no dialog; Remove's two answers are labelled", async () => {
    await show("mysql");
    const drop = $$(".svc-contents .svc-row").find((r) => r.querySelector(".proc-name")?.textContent === "shop")!;
    (drop.querySelector(".danger") as HTMLElement).click();
    await wait();
    expect($(".pop-confirm").textContent).toContain("Drop shop?");
    $$(".pop-confirm button")
      .find((b) => b.textContent === "Drop")!
      .click();
    await wait();
    expect(calls("service_data").at(-1)![1]).toEqual({ id: "mysql", action: "drop", name: "shop" });
    $(".svc-remove").click();
    await wait();
    expect($(".pop-confirm p").textContent).toContain("shop uses it; its .env stays as it is.");
    expect($$(".pop-confirm button").map((b) => b.textContent)).toEqual(["Cancel", "Remove and Delete Data", "Remove and Keep Data"]);
    expect(document.activeElement?.textContent).toBe("Remove and Keep Data");
    $$(".pop-confirm button")
      .find((b) => b.textContent === "Remove and Delete Data")!
      .click();
    await wait();
    expect(calls("remove_service").at(-1)![1]).toEqual({ id: "mysql", deleteData: true });
    expect($(".pop-confirm")).toBeNull();
    $('.modes [data-mode="apps"]').click();
    await wait(40);
  });
});

describe("logs", () => {
  test("a ×24 exception opens to one summary line, its class and file, and three frames", async () => {
    await select("shop");
    $('.tabs [data-tab="logs"]').click();
    await wait(80);
    const first = $$(".logs-list .log")[0];
    expect(first.querySelector(".log-count")?.textContent).toBe("×24");
    (first.querySelector(".log-head") as HTMLElement).click();
    expect(first.querySelector(".log-meta > span")?.textContent).toMatch(
      /^24 times · first \d+ \w{3} \d\d:\d\d · last (\d+ \w{3} )?\d\d:\d\d · local show all times$/,
    );
    expect(first.querySelector(".log-times")).toBeNull();
    (first.querySelector(".log-link") as HTMLElement).click();
    expect(first.querySelectorAll(".log-times li")).toHaveLength(24);
    expect(first.querySelectorAll(".log-copy")).toHaveLength(1);
    const exc = first.querySelector(".log-exc")!;
    expect(exc.querySelector(".log-exc-cls")?.textContent).toBe("BindingResolutionException");
    expect((exc.querySelector(".log-exc-cls") as HTMLElement).title).toBe("Illuminate\\Contracts\\Container\\BindingResolutionException");
    expect(exc.querySelector(".log-file")?.textContent).toBe("Illuminate/Container/Container.php:1127");
    // No raw JSON, no repeated message: the row shows it whole.
    expect(first.querySelector(".log-json")).toBeNull();
    expect(first.querySelector("pre.log-text")).toBeNull();
    const trace = first.querySelector(".log-trace")!;
    expect(trace.querySelectorAll("li:not(.fold)")).toHaveLength(3);
    const frame = trace.querySelector("li")!;
    expect(frame.querySelector(".log-no")?.textContent).toBe("#0");
    expect(frame.querySelector(".log-file")?.textContent).toBe("Illuminate/Container/Container.php:1127");
    expect(frame.querySelector(".log-fn")?.textContent).toBe("Illuminate\\Container\\Container->build()");
    expect(first.querySelector(".log-vendor")?.textContent).toBe("+57 more");
  });

  test("a row with nothing more to show doesn't open", async () => {
    const warn = $$(".logs-list .log")[1];
    expect(warn.classList.contains("flat")).toBe(true);
    expect(warn.querySelector("button.log-head")).toBeNull();
    (warn.querySelector(".log-head") as HTMLElement).click();
    expect(warn.querySelector(".log-detail")).toBeNull();
  });

  test("with app frames, vendor frames fold and app frames open in the editor", async () => {
    // Closed, a row names the app's own line; one with only packages in its trace doesn't.
    const where = $$(".logs-list .log")[2].querySelector<HTMLElement>("button.log-where")!;
    expect(where.textContent).toBe("CheckoutController.php:42");
    expect(where.title).toContain("app/Http/Controllers/CheckoutController.php");
    where.click();
    expect(calls("open_in_editor").at(-1)![1]).toEqual({ site: "shop", path: "app/Http/Controllers/CheckoutController.php", line: 42 });
    expect($$(".logs-list .log")[0].querySelector(".log-where")).toBeNull();
    const { ownPlace } = await import("../src/logs");
    const at = (e) => ownPlace("/s/shop", { message: "", context: null, trace: [], ...e });
    expect(at({ message: "PHP Warning: x in /s/shop/app/A.php on line 7" })).toEqual({ file: "/s/shop/app/A.php", line: 7 });
    const thrown = JSON.stringify({ exception: "[object] (E(code: 0): no at /s/shop/app/B.php:9)" });
    expect(at({ context: thrown, trace: ["#0 /s/shop/app/A.php(1): f()"] })).toEqual({ file: "/s/shop/app/B.php", line: 9 });
    expect(at({ message: "x in /s/shop/vendor/a/A.php:3" })).toBeNull();
    const row = $$(".logs-list .log")[2];
    expect(row.querySelector(".log-count")?.textContent).toBe("×4");
    expect(row.querySelector(".log-level")?.textContent).toBe("error");
    (row.querySelector(".log-head") as HTMLElement).click();
    const trace = row.querySelector(".log-trace")!;
    expect(trace.classList.contains("folded")).toBe(true);
    expect([...trace.querySelectorAll(".own .log-file")].map((f) => f.textContent)).toEqual([
      "app/Http/Controllers/CheckoutController.php:42",
      "app/Http/Middleware/EnsureCartNotEmpty.php:23",
      "app/Providers/RouteServiceProvider.php:51",
    ]);
    const more = row.querySelector(".log-vendor") as HTMLElement;
    expect(more.textContent).toBe("+56 vendor frames");
    more.click();
    expect(trace.classList.contains("folded")).toBe(false);
    (trace.querySelector("button.log-file") as HTMLElement).click();
    expect(calls("open_in_editor").at(-1)![1]).toEqual({ site: "shop", path: "app/Http/Controllers/CheckoutController.php", line: 42 });
  });

  test("a JSX tree in a message is highlighted, as text only, with React's diff lines marked", async () => {
    const { messageView } = await import("../src/logs");
    const msg = [
      "Hydration failed. This can happen if:",
      "- A server/client branch",
      "  <Table>",
      '    <div className="wrap" style={{...}}>',
      '+     <td className="cell">',
      '-     <td className="old">',
      '>      <span title="%s" data-x="<img src=x onerror=alert(1)>">{"Total"}</span>',
      "Expected %s.",
    ].join("\n");
    const pre = messageView(msg);
    expect(pre.textContent).toBe(msg.replace(/\n/g, ""));
    expect(pre.querySelector("img")).toBeNull();
    expect(pre.innerHTML).toContain("&lt;img src=x onerror=alert(1)&gt;");
    const lines = [...pre.children] as HTMLElement[];
    expect(lines.map((l) => l.className)).toEqual([
      "hl-line",
      "hl-line", // a bullet of the prose, not a diff line
      "hl-line",
      "hl-line",
      "hl-line hl-add",
      "hl-line hl-del",
      "hl-line hl-here",
      "hl-line",
    ]);
    const of = (cls: string) => [...pre.querySelectorAll(`.${cls}`)].map((s) => s.textContent);
    expect(of("hl-tag")).toEqual(["Table", "div", "td", "td", "span", "span"]);
    expect(of("hl-attr")).toEqual(["className", "style", "className", "className", "title", "data-x"]);
    expect(of("hl-str")).toEqual(['"wrap"', '"cell"', '"old"', '"%s"', '"<img src=x onerror=alert(1)>"']);
    expect(of("hl-mute")).toEqual(["{{...}}", "%s", '{"Total"}', "%s"]);
    expect(lines[6].querySelector(".hl-mark")!.textContent).toBe(">");
    // Plain prose: only placeholders.
    const plain = messageView('Expected "a" to be 3 < 4, got %d times');
    expect(plain.querySelectorAll("span span").length).toBe(1);
    expect(plain.querySelector(".hl-mute")!.textContent).toBe("%d");
  });

  test("times summary and exception parsing", async () => {
    const { timesSummary, parseException } = await import("../src/logs");
    expect(timesSummary(["2026-10-05 16:24:11", "2026-10-05 15:00:00", "2026-10-05 13:23:39"])).toBe(
      "3 times · first 5 Oct 13:23 · last 16:24",
    );
    expect(timesSummary(["2026-10-06 09:01:00", "2026-10-05 13:23:39"])).toBe("2 times · first 5 Oct 13:23 · last 6 Oct 09:01");
    expect(timesSummary(["2026-10-05 16:24:11"])).toBe("5 Oct 16:24:11");
    expect(
      parseException(
        "[object] (Illuminate\\Contracts\\Container\\BindingResolutionException(code: 0): Target class [request] does not exist. at /x/vendor/a/B.php:1127)",
      ),
    ).toEqual({
      cls: "Illuminate\\Contracts\\Container\\BindingResolutionException",
      message: "Target class [request] does not exist.",
      file: "/x/vendor/a/B.php",
      line: 1127,
    });
    expect(parseException("just text")).toBeNull();
  });

  test("only adjacent repeats group", async () => {
    const { groupEntries } = await import("../src/logs");
    const e = (level: string, message: string) => ({ level, message });
    const groups = groupEntries([e("error", "a"), e("error", "a"), e("info", "a"), e("error", "a")]);
    expect(groups.map((g) => g.length)).toEqual([2, 1, 1]);
  });

  test("Errors asks the backend for errors only", async () => {
    ($$(".logs-bar .seg button").find((b) => b.textContent === "Errors") as HTMLElement).click();
    await wait(80);
    expect(calls("log_search").at(-1)![1]).toMatchObject({ site: "shop", level: "error" });
  });

  test("a plain source is terminal text: colored lines, no rows; search and Errors filter lines", async () => {
    ($$(".logs-bar .seg button").find((b) => b.textContent === "All") as HTMLElement).click();
    ($('.logs-files .seg [data-id="once:build"]') as HTMLElement).click();
    await wait(80);
    expect(calls("log_text").at(-1)![1]).toMatchObject({ site: "shop", source: "once:build" });
    const term = $(".logs-term");
    expect(term.hidden).toBe(false);
    expect(($(".logs-list") as HTMLElement).hidden).toBe(true);
    expect(term.textContent).toContain("✓ built in 3.41s");
    expect(term.querySelector(".ansi2")).not.toBeNull();
    expect(term.querySelector(".log-copy, .log-head")).toBeNull();
    const search = $(".logs-search") as HTMLInputElement;
    search.value = "err!";
    search.dispatchEvent(new Event("input"));
    await wait(350);
    expect(term.textContent!.split("\n")).toHaveLength(3);
    expect([...term.querySelectorAll("mark")].map((m) => m.textContent)).toEqual(["ERR!", "ERR!", "ERR!"]);
    search.value = "";
    search.dispatchEvent(new Event("input"));
    await wait(350);
    ($$(".logs-bar .seg button").find((b) => b.textContent === "Errors") as HTMLElement).click();
    await wait(30);
    expect(term.textContent!.split("\n")).toHaveLength(5);
    expect(calls("log_search").at(-1)![1]).not.toMatchObject({ source: "once:build" });
    ($$(".logs-bar .seg button").find((b) => b.textContent === "All") as HTMLElement).click();
    ($('.logs-files .seg [data-id="laravel.log"]') as HTMLElement).click();
    await wait(80);
  });

  test("many files are a menu; its tooltip follows the picked file", async () => {
    const saved = w.mockLogSources;
    w.mockLogSources = [0, 1, 2, 3, 4, 5].map((i) => ({
      id: `f${i}`,
      label: `f${i}.log`,
      path: `/tmp/f${i}.log`,
      bytes: 10,
      modified: null,
    }));
    try {
      await select("notes");
      await select("shop");
      $('.tabs [data-tab="logs"]').click();
      await wait(80);
      const menu = $(".logs-source") as HTMLSelectElement;
      menu.value = "f3";
      menu.dispatchEvent(new Event("change"));
      await wait(80);
      expect(menu.title).toMatch(/^\/tmp\/f3\.log\n/);
    } finally {
      w.mockLogSources = saved;
      await select("notes");
    }
  });
});

describe("requests", () => {
  const rows = () => $$(".req-list .log");
  const cell = (r: HTMLElement, c: string) => r.querySelector(c)?.textContent;

  test("the tab comes after Logs, and not for an app Caddy doesn't serve", async () => {
    await select("stack");
    expect($('.tabs [data-tab="requests"]').hidden).toBe(true);
    await select("shop");
    const tabs = $$(".tabs [role=tab]").map((t) => t.dataset.tab);
    expect(tabs.indexOf("requests")).toBe(tabs.indexOf("logs") + 1);
    expect($('.tabs [data-tab="requests"]').hidden).toBe(false);
  });

  test("lists the newest first: method, status, path, duration and size; assets hidden", async () => {
    $('.tabs [data-tab="requests"]').click();
    await wait(80);
    expect(calls("requests_read").at(-1)![1]).toEqual({
      site: "shop",
      filter: { status: null, method: null, query: "", assets: false },
      before: null,
    });
    const [post, docs, home] = rows();
    expect(cell(post, ".req-method")).toBe("POST");
    expect(cell(post, ".req-status")).toBe("419");
    expect(post.querySelector(".req-status")!.classList.contains("st-4")).toBe(true);
    expect(cell(post, ".log-msg")).toBe("/login?next=%2F");
    expect(cell(post, ".req-dur")).toBe("0.4 ms");
    expect(cell(post, ".req-size")).toBe("0 B");
    expect(cell(home, ".req-dur")).toBe("12 ms");
    expect(cell(docs, ".req-dur")).toBe("1.25 s");
    // Another of the app's hosts (a server row) shows its host; the app's own doesn't.
    expect(cell(docs, ".log-msg")).toBe("shop--docs.test/docs/intro");
    expect(home.querySelector(".req-host")).toBeNull();
  });

  test("a log that can't be read says so as an error, not as an empty list", async () => {
    w.mockFail = { requests_read: "permission denied" };
    try {
      ($(".req-method-pick") as HTMLSelectElement).value = "PUT";
      $(".req-method-pick").dispatchEvent(new Event("change"));
      await wait(80);
      expect($(".req-list .empty").textContent).toBe("permission denied");
      expect($(".req-list .empty").classList.contains("error-text")).toBe(true);
    } finally {
      w.mockFail = null;
      ($(".req-method-pick") as HTMLSelectElement).value = "";
      $(".req-method-pick").dispatchEvent(new Event("change"));
      await wait(80);
    }
    expect($(".req-list .empty")).toBeNull();
  });

  test("a row opens to its headers, the redacted ones said so, the host first", async () => {
    const home = rows()[2];
    (home.querySelector(".log-head") as HTMLElement).click();
    const detail = home.querySelector(".log-detail")!;
    expect(detail.querySelector(".log-meta")?.textContent).toContain("HTTP/2.0 · TLS · from 127.0.0.1");
    const req = [...detail.querySelectorAll(".req-headers")[0].querySelectorAll("div")].map((d) => d.textContent);
    expect(req).toEqual(["Hostshop.test", "Accepttext/html", "Cookieredacted"]);
    expect(detail.querySelectorAll(".req-headers")[1].textContent).toContain("Set-Cookieredacted");
    expect(detail.querySelector(".req-headers .redacted")).not.toBeNull();
  });

  test("filters go to the backend; Clear puts them back", async () => {
    ($('.req-bar .seg [data-id="4xx"]') as HTMLElement).click();
    await wait(30);
    expect(calls("requests_read").at(-1)![1].filter.status).toBe("4xx");
    const method = $(".req-method-pick") as HTMLSelectElement;
    method.value = "POST";
    method.dispatchEvent(new Event("change"));
    await wait(30);
    expect(calls("requests_read").at(-1)![1].filter.method).toBe("POST");
    const assets = $(".req-assets input") as HTMLInputElement;
    assets.click();
    await wait(30);
    expect(calls("requests_read").at(-1)![1].filter.assets).toBe(true);
    const search = $(".req-bar .logs-search") as HTMLInputElement;
    search.value = "login";
    search.dispatchEvent(new Event("input"));
    await wait(350);
    expect(calls("requests_read").at(-1)![1].filter.query).toBe("login");
    const clear = $(".req-clear");
    expect(clear.hidden).toBe(false);
    // Not Logs' Clear…, which deletes the log.
    expect(clear.textContent).toBe("Clear Filters");
    clear.click();
    await wait(30);
    expect(calls("requests_read").at(-1)![1].filter).toEqual({ status: null, method: null, query: "", assets: false });
    expect(clear.hidden).toBe(true);
    expect(search.value).toBe("");
    expect(assets.checked).toBe(false);
    expect($('.req-bar .seg [data-id="all"]').getAttribute("aria-pressed")).toBe("true");
  });

  test("Load older asks for what comes before the page", async () => {
    $(".req-more").click();
    await wait(30);
    expect(calls("requests_read").at(-1)![1].before).toBe(400);
    expect(cell(rows().at(-1)!, ".log-msg")).toBe("/older");
    expect($(".req-more").hidden).toBe(true);
  });

  test("new requests come in on top while the tab is shown, not while another is", async () => {
    const req = await import("../src/requests");
    req.poll(false); // ticks by hand
    w.mockRequestsTail = [w.mockRequest({ uri: "/new" })];
    await req.tick();
    expect(cell(rows()[0], ".log-msg")).toBe("/new");
    expect(calls("requests_tail").at(-1)![1]).toEqual({
      site: "shop",
      filter: { status: null, method: null, query: "", assets: false },
      from: 1200,
    });
    $('.tabs [data-tab="overview"]').click();
    const n = calls("requests_tail").length;
    await req.tick();
    expect(calls("requests_tail").length).toBe(n);
  });

  test("the tab looks 4 times a second after a request, slowing to once a second while none come", async () => {
    const { nextIn } = await import("../src/requests");
    expect([0, 1, 2, 3, 50, 2000].map(nextIn)).toEqual([250, 500, 1000, 1000, 1000, 1000]);
  });
});

describe("overview requests preview", () => {
  const rows = () => $$(".req-preview .req");
  const paths = () => rows().map((r) => r.querySelector(".log-msg")!.textContent);

  test("the latest requests on the Overview, live: new ones open a slot at the top", async () => {
    await select("notes");
    await select("shop");
    $('.tabs [data-tab="overview"]').click();
    await wait(80);
    const box = $(".req-preview");
    expect(box.hidden).toBe(false);
    expect(box.querySelector(".run-card-title")!.textContent).toBe("Requests");
    expect(box.querySelector(".run-card-count")!.textContent).toBe("live");
    // The first fill is what was there: no flash.
    expect(paths()).toEqual(["/login?next=%2F", "shop--docs.test/docs/intro", "/"]);
    expect(box.querySelector(".req-new")).toBeNull();
    // Rows aren't buttons: only the header opens the tab.
    expect(box.querySelector(".req button")).toBeNull();
    const first = rows()[0];
    const n = calls("requests_tail").length;
    w.mockRequestsTail = [w.mockRequest({ uri: "/new", status: 302 })];
    await wait(1600);
    expect(calls("requests_tail").length).toBeGreaterThan(n);
    expect(calls("requests_tail").at(-1)![1]).toEqual({
      site: "shop",
      filter: { status: null, method: null, query: "", assets: false },
      from: 1200,
    });
    expect(paths()[0]).toBe("/new");
    expect(rows()[0].classList.contains("req-new")).toBe(true);
    // The rows already there stay as they were, not drawn again.
    expect(rows()[1]).toBe(first);
    expect(first.classList.contains("req-new")).toBe(false);
    w.mockRequestsTail = Array.from({ length: 7 }, (_, i) => w.mockRequest({ uri: `/burst${i}` }));
    await wait(1600);
    expect(rows()).toHaveLength(6);
    expect(paths()[0]).toBe("/burst0");
  });

  test("a new row flashes once: shown again, it doesn't open and flash anew", async () => {
    const fresh = rows().filter((r) => r.classList.contains("req-new"));
    expect(fresh.length).toBeGreaterThan(0);
    // happy-dom runs no animations: their end by hand.
    const end = (name: string) => Object.assign(new Event("animationend"), { animationName: name });
    for (const r of fresh) r.dispatchEvent(end("req-slot"));
    expect(fresh[0].classList.contains("req-new")).toBe(true); // the flash still runs
    for (const r of fresh) r.dispatchEvent(end("req-flash"));
    $('.tabs [data-tab="git"]').click();
    $('.tabs [data-tab="overview"]').click();
    await wait(30);
    expect($(".req-preview .req-new")).toBeNull();
    expect(rows()[0]).toBe(fresh[0]); // the same row, not drawn again
  });

  test("a flash cut short by leaving the Overview doesn't play again", async () => {
    const r = rows()[0];
    r.classList.add("req-new");
    r.dispatchEvent(Object.assign(new Event("animationcancel"), { animationName: "req-flash" }));
    expect(r.classList.contains("req-new")).toBe(false);
  });

  test("a first read that failed is tried again when the Overview is shown next", async () => {
    w.mockFail = { requests_read: "permission denied" };
    try {
      await select("vuefinder");
      expect($(".req-preview .empty.error-text").textContent).toBe("permission denied");
    } finally {
      w.mockFail = null;
    }
    $('.tabs [data-tab="git"]').click();
    $('.tabs [data-tab="overview"]').click();
    await wait(30);
    expect($(".req-preview .empty")).toBeNull();
    expect(rows()).toHaveLength(3);
    await select("shop");
  });

  test("its header opens the Requests tab", async () => {
    const head = $(".req-preview .run-card-head");
    expect(head.tagName).toBe("BUTTON");
    head.click();
    await wait(80);
    expect($('.tabs [data-tab="requests"]').getAttribute("aria-selected")).toBe("true");
    $('.tabs [data-tab="overview"]').click();
    await wait(80);
  });

  test("no looks once the Overview isn't shown", async () => {
    $('.tabs [data-tab="git"]').click();
    await wait(80);
    const n = calls("requests_tail").length;
    await wait(1600);
    expect(calls("requests_tail").length).toBe(n);
    $('.tabs [data-tab="overview"]').click();
    await wait(80);
  });

  test("an app without a web address has none, and nothing polls", async () => {
    await select("notes");
    expect($(".req-preview").hidden).toBe(true);
    const n = calls("requests_tail").length;
    await wait(1600);
    expect(calls("requests_tail").length).toBe(n);
    await select("stack");
    expect($(".req-preview").hidden).toBe(true);
  });

  test("one poll across rapid app switches, none after leaving the Overview", async () => {
    const live = new Set<number>();
    let made = 0;
    const [set, clear] = [window.setInterval, window.clearInterval];
    w.setInterval = (fn: any, ms?: number, ...a: any[]) => {
      const h = set(fn, ms, ...a);
      if (fn?.name === "previewTick") {
        live.add(h);
        made++;
      }
      return h;
    };
    w.clearInterval = (h?: number) => {
      live.delete(h!);
      clear(h);
    };
    try {
      for (const n of ["shop", "vuefinder", "notes", "vuefinder", "shop"]) {
        $(`#list [data-name="${n}"]`).click();
        await wait(5);
      }
      await select("shop");
      expect(live.size).toBe(1);
      // The same app drawn again keeps its poll rather than starting it over.
      const before = made;
      $('.tabs [data-tab="overview"]').click();
      await select("shop");
      expect(made).toBe(before);
      expect(live.size).toBe(1);
      $('.tabs [data-tab="git"]').click();
      expect(live.size).toBe(0);
      $('.tabs [data-tab="overview"]').click();
      expect(live.size).toBe(1);
      await select("notes");
      expect(live.size).toBe(0);
    } finally {
      w.setInterval = set;
      w.clearInterval = clear;
    }
  });
});

describe("polls and races", () => {
  const entry = (message: string) => ({ time: "2026-10-17 10:00:00", env: "local", level: "error", message, context: null, trace: [] });

  test("a process's output opened directly is followed, new lines added to what is drawn", async () => {
    document.hasFocus = () => true;
    const logs = await import("../src/logs");
    await select("shop");
    logs.showLog("shop", "once:build");
    await wait(80);
    logs.follow(false); // ticks by hand below
    const term = $(".logs-term");
    const base = (await w.__TAURI__.core.invoke("log_text", { site: "shop", source: "once:build", from: 0 })).text;
    const first = term.firstElementChild;
    const n = calls("log_text").length;
    w.mockLogs = { "once:build": `${base}next http://shop.test/a\n` };
    await logs.followTick();
    w.mockLogs = { "once:build": `${base}next http://shop.test/a\nand more\n` };
    await logs.followTick();
    expect(calls("log_text").length).toBe(n + 2);
    expect(term.firstElementChild).toBe(first); // not drawn again
    // A block per tick: the last two are what each tick added.
    expect([...term.children].slice(-2).map((b) => b.textContent)).toEqual(["next http://shop.test/a", "and more"]);
    expect(term.textContent!.split("✓ built in 3.41s")).toHaveLength(2);
    expect(term.querySelector(".term-link")?.textContent).toBe("http://shop.test/a");
    delete w.mockLogs;
  });

  test("log_tail: one at a time, and an answer for a view changed meanwhile is dropped", async () => {
    const logs = await import("../src/logs");
    logs.showLog("shop", "laravel.log");
    await wait(80);
    logs.follow(false);
    const n = calls("log_tail").length;
    w.mockDelay = { log_tail: 60 };
    w.mockTail = [entry("tail once")];
    await Promise.all([logs.followTick(), logs.followTick(), logs.followTick()]);
    expect(calls("log_tail").length).toBe(n + 1);
    const rows = () => $$(".logs-list .log-msg").filter((m) => m.textContent === "tail once");
    expect(rows()).toHaveLength(1);
    expect(rows()[0].closest(".log")!.querySelector(".log-count")).toBeNull();
    w.mockTail = [entry("tail late")];
    const tick = logs.followTick();
    ($$(".logs-bar .seg button").find((b) => b.textContent === "Errors") as HTMLElement).click();
    await tick;
    await wait(80);
    w.mockDelay = {};
    expect($$(".logs-list .log-msg").filter((m) => m.textContent === "tail late")).toHaveLength(0);
    ($$(".logs-bar .seg button").find((b) => b.textContent === "All") as HTMLElement).click();
    await wait(80);
  });

  test("following keeps at most MAX_ENTRIES entries; Load older starts again from the newest page", async () => {
    const logs = await import("../src/logs");
    w.mockTail = Array.from({ length: logs.MAX_ENTRIES + 300 }, (_, i) => entry(`flood ${i}`));
    await logs.followTick();
    const shown = $$(".logs-list .log").reduce((n, li: any) => n + li.entries.length, 0);
    expect(shown).toBeLessThanOrEqual(logs.MAX_ENTRIES);
    expect(logs.lv.entries.length).toBeLessThanOrEqual(logs.MAX_ENTRIES);
    expect(logs.lv.shown).toBe(shown);
    expect($(".logs-more").hidden).toBe(false);
    const reads = calls("log_read").length;
    $(".logs-more").click();
    await wait(80);
    expect(calls("log_read").length).toBe(reads + 1);
    expect(logs.lv.trimmed).toBe(false);
  });

  test("Dev drops the lines over its cap in one removal", async () => {
    const { trimLines } = await import("../src/stream");
    const out = document.createElement("div");
    for (let i = 0; i < 600; i++) out.append(Object.assign(document.createElement("div"), { textContent: `l${i}` }));
    trimLines(out, 500);
    expect(out.childElementCount).toBe(500);
    expect(out.firstElementChild!.textContent).toBe("l100");
    trimLines(out, 500);
    expect(out.childElementCount).toBe(500);
  });

  test("a processes poll asked before an action doesn't undo the action's answer", async () => {
    const p = await import("../src/processes");
    const row = () => p.procCache.get("vuefinder")!.rows.find((r) => r.kind !== "site")!;
    const ov = w.mockOv.vuefinder;
    const r = ov.rows.find((x) => x.kind !== "site");
    const was = r.running;
    w.mockDelay = { processes: 60 };
    const poll = p.loadProcs("vuefinder");
    r.running = !was; // what the action does
    await p.loadProcs("vuefinder", "process_run", { name: r.id, action: was ? "stop" : "start" });
    r.running = was; // what the poll read before it
    await poll;
    w.mockDelay = {};
    expect(row().running).toBe(!was);
    await p.loadProcs("vuefinder"); // a poll asked after it does count
    expect(row().running).toBe(was);
  });

  test("a state poll asked before an action doesn't undo the action's snapshot", async () => {
    const app = await import("../src/app");
    const was = w.mockSnap.running;
    w.mockDelay = { state: 60 };
    const poll = app.call("state");
    w.mockSnap.running = !was;
    await app.call("app_run", { site: "shop", action: "start" });
    w.mockSnap.running = was;
    await poll;
    w.mockDelay = {};
    expect(app.snap.running).toBe(!was);
    await app.call("state");
    expect(app.snap.running).toBe(was);
  });

  test("the error banner stays until its owner clears it, or it is dismissed", async () => {
    const app = await import("../src/app");
    w.mockSnap.error = "Caddy failed to start";
    w.mockDelay = { services: 50 };
    const services = w.loadServices(); // answers after the state
    await app.call("state");
    await services;
    w.mockDelay = {};
    expect($("#error").hidden).toBe(false);
    expect($("#error-text").textContent).toBe("Caddy failed to start");
    w.mockSnap.error = null;
    await app.call("state");
    expect($("#error").hidden).toBe(true);
    app.showError("Push failed");
    await w.loadServices();
    await app.call("state");
    expect($("#error-text").textContent).toBe("Push failed");
    $("#error-close").click();
    expect($("#error").hidden).toBe(true);
  });
});

describe("packages", () => {
  const pins = () =>
    $$(".pkg-pin").map((c) => `${c.querySelector(".pkg-pin-name")!.textContent} ${c.querySelector(".pkg-pin-ver")!.textContent}`);
  const tile = (kind: string) =>
    [...$(`.pkg-tile-${kind}`).querySelectorAll(".pkg-tile-big, .pkg-tile-sub")].map((x) => x.textContent).join(" / ");

  test("the tiles: the framework with the platform, nothing checked yet; the key packages without the platform", async () => {
    $('.tabs [data-tab="packages"]').click();
    await wait(80);
    expect(tile("app")).toBe("Laravel 11.36.1 / PHP ^8.2 / Node >=20");
    expect(tile("updates")).toBe("Updates not checked");
    expect(tile("security")).toBe("Security not checked");
    expect($(".pkg-pins-sec h3").textContent).toBe("Key packages");
    expect($(".pkg-pin-add").textContent).toBe("Add");
    expect($(".pkg-pin-add svg")).not.toBeNull();
    expect(pins()).toEqual(["Laravel 11.36.1", "Livewire 3.5.18", "Tailwind 3.4.17", "Vite 6.0.6"]);
    // No list, no search, no Outdated · All: the tiles, the two checks and the key packages.
    expect($$(".pkg-list, .pkg-search, .pkg-tools")).toHaveLength(0);
    expect($$(".pkg-pin-reset")).toHaveLength(0);
    ($('.pkg-pin [aria-label="Unpin Livewire"]') as HTMLElement).click();
    await wait(80);
    expect(calls("set_packages_pinned").at(-1)![1]).toEqual({
      site: "shop",
      pins: ["laravel/framework", "tailwindcss", "vite", "PHP", "Node"],
    });
    expect(pins()).toHaveLength(3);
    $(".pkg-pin-reset").click();
    await wait(80);
    expect(calls("set_packages_pinned").at(-1)![1]).toEqual({ site: "shop", pins: null });
    expect(pins()).toHaveLength(4);
    expect($$(".pkg-pin-reset")).toHaveLength(0);
  });

  test("+ searches every installed package, the lock file's too, and pins the pick", async () => {
    $(".pkg-pin-add").click();
    const q = $(".pkg-pin-pop input") as HTMLInputElement;
    expect(document.activeElement).toBe(q);
    expect(q.getAttribute("role")).toBe("combobox");
    q.value = "symf";
    q.dispatchEvent(new Event("input"));
    expect($$(".pkg-pin-pop [role=option] .pkg-opt-name").map((o) => o.textContent)).toEqual(["symfony/console"]);
    // Pinned ones aren't offered again.
    q.value = "laravel/fr";
    q.dispatchEvent(new Event("input"));
    expect($$(".pkg-pin-pop [role=option]")).toHaveLength(0);
    q.value = "guzzle";
    q.dispatchEvent(new Event("input"));
    q.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    await wait(80);
    expect(calls("set_packages_pinned").at(-1)![1].pins.at(-1)).toBe("guzzlehttp/guzzle");
    expect($$(".pkg-pin-pop")).toHaveLength(0);
    expect(pins().at(-1)).toBe("guzzlehttp/guzzle 7.9.2");
    expect($$(".pkg-pin-reset")).toHaveLength(1);
    $(".pkg-pin-reset").click();
    await wait(80);
  });

  const card = (eco: string) => $(`.pkg-mgr[data-eco="${eco}"]`);
  const sheet = () => $(".pkg-sheet") as HTMLDialogElement;

  test("a row per manager in one box, nothing found until a check runs; Check for updates fills the tile and each row's line", async () => {
    expect(calls("package_updates")).toHaveLength(0);
    expect($$(".pkg-checkbar button").map((b) => b.textContent)).toEqual(["Check for updates", "Check security"]);
    expect($(".pkg-mgrs-sec h3").textContent).toBe("Package managers");
    expect($$(".pkg-mgrs .pkg-mgr-name").map((n) => `${n.textContent} (${n.title})`)).toEqual([
      "Composer (composer.json · composer 2.8.4)",
      "pnpm (package.json · pnpm 9.15.0)",
    ]);
    expect($$(".pkg-mgr .pkg-sum").map((s) => s.textContent)).toEqual(["vendor/ installed", "node_modules installed"]);
    expect($$(".pkg-mgr :is(dl, .pkg-view, .pkg-foot, .pkg-missing)")).toHaveLength(0);
    expect($$(".pkg-mgr .pkg-install").map((b) => b.title)).toEqual(["composer install", "pnpm install"]);
    $(".pkg-check-outdated").click();
    expect($(".pkg-check-outdated").textContent).toBe("Checking…");
    await wait(80);
    expect(calls("package_updates")).toHaveLength(1);
    expect(tile("updates")).toBe("7 updates / 3 major / checked just now");
    expect($(".pkg-tile-updates").tagName).toBe("BUTTON");
    expect(JSON.parse(localStorage.getItem("pkgUpdates:shop")!).list).toHaveLength(7);
    // The sections say how many, the rows are in the window.
    expect($$(".pkg-mgr dl")).toHaveLength(0);
    expect(card("composer").querySelector(".pkg-sum")!.textContent).toBe("vendor/ installed · 4 updatesView");
    expect(card("npm").querySelector(".pkg-sum")!.textContent).toBe("node_modules installed · 3 updatesView");
    const view = card("composer").querySelector(".pkg-view") as HTMLElement;
    view.click();
    expect(sheet().open).toBe(true);
    expect($("#pkg-sheet-title").textContent).toBe("Composer — 4 updates");
    expect(document.activeElement).toBe($(".pkg-sheet-body"));
    const rows = [...sheet().querySelectorAll(".pkg-list .row")];
    expect(rows).toHaveLength(4);
    const fw = rows.find((r) => r.querySelector("a")?.textContent === "laravel/framework")!;
    expect(fw.querySelector(".pkg-ver")?.textContent).toBe("11.36.1→12.4.0major");
    // Its foot: check again, and update this manager after a question there.
    const foot = () => $$(".pkg-sheet-acts > *").map((b) => b.textContent);
    expect(foot()).toEqual(["Check again", "", "Update…", "Close"]);
    $(".pkg-sheet-up").click();
    expect(foot()).toEqual(["Run composer update? The lock file changes.", "Cancel", "Update"]);
    expect(document.activeElement).toBe($(".pkg-sheet-update"));
    $$(".pkg-sheet-acts button")[0].click();
    expect(foot()).toEqual(["Check again", "", "Update…", "Close"]);
    $(".pkg-sheet-close").click();
    await wait(10);
    expect(sheet().open).toBe(false);
    expect(document.activeElement).toBe(card("composer").querySelector(".pkg-view"));
    // The tile: every manager's updates, under their names.
    $(".pkg-tile-updates").click();
    expect($("#pkg-sheet-title").textContent).toBe("7 updates");
    expect($$(".pkg-sheet-body h3").map((h) => h.textContent)).toEqual(["Composer", "pnpm"]);
    expect(sheet().querySelectorAll(".pkg-list .row")).toHaveLength(7);
    expect(foot()).toEqual(["Check again", "", "Update Composer…", "Update pnpm…", "Close"]);
    // A check that ends while it's open shows in it at once.
    const before = w.mockUpdates;
    w.mockUpdates = before.filter((x: any) => x.ecosystem === "npm");
    $(".pkg-check-outdated").click();
    await wait(80);
    expect($("#pkg-sheet-title").textContent).toBe("3 updates");
    expect($$(".pkg-sheet-body h3").map((h) => h.textContent)).toEqual(["pnpm"]);
    expect(card("composer").querySelector(".pkg-sum")!.textContent).toBe("vendor/ installed · up to date");
    // ...and one that finds nothing closes it.
    w.mockUpdates = [];
    $(".pkg-check-outdated").click();
    await wait(80);
    expect(sheet().open).toBe(false);
    w.mockUpdates = before;
    $(".pkg-check-outdated").click();
    await wait(80);
    $('.tabs [data-tab="logs"]').click();
    $('.tabs [data-tab="packages"]').click();
    await wait(80);
    expect(calls("package_updates")).toHaveLength(4);
  });

  test("a saved check comes back after a restart", async () => {
    const { pkgUpdates, drawPackages } = await import("../src/packages");
    pkgUpdates.clear();
    drawPackages("shop");
    expect(tile("updates")).toBe("7 updates / 3 major / checked just now");
    expect(card("composer").querySelector(".pkg-sum")!.textContent).toBe("vendor/ installed · 4 updatesView");
    expect(calls("package_updates")).toHaveLength(4);
  });

  test("Check security audits each manager: the tile counts, advisories first in the window; a failure in its section", async () => {
    $(".pkg-check-security").click();
    expect($(".pkg-check-security").textContent).toBe("Checking…");
    await wait(80);
    expect(calls("package_audit").map(([, a]) => a.ecosystem)).toEqual(["composer", "npm"]);
    expect(tile("security")).toBe("1 advisory / high / checked just now");
    expect($(".pkg-tile-security .pkg-tile-big").classList.contains("bad")).toBe(true);
    const sum = card("composer").querySelector(".pkg-sum")!;
    expect(sum.textContent).toBe("vendor/ installed · 4 updates · 1 security advisoryView");
    expect(sum.querySelector(".pkg-sum-adv b")!.textContent).toBe("1");
    // View stays with the last piece, so it never wraps onto a line alone.
    expect(sum.querySelector(".pkg-tie")!.textContent).toBe("1 security advisoryView");
    expect(card("npm").querySelector(".pkg-error")!.textContent).toBe("pnpm audit failed: request to registry timed out");
    expect(card("npm").querySelector(".pkg-sum")!.textContent).toBe("node_modules installed · 3 updatesView");
    expect(card("composer").querySelector(".pkg-error")).toBeNull();
    (card("composer").querySelector(".pkg-view") as HTMLElement).click();
    expect($("#pkg-sheet-title").textContent).toBe("Composer — 4 updates, 1 advisory");
    const found = sheet().querySelector(".pkg-found")!;
    expect([...found.children].map((d) => d.className)).toEqual(["pkg-adv-list", "pkg-list updates"]);
    $(".pkg-sheet-close").click();
    await wait(10);
    // The Security tile: the advisories only.
    expect($(".pkg-tile-security").tagName).toBe("BUTTON");
    $(".pkg-tile-security").click();
    expect($("#pkg-sheet-title").textContent).toBe("1 advisory");
    expect(sheet().querySelectorAll(".pkg-list")).toHaveLength(0);
    const adv = sheet().querySelector(".pkg-advisory")!;
    expect(adv.querySelector(".pkg-sev")!.textContent).toBe("high");
    expect(adv.querySelector("a")!.textContent).toBe("Noncanonical host can bypass host-based checks");
    expect(adv.textContent).toContain("guzzlehttp/guzzle 7.9.2");
    expect(adv.textContent).toContain("CVE-2026-69246");
    expect(adv.textContent).toContain(">=7.0.0,<7.9.3");
    expect(adv.textContent).toContain("fixed in 7.9.3");
    (adv.querySelector("a") as HTMLElement).click();
    await wait(30);
    expect(calls("open_url").at(-1)![1].url).toBe("https://github.com/advisories/GHSA-v5mv-p594-2x33");
    $(".pkg-sheet-close").click();
    await wait(10);
    expect(document.activeElement).toBe($(".pkg-tile-security"));
  });

  test("Install runs at once, Update asks in a bubble at its button; either opens its output in a window, then the packages are read again", async () => {
    const acts = (eco: string) => card(eco).querySelector(".pkg-acts")!;
    const act = (eco: string, text: string) => [...card(eco).querySelectorAll("button")].find((b) => b.textContent === text) as HTMLElement;
    const log = () => $(".pkg-log-sheet") as HTMLDialogElement;
    const status = () => $(".pkg-log-status").textContent;
    expect($$(".pkg-mgr > .pkg-acts").map((l) => l.textContent)).toEqual([
      "Install packagesUpdate packages…",
      "Install packagesUpdate packages…",
    ]);
    const bubble = () => $(".pop.pkg-ask") as HTMLElement | null;
    const inBubble = (text: string) => [...bubble()!.querySelectorAll("button")].find((b) => b.textContent === text) as HTMLElement;
    act("composer", "Update packages…").click();
    expect(bubble()!.textContent).toContain("Run composer update?");
    expect(acts("composer").textContent).toBe("Install packagesUpdate packages…");
    expect(document.activeElement!.textContent).toBe("Update");
    inBubble("Cancel").click();
    expect(bubble()).toBeNull();
    expect(calls("package_run")).toHaveLength(0);
    act("composer", "Update packages…").click();
    inBubble("Update").click();
    expect(bubble()).toBeNull();
    // The window opens at once, its output read once the run started.
    expect(log().open).toBe(true);
    expect($("#pkg-log-title").textContent).toBe("composer update");
    await wait(300);
    expect(calls("package_run").at(-1)![1]).toEqual({ site: "shop", id: "pkg-composer-update" });
    expect(calls("log_text").some(([, a]) => a.source === "once:pkg-composer-update")).toBe(true);
    expect($(".pkg-log").textContent).toContain("> composer update\nLoading composer repositories");
    expect(status()).toBe("Running…");
    expect(document.activeElement).toBe($(".pkg-log"));
    // Closing it leaves the run going; the row's Output opens it again.
    $(".pkg-log-close").click();
    expect(log().open).toBe(false);
    expect(acts("composer").textContent).toBe("Running composer update…Output");
    (acts("composer").querySelector(".pkg-output") as HTMLElement).click();
    expect(log().open).toBe(true);
    await wait(100);
    expect($(".pkg-log").textContent).toContain("Loading composer repositories");
    const reads = calls("packages").length;
    const checks = calls("package_updates").length;
    w.mockPackageExit({ code: 1, at: 1 });
    await wait(80);
    expect(status()).toBe("Failed (exit code 1)");
    expect($(".pkg-log-status").classList.contains("bad")).toBe(true);
    $(".pkg-log-close").click();
    const failed = card("composer").querySelector(".pkg-ran")!;
    expect(failed.textContent).toBe("composer update failed (exit code 1). Output");
    expect(failed.classList.contains("pkg-error")).toBe(true);
    expect(acts("composer").textContent).toBe("Install packagesUpdate packages…");
    // The list is read again and, checked before, the outdated ones too.
    expect(calls("packages").length).toBeGreaterThan(reads);
    expect(calls("package_updates")).toHaveLength(checks + 1);

    act("npm", "Install packages").click();
    expect($("#pkg-log-title").textContent).toBe("pnpm install");
    await wait(30);
    expect(calls("package_run").at(-1)![1].id).toBe("pkg-js-install");
    $(".pkg-log-close").click();
    expect(acts("npm").textContent).toBe("Running pnpm install…Output");
    w.mockPackageExit({ code: 0, at: 2 });
    await wait(80);
    const done = card("npm").querySelector(".pkg-ran")!;
    expect(done.textContent).toBe("pnpm install finished. Output");
    expect(done.classList.contains("ok")).toBe(true);
    (done.querySelector(".pkg-output") as HTMLElement).click();
    expect(log().open).toBe(true);
    expect(status()).toBe("Finished");
    // Show in Dev: Dev, at the run, which Run ▾ doesn't offer.
    $(".pkg-log-dev").click();
    expect(log().open).toBe(false);
    await wait(30);
    expect($('.tabs [data-tab="dev"]').getAttribute("aria-selected")).toBe("true");
    expect($('.dev-item[data-key="once:pkg-js-install"]').getAttribute("aria-selected")).toBe("true");
    expect(document.querySelector('.dev-item[data-key="once:pkg-composer-update"]')).not.toBeNull();
    w.mockOv.shop.commands = w.mockOv.shop.commands.filter((c: any) => c.source !== "Packages");
    $('.tabs [data-tab="packages"]').click();
    await wait(30);
  });

  test("an npm app offers pnpm at the bottom of its row, asked in a bubble first", async () => {
    expect(card("npm").querySelector(".pkg-foot")).toBeNull();
    w.mockPackages.ecosystems[1].lock = "package-lock.json";
    await w.renderPackages({ name: "shop" });
    const foot = () => card("npm").querySelector(".pkg-foot")!;
    expect(foot().textContent).toBe("pnpm is faster and saves disk space.Switch…");
    (foot().querySelector(".pkg-switch") as HTMLElement).click();
    const pop = $(".pop.pkg-ask");
    expect(pop.textContent).toBe(
      "Replace package-lock.json with pnpm-lock.yaml and install node_modules again? Test the app afterwards.CancelSwitch",
    );
    (pop.querySelector(".primary") as HTMLElement).click();
    expect(foot().textContent).toBe("Switching to pnpm…");
    await wait(80);
    expect(calls("switch_to_pnpm").at(-1)![1]).toEqual({ site: "shop" });
    expect(foot().textContent).toBe("Switched to pnpm: package-lock.json is gone and node_modules was installed again. Test the app.");
    expect(foot().querySelector(".pkg-switch")).toBeNull();
  });

  test("Cargo and Go apps offer Check security too, which asks for an audit of each", async () => {
    const pkgs = w.mockPackages;
    const eco = (id: string, label: string, lock: string, name: string) => ({
      id,
      label,
      manager: null,
      lock,
      facts: [],
      installed: null,
      packages: [{ name, constraint: "1", version: "1.0.0", dev: false }],
      locked: [],
      scripts: [],
    });
    try {
      w.mockPackages = {
        ...pkgs,
        ecosystems: [eco("cargo", "Cargo", "Cargo.lock", "serde"), eco("go", "Go", "go.mod", "golang.org/x/text")],
      };
      await w.renderPackages({ name: "shop" });
      expect($$(".pkg-checkbar button").map((b) => b.textContent)).toEqual(["Check for updates", "Check security"]);
      const before = calls("package_audit").length;
      $(".pkg-check-security").click();
      await wait(80);
      expect(
        calls("package_audit")
          .slice(before)
          .map(([, a]) => a.ecosystem),
      ).toEqual(["cargo", "go"]);
    } finally {
      w.mockPackages = pkgs;
      await w.renderPackages({ name: "shop" });
    }
  });

  test("a manager with nothing installed says so, and Install is the stronger button", async () => {
    expect($$(".pkg-mgr .pkg-install").map((b) => b.className)).toEqual(["pkg-btn pkg-install", "pkg-btn pkg-install"]);
    await select("vuefinder");
    $('.tabs [data-tab="packages"]').click();
    await wait(80);
    expect(card("npm").querySelector(".pkg-missing")!.textContent).toBe("node_modules not installed");
    // The first tile names what the app was detected as (Vite), not the first framework found.
    expect($(".pkg-tile-app .pkg-tile-big").textContent).toBe("Vite 6.0.6");
    expect(card("npm").querySelector(".pkg-install")!.className).toBe("pkg-btn primary pkg-install");
    expect(card("npm").querySelector(".pkg-update")!.className).toBe("pkg-btn pkg-update");
    await select("shop");
    $('.tabs [data-tab="packages"]').click();
    await wait(80);
  });
});

describe("new application", () => {
  afterEach(() => vi.useRealTimers());
  const openSheet = async () => {
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "n", metaKey: true, bubbles: true }));
    await wait(60);
  };
  const kinds = () => $$("#new-kinds .kind-item");
  const chosenKind = () => $('#new-kinds [aria-selected="true"]')?.dataset.kind;
  const pick = async (kind: string) => {
    kinds()
      .find((k) => k.dataset.kind === kind)!
      .click();
    await wait();
  };
  const key = async (k: string) => {
    $("#new-kinds").dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }));
    await wait(40);
  };
  const fill = (name: string) => {
    const input = $("#new-name") as HTMLInputElement;
    input.value = name;
    input.dispatchEvent(new Event("input"));
  };
  const submit = () => $("#new-form").dispatchEvent(new Event("submit", { cancelable: true }));
  const steps = () => $$("#new-steps .new-step").map((s) => `${s.textContent}:${s.className.split(" ")[1]}`);

  test("templates are grouped by language, each with a monochrome glyph; a click only chooses", async () => {
    localStorage.setItem("newKind", "laravel");
    await openSheet();
    expect($("#new-app").hasAttribute("open")).toBe(true);
    expect($$("#new-kinds .kind-head").map((h) => h.textContent)).toEqual(["PHP", "JavaScript", "Python", "Other"]);
    expect(kinds()).toHaveLength(16);
    for (const k of kinds()) {
      expect(k.querySelector(".kind-icon svg")).not.toBeNull();
      expect(k.querySelector(".kind-icon")!.innerHTML).toContain("currentColor");
      expect(k.querySelector(".kind-about")!.textContent).not.toBe("");
    }
    expect(chosenKind()).toBe("laravel");
    const created = calls("create_app").length;
    await pick("vite");
    expect(chosenKind()).toBe("vite");
    expect(calls("create_app")).toHaveLength(created);
    $("#new-cancel").click();
  });

  test("arrows move the choice, Enter creates", async () => {
    await openSheet();
    await pick("laravel");
    await key("ArrowDown");
    expect(chosenKind()).toBe("statamic");
    await key("ArrowRight");
    expect(chosenKind()).toBe("symfony");
    await key("ArrowUp");
    await key("ArrowLeft");
    expect(chosenKind()).toBe("laravel");
    fill("my-app");
    await key("Enter");
    await wait(80);
    expect(calls("create_app").at(-1)![1]).toMatchObject({
      kind: "laravel",
      name: "my-app",
      parent: "/Users/x/Sites",
      columns: 100,
      lines: 30,
    });
    $("#new-done").click();
  });

  test("the search has focus, filters templates by name and line, hides empty groups, and Esc clears it before closing", async () => {
    await openSheet();
    const search = $("#new-search") as HTMLInputElement;
    expect(document.activeElement).toBe(search);
    // A browser cancels a key whose `onkeydown` returns false, so nothing could be typed;
    // happy-dom ignores the return value, so it is asked of the handler itself.
    for (const key of ["a", " ", "Backspace"]) {
      const e = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
      expect(search.onkeydown!.call(search, e)).not.toBe(false);
      expect(e.defaultPrevented).toBe(false);
    }
    const type = (q: string) => {
      search.value = q;
      search.dispatchEvent(new Event("input"));
    };
    const shown = () =>
      kinds()
        .filter((k) => !k.hidden)
        .map((k) => k.dataset.kind);
    const groups = () => $$("#new-kinds .kind-group:not([hidden]) .kind-head").map((h) => h.textContent);
    type("server rendering");
    expect(shown()).toEqual(["next", "nuxt"]);
    expect(groups()).toEqual(["JavaScript"]);
    expect(chosenKind()).toBe("next");
    search.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    expect(chosenKind()).toBe("nuxt");
    await key("ArrowDown");
    expect(chosenKind()).toBe("nuxt"); // the last one shown
    await key("ArrowUp");
    expect(chosenKind()).toBe("next");
    type("FLASK");
    expect(shown()).toEqual(["flask"]);
    expect(chosenKind()).toBe("flask");
    type("zzz");
    expect(shown()).toEqual([]);
    expect($(".kind-none").hidden).toBe(false);
    search.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    expect(search.value).toBe("");
    expect(shown()).toHaveLength(16);
    expect($(".kind-none").hidden).toBe(true);
    expect($("#new-app").hasAttribute("open")).toBe(true);
    $("#new-cancel").click();
  });

  test("no name typed: Create makes the my-app its address already shows", async () => {
    await openSheet();
    await pick("laravel");
    fill("");
    expect($("#new-url").textContent).toBe("Its address: my-app.test");
    // Refused, so the sheet stays on the form: only the name sent is looked at.
    w.mockCreateFail = "A folder named my-app is already in /Users/x/Sites";
    try {
      ($("#new-form") as HTMLFormElement).requestSubmit();
      await wait(80);
    } finally {
      w.mockCreateFail = null;
    }
    expect(calls("create_app").at(-1)![1]).toMatchObject({ kind: "laravel", name: "my-app" });
    $("#new-cancel").click();
  });

  test("with a my-app already there, the name it offers is the next free one", async () => {
    w.mockSnap.sites.push(w.mockSite("my-app", "go"), w.mockSite("my-app-2", "rust"));
    const { call } = await import("../src/app");
    try {
      await call("state");
      await openSheet();
      expect(($("#new-name") as HTMLInputElement).placeholder).toBe("my-app-3");
      expect($("#new-url").textContent).toBe("Its address: my-app-3.test");
      $("#new-cancel").click();
    } finally {
      w.mockSnap.sites.splice(-2);
      await call("state");
      // A second ⌘N within 300 ms is a held key's repeat (`runAction`): the next test's.
      await wait(300);
    }
  });

  test("the address follows the typed name and the configured TLD", async () => {
    await openSheet();
    expect($("#new-url").textContent).toBe("Its address: my-app.test");
    fill("Shop Front");
    expect(($("#new-name") as HTMLInputElement).value).toBe("shop-front");
    expect($("#new-url").textContent).toBe("Its address: shop-front.test");
    expect($("#new-url .new-addr").textContent).toBe("shop-front.test");
    $("#new-cancel").click();
  });

  test("Options show the chosen template's choices, always open, remembered per template", async () => {
    await openSheet();
    await pick("laravel");
    const { summary } = await import("../src/newapp");
    expect($("#new-options .opt-panel")).not.toBeNull(); // no disclosure: always shown
    expect(summary()).toBe("No starter kit · SQLite · npm · PHP 8.4 · Git · HTTPS");
    const keys = () => $$("#new-opts [data-key]").map((x) => x.dataset.key);
    expect(keys()).toEqual(["kit", "db", "js", "php", "git", "https"]);
    const kit = $('#new-opts select[data-key="kit"]') as HTMLSelectElement;
    kit.value = "livewire";
    kit.dispatchEvent(new Event("change"));
    expect(summary()).toBe("Livewire · SQLite · npm · PHP 8.4 · Git · HTTPS");

    await pick("next");
    expect(keys()).toEqual(["js", "node", "ts", "tailwind", "git", "https"]);
    const tw = $('#new-opts input[data-key="tailwind"]') as HTMLInputElement;
    tw.checked = false;
    tw.dispatchEvent(new Event("change"));
    expect(summary()).toBe("TypeScript · npm · Node 24 · Git · HTTPS");

    await pick("flask");
    expect(keys()).toEqual(["git", "https"]);

    await pick("laravel");
    expect(summary()).toContain("Livewire");
    fill("kit-app");
    submit();
    await wait(80);
    expect(calls("create_app").at(-1)![1].options).toEqual({
      kit: "livewire",
      db: "sqlite",
      js: "npm",
      php: "8.4",
      git: "on",
      https: "on",
    });
    $("#new-done").click();
    localStorage.removeItem("newOpts:laravel");
  });

  test("HTTPS sits next to Git, starts from the Settings default each time, and is sent with the options", async () => {
    w.mockHttpsDefault = false;
    const { summary } = await import("../src/newapp");
    await openSheet();
    await pick("flask");
    const https = $('#new-opts input[data-key="https"]') as HTMLInputElement;
    expect(https.closest(".opt-checks")!.textContent).toBe("GitHTTPS");
    expect(https.checked).toBe(false);
    expect(summary()).toBe("Git");
    https.checked = true;
    https.dispatchEvent(new Event("change"));
    expect(summary()).toBe("Git · HTTPS");
    await pick("go");
    await pick("flask");
    expect(($('#new-opts input[data-key="https"]') as HTMLInputElement).checked).toBe(false); // not remembered
    w.mockHttpsDefault = true;
    await pick("go");
    expect(($('#new-opts input[data-key="https"]') as HTMLInputElement).checked).toBe(true);
    expect($("#new-opts .opt-panel .opt-checks")).not.toBeNull();
    fill("api");
    submit();
    await wait(80);
    expect(calls("create_app").at(-1)![1].options).toEqual({ git: "on", https: "on" });
    $("#new-done").click();
    localStorage.removeItem("newOpts:flask");
  });

  test("Create turns the sheet into the creation: steps tick, the log is colored, then ready, and Open selects the app", async () => {
    await openSheet();
    await pick("laravel");
    fill("notes");
    w.mockCreateLog =
      "==> Download\n\u001b[32m  - Installing laravel/laravel\u001b[39m\n" +
      // Composer 2.11's create-project warns about its own setting: not shown.
      '\u001b[30;43mIgnoring the "home" config set in the root package, use the COMPOSER_HOME env var to change it.\u001b[39;49m\r\n' +
      "==> PHP dependencies\n" +
      // create-project's skeleton has no lock file, as every new app: not shown either.
      "\u001b[30;43mNo composer.lock file present. Updating dependencies to latest instead of installing from lock file. See https://getcomposer.org/install for more information.\u001b[39;49m\r\n" +
      "Progress 10%\rProgress 90%\n";
    w.mockDelay = { create_app: 900 };
    submit();
    await wait(450);
    expect($("#new-form").hidden).toBe(true);
    expect($("#new-progress").hidden).toBe(false);
    expect($("#new-progress-title").textContent).toBe("Creating notes…");
    expect($("#new-state .spin-dot")).not.toBeNull();
    expect(steps()).toEqual(["Download:done", "PHP dependencies:now", "JS dependencies:todo", "Set up:todo"]);
    expect($("#new-progress .new-out .ansi2")?.textContent).toContain("Installing laravel/laravel");
    expect($("#new-progress .new-out").textContent).not.toContain("Progress 10%");
    expect($("#new-progress .new-out").textContent).not.toContain("COMPOSER_HOME");
    expect($("#new-progress .new-out").textContent).not.toContain("composer.lock");
    expect(($("#new-done") as HTMLButtonElement).disabled).toBe(true);

    w.mockCreateLog += "==> JS dependencies\n==> Set up\nDone\n";
    await wait(650);
    w.mockDelay = {};
    expect($("#new-progress-title").textContent).toBe("notes is ready");
    expect($("#new-state").classList.contains("ok")).toBe(true);
    expect(steps().every((s) => s.endsWith(":done"))).toBe(true);
    expect($("#new-done").textContent).toBe("Open in Browser");
    expect($("#new-reveal").hidden).toBe(true);
    await select("shop");
    $("#new-done").click();
    await wait();
    expect($("#new-app").hasAttribute("open")).toBe(false);
    expect($('#list [data-name="notes"]').getAttribute("aria-current")).toBe("true");
    // Open in Browser does what it says, and selects the app too.
    expect(calls("open").at(-1)![1]).toEqual({ site: "notes", target: "browser" });
  });

  test("a step skipped for want of Node.js is grey and says so, not ticked", async () => {
    await openSheet();
    await pick("laravel");
    fill("notes");
    w.mockCreateLog =
      "==> Download\n==> PHP dependencies\n==> JS dependencies\nSkipped: install Node.js in Settings › Node.js, then start the app\n==> Set up\nDone\n";
    submit();
    await wait(450);
    expect($("#new-progress-title").textContent).toBe("notes is ready");
    expect(steps()).toEqual(["Download:done", "PHP dependencies:done", "JS dependencies skipped:skip", "Set up:done"]);
    expect($(".new-step.skip")!.title).toBe("install Node.js in Settings › Node.js, then start the app");
    $("#new-done").click();
  });

  test("a Go app's sheet says Starting while it builds, then ready; a failed build says so and Show selects it", async () => {
    const states = w.mockSnap.app_states;
    const head = () => $("#new-progress-title").textContent;
    await openSheet();
    await pick("go");
    fill("notes");
    states.notes = "starting";
    submit();
    await wait(450);
    expect(head()).toBe("Starting notes…");
    expect($("#new-state .spin-dot")).not.toBeNull();
    expect(($("#new-done") as HTMLButtonElement).disabled).toBe(false);
    states.notes = "running";
    await wait(1700);
    expect(head()).toBe("notes is ready");
    expect($("#new-state").classList.contains("ok")).toBe(true);
    $("#new-done").click();
    await openSheet();
    await pick("rust");
    fill("notes");
    states.notes = "starting";
    submit();
    await wait(450);
    expect(head()).toBe("Starting notes…");
    states.notes = "crashed";
    await wait(1700);
    expect(head()).toBe("notes failed to start");
    expect($("#new-state").classList.contains("bad")).toBe(true);
    expect($("#new-done").textContent).toBe("Show");
    delete states.notes;
  });

  test("the new app's sidebar dot follows its start, whichever check reads it first", async () => {
    const states = w.mockSnap.app_states;
    const head = () => $("#new-progress-title").textContent;
    const badge = () => $('#list [data-name="notes"] .run-badge')?.className;
    const { checkStarting } = await import("../src/app");
    const create = async (kind: string) => {
      await openSheet();
      await pick(kind);
      fill("notes");
      states.notes = "starting";
      submit();
      await wait(450);
      expect(head()).toBe("Starting notes…");
      expect(badge()).toBe("run-badge warm");
    };
    // A window that can't be seen: the list's own check skips its turns, so the sheet's reads it.
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    try {
      await create("go");
      states.notes = "running";
      await wait(1700);
      expect(head()).toBe("notes is ready");
      expect(badge()).toBe("run-badge on");
      $("#new-done").click();
      await create("rust");
      states.notes = "crashed";
      await wait(1700);
      expect(head()).toBe("notes failed to start");
      expect(badge()).toBe("run-badge bad");
      $("#new-done").click();
    } finally {
      hidden.mockRestore();
    }
    // The list's check reads it first: the sheet's then finds it as drawn.
    await create("go");
    states.notes = "running";
    await checkStarting();
    expect(badge()).toBe("run-badge on");
    await wait(1700);
    expect(head()).toBe("notes is ready");
    expect(badge()).toBe("run-badge on");
    $("#new-done").click();
    delete states.notes;
  }, 15_000);

  test("back on the form for the next app, the sheet stops following the last one", async () => {
    const states = w.mockSnap.app_states;
    const head = () => $("#new-progress-title").textContent;
    await openSheet();
    await pick("go");
    fill("notes");
    states.notes = "starting";
    submit();
    await wait(450);
    expect(head()).toBe("Starting notes…");
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true); // the list's check off
    try {
      ($("#new-app") as HTMLDialogElement).close();
      await openSheet();
      expect($("#new-progress").hidden).toBe(true);
      const asked = calls("run_states").length;
      states.notes = "running";
      await wait(1700);
      expect(calls("run_states").length).toBe(asked);
      expect(head()).toBe("Starting notes…");
    } finally {
      hidden.mockRestore();
    }
    $("#new-cancel").click();
    delete states.notes;
  });

  test("a Node.js app's page says it isn't running until it is: Show while it starts, then Open in Browser", async () => {
    const states = w.mockSnap.app_states;
    await openSheet();
    await pick("node");
    fill("notes");
    states.notes = "starting";
    submit();
    await wait(450);
    expect($("#new-progress-title").textContent).toBe("Starting notes…");
    expect($("#new-done").textContent).toBe("Show");
    states.notes = "running";
    await wait(1700);
    expect($("#new-progress-title").textContent).toBe("notes is ready");
    expect($("#new-done").textContent).toBe("Open in Browser");
    $("#new-done").click();
    await wait();
    expect(calls("open").at(-1)![1]).toEqual({ site: "notes", target: "browser" });
    delete states.notes;
  });

  test("a process app whose state never appears is created after 10 s, and one that vanishes at once", async () => {
    const head = () => $("#new-progress-title").textContent;
    const now = Date.now();
    await openSheet();
    await pick("go");
    fill("notes");
    delete w.mockSnap.app_states.notes;
    submit();
    await wait(450);
    expect(head()).toBe("Starting notes…");
    const clock = vi.spyOn(Date, "now").mockReturnValue(now + 11_000);
    await wait(1700);
    clock.mockRestore();
    expect(head()).toBe("Created notes");
    expect($("#new-state").classList.contains("ok")).toBe(true);
    $("#new-done").click();
    await openSheet();
    await pick("go");
    fill("notes");
    w.mockSnap.app_states.notes = "starting";
    submit();
    await wait(450);
    delete w.mockSnap.app_states.notes;
    await wait(1700);
    expect(head()).toBe("Created notes");
  });

  test("a static app's sheet says ready at once", async () => {
    await openSheet();
    await pick("static");
    fill("notes");
    submit();
    await wait(450);
    expect($("#new-progress-title").textContent).toBe("notes is ready");
  });

  test("a failure shows ✕, highlights the error in the log, and offers Close and Show Log in Finder", async () => {
    await openSheet();
    fill("broken");
    w.mockCreateLog =
      "==> Download\n==> PHP dependencies\nYour requirements could not be resolved.\n\nPHP dependencies failed (exit status: 1)\n";
    w.mockCreateFail = "PHP dependencies failed (exit status: 1)";
    submit();
    await wait(120);
    w.mockCreateFail = null;
    expect($("#new-progress-title").textContent).toBe("Couldn't create broken");
    expect($("#new-state").classList.contains("bad")).toBe(true);
    expect($(".new-step.bad")?.textContent).toBe("PHP dependencies");
    const errors = $$(".new-out .term-error").map((l) => l.textContent!.trim());
    expect(errors).toContain("PHP dependencies failed (exit status: 1)");
    expect(errors).toContain("Your requirements could not be resolved.");
    expect($("#new-done").textContent).toBe("Close");
    expect($("#new-reveal").hidden).toBe(false);
    expect($("#new-reveal").textContent).toBe("Show Log in Finder");
    $("#new-reveal").click();
    await wait();
    expect(calls("create_reveal").at(-1)![1]).toEqual({ name: "broken" });
    $("#new-done").click();
    expect($("#new-app").hasAttribute("open")).toBe(false);
  });

  test("a refusal before anything ran stays in the form", async () => {
    await openSheet();
    fill("shop");
    w.mockCreateLog = "";
    w.mockCreateFail = "/Users/x/Sites/shop already exists";
    submit();
    await wait(80);
    w.mockCreateFail = null;
    expect($("#new-form").hidden).toBe(false);
    expect($("#new-error").textContent).toBe("/Users/x/Sites/shop already exists");
    $("#new-cancel").click();
  });

  test("a missing PHP is a form error with Install; the typed name stays on reopen", async () => {
    await openSheet();
    await pick("laravel");
    fill("blog");
    const created = calls("create_app").length;
    w.mockNeed = { id: "php", name: "PHP", version: "8.4" };
    submit();
    await wait(80);
    expect(calls("create_app").length).toBe(created);
    expect($("#new-error").hidden).toBe(false);
    expect($("#new-error").textContent).toBe("Laravel needs PHP, which isn't installed. Install PHP 8.4");
    $("#new-cancel").click();
    await openSheet();
    expect(($("#new-name") as HTMLInputElement).value).toBe("blog");
    submit();
    await wait(80);
    w.mockNeed = null;
    ($("#new-error .inline-action") as HTMLElement).click();
    await wait(80);
    expect(calls("php_install").at(-1)![1]).toEqual({ version: "8.4" });
    expect($("#new-error").hidden).toBe(true);
    submit();
    await wait(80);
    expect(calls("create_app").length).toBe(created + 1);
    $("#new-done").click();
  });

  test("WordPress without a MySQL service offers the Add service sheet, nothing made", async () => {
    await openSheet();
    await pick("wordpress");
    expect($('#new-kinds [data-kind="wordpress"] svg path')!.getAttribute("fill")).toBe("none"); // an outline, not the logo
    fill("press");
    const created = calls("create_app").length;
    w.mockNeed = { id: "mysql", name: "MySQL", version: "8.4.11" };
    submit();
    await wait(80);
    w.mockNeed = null;
    expect(calls("create_app").length).toBe(created);
    expect($("#new-error").textContent).toBe("WordPress needs a MySQL service, and there is none yet. Add MySQL…");
    ($("#new-error .inline-action") as HTMLElement).click();
    await wait(80);
    expect($("#new-app").hasAttribute("open")).toBe(false);
    expect($("#new-service").hasAttribute("open")).toBe(true);
    expect(($("#svc-version") as HTMLSelectElement).value).toBe("8.4.11");
    $("#svc-cancel").click();
  });

  test("a runtime named as its template says only that it isn't installed", async () => {
    await wait(300); // ⌘N within 300 ms of the last one is the same press
    await openSheet();
    await pick("go");
    fill("svc");
    w.mockNeed = { id: "go", name: "Go", version: "1.25.5" };
    submit();
    await wait(80);
    w.mockNeed = null;
    expect($("#new-error").textContent).toBe("Go isn't installed. Install Go 1.25.5");
    $("#new-cancel").click();
  });

  test("Rust without Apple's command line tools: Install opens Apple's installer, the form asks every 5 s until they're in", async () => {
    await wait(300);
    await openSheet();
    await pick("rust");
    fill("api");
    const created = calls("create_app").length;
    w.mockNeed = { id: "clt", name: "Apple's command line tools", version: "" };
    submit();
    await wait(80);
    expect(calls("create_app").length).toBe(created);
    expect($("#new-error").textContent).toBe(
      "Rust apps build with Apple's command line tools, which aren't installed. Install Command Line Tools",
    );
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    ($("#new-error .inline-action") as HTMLElement).click();
    await vi.advanceTimersByTimeAsync(10);
    expect(calls("setup_fix").at(-1)![1]).toEqual({ step: "clt" });
    expect($("#new-error").textContent).toBe("Apple's installer is open. Once it has installed the tools, Create works.");
    const asked = calls("create_needs").length;
    await vi.advanceTimersByTimeAsync(5000);
    expect(calls("create_needs")).toHaveLength(asked + 1);
    expect(calls("create_needs").at(-1)![1].kind).toBe("rust");
    expect($("#new-error").hidden).toBe(false);
    w.mockNeed = null;
    await vi.advanceTimersByTimeAsync(5000);
    expect($("#new-error").hidden).toBe(true);
    await vi.advanceTimersByTimeAsync(20000);
    expect(calls("create_needs")).toHaveLength(asked + 2);
    vi.useRealTimers();
    submit();
    await wait(80);
    expect(calls("create_app").length).toBe(created + 1);
    $("#new-done").click();
  });

  test("the installer's check answering after another template's error leaves that error", async () => {
    await wait(300);
    await openSheet();
    await pick("rust");
    fill("api");
    w.mockNeed = { id: "clt", name: "Apple's command line tools", version: "" };
    submit();
    await wait(80);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      ($("#new-error .inline-action") as HTMLElement).click();
      await vi.advanceTimersByTimeAsync(10);
      w.mockDelay = { create_needs: 1000 };
      await vi.advanceTimersByTimeAsync(5000); // the check asks, and waits for its answer
      // Meanwhile Go, which isn't installed either.
      kinds()
        .find((k) => k.dataset.kind === "go")!
        .click();
      w.mockDelay = {};
      w.mockNeed = { id: "go", name: "Go", version: "1.25.5" };
      submit();
      await vi.advanceTimersByTimeAsync(10);
      expect($("#new-error").textContent).toBe("Go isn't installed. Install Go 1.25.5");
      await vi.advanceTimersByTimeAsync(1000); // the check's answer
      expect($("#new-error").hidden).toBe(false);
      expect($("#new-error").textContent).toBe("Go isn't installed. Install Go 1.25.5");
    } finally {
      vi.useRealTimers();
      w.mockDelay = {};
      w.mockNeed = null;
    }
    $("#new-cancel").click();
  });
});

describe("show hidden", () => {
  const toggle = async () => {
    $("#filter").click();
    await wait(60);
    (w.mockMenu as any[]).find((i) => i.text === "Show Hidden Applications").action();
    await wait(60);
  };

  test("off by default: hidden apps are not listed", () => {
    expect(localStorage.getItem("showHidden")).toBeNull();
    expect($(`#list [data-name="old-blog"]`)).toBeNull();
  });

  test("on: a hidden app is listed dimmed, with a hidden label and no lock, and its pane is a notice", async () => {
    await toggle();
    expect(localStorage.getItem("showHidden")).toBe("1");
    const row = $(`#list [data-name="old-blog"]`);
    expect(row.classList.contains("hidden-app")).toBe(true);
    expect(row.querySelector(".kind")!.textContent).toBe("hidden");
    expect(row.querySelector(".lock")).toBeNull();
    row.click();
    await wait(80);
    expect($("#site .site-name").textContent).toBe("old-blog");
    expect($("#site .hidden-note").textContent).toContain("Hidden from Anvil — not served.");
    expect($$("#site [role=tab]").length).toBe(0);
  });

  test("right-click offers only Show in Anvil, which unhides the app and keeps it selected", async () => {
    $(`#list [data-name="old-blog"]`).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait(80);
    const menu = w.mockMenu as any[];
    expect(menu.map((i) => i.text)).toEqual(["Show in Anvil"]);
    menu[0].action();
    await wait(80);
    expect(calls("unhide_site").at(-1)![1]).toEqual({ site: "old-blog" });
    const row = $(`#list [data-name="old-blog"]`);
    expect(row.classList.contains("hidden-app")).toBe(false);
    expect(row.getAttribute("aria-current")).toBe("true");
    expect($("#site .hidden-note")).toBeNull();
  });

  test("a tab stays selected: an app without the chosen tab shows its first, and the choice comes back", async () => {
    await select("vuefinder");
    ($('#site .tabs [data-tab="git"]') as HTMLElement).click();
    await wait(80);
    const selectedTab = () =>
      $$("#site .tabs [role=tab]")
        .filter((b) => !b.hidden && b.getAttribute("aria-selected") === "true")
        .map((b) => b.dataset.tab);
    expect(selectedTab()).toEqual(["git"]);
    await select("notes"); // a folder that isn't a repository: no Git tab
    await wait(120);
    expect(selectedTab()).toEqual(["overview"]);
    await select("vuefinder");
    await wait(120);
    expect(selectedTab()).toEqual(["git"]);
    ($('#site .tabs [data-tab="overview"]') as HTMLElement).click();
  });

  test("Git tab: an upstream of the same name says only its remote", async () => {
    const branchRow = async (git: object) => {
      w.mockGit = git;
      await select("shop");
      await select("vuefinder");
      ($('#site .tabs [data-tab="git"]') as HTMLElement).click();
      await wait(80);
      return $$('[data-panel="git"] .row')
        .find((r) => r.querySelector("dt")!.textContent === "Branch")!
        .querySelector("dd")!.textContent;
    };
    expect(await branchRow({ branch: "feature/x", upstream: "origin/feature/x" })).toBe("feature/x origin");
    expect(await branchRow({ branch: "feature/x", upstream: "origin/main" })).toBe("feature/x origin/main");
    expect(await branchRow({ branch: "main", upstream: null })).toBe("main");
    w.mockGit = undefined;
    ($('#site .tabs [data-tab="overview"]') as HTMLElement).click();
  });

  test("Add service: two columns, and Add waits for the license unless it was accepted before", async () => {
    w.mockRedisAccepted = { "8.10.2": "2026-10-01" };
    const { openAddService } = await import("../src/services");
    await openAddService();
    await wait(30);
    const names = $$("#svc-kinds .kind-item .kind-name").map((n) => n.textContent);
    expect(names).toEqual(["MySQL", "Redis", "Docker image", "Docker container", "External server"]);
    ($("#svc-kinds-mysql") as HTMLElement).click();
    expect($("#svc-license-text").textContent).toContain("GPL-2.0 with the Universal FOSS Exception");
    const add = $("#svc-create") as HTMLButtonElement;
    expect(add.disabled).toBe(true);
    const check = $("#svc-license-check") as HTMLInputElement;
    check.checked = true;
    check.dispatchEvent(new Event("change"));
    expect(add.disabled).toBe(false);
    // Redis 8 was accepted before: a note, and Add is ready.
    ($("#svc-kinds-redis") as HTMLElement).click();
    expect($("#svc-license-done").hidden).toBe(false);
    expect(add.disabled).toBe(false);
    // Redis 7.2 comes under another license: asked again.
    const ver = $("#svc-version") as HTMLSelectElement;
    ver.value = "7.2.16";
    ver.dispatchEvent(new Event("change"));
    expect($("#svc-license-text").textContent).toContain("BSD-3-Clause");
    expect(add.disabled).toBe(true);
    check.checked = true;
    check.dispatchEvent(new Event("change"));
    $("#svc-port").setAttribute("value", "6380");
    ($("#svc-port") as HTMLInputElement).value = "6380";
    // A first add: what it downloads, then that it builds, beside the buttons.
    w.mockDelay = { ...w.mockDelay, add_service: 1500 };
    w.mockInstalling = { what: "Redis 7.2.16", build: true, downloaded: 3145728 };
    ($("#svc-form") as HTMLFormElement).requestSubmit();
    await wait(600);
    expect($("#svc-create").textContent).toBe("Adding…");
    expect($("#svc-progress").textContent).toBe("Downloading Redis 7.2.16… 3.0 MB");
    w.mockInstalling = { what: "Redis 7.2.16", build: true, downloaded: null };
    await wait(550);
    expect($("#svc-progress").textContent).toBe("Building Redis 7.2.16 from source…");
    delete w.mockInstalling;
    delete w.mockDelay.add_service;
    await wait(500);
    expect(calls("add_service").at(-1)![1]).toMatchObject({ kind: "redis", version: "7.2.16", acceptLicense: true });
    ($("#new-service") as HTMLDialogElement).close();
  });

  test("Add service: a Docker image, a container that is there, a server elsewhere; no Docker said inline", async () => {
    const { openAddService } = await import("../src/services");
    const shown = (id: string) => !($(id).closest(".field") as HTMLElement).hidden;
    const add = $("#svc-create") as HTMLButtonElement;
    const submit = async () => {
      ($("#svc-form") as HTMLFormElement).requestSubmit();
      await wait(60);
    };
    const n = w.mockServices.length;
    try {
      await openAddService();
      await wait(30);
      // An image: its own fields, no version or license; Add once Docker answered.
      ($("#svc-kinds-docker") as HTMLElement).click();
      await wait();
      expect([shown("#svc-image"), shown("#svc-cport"), shown("#svc-env"), shown("#svc-version"), shown("#svc-host")]).toEqual([
        true,
        true,
        true,
        false,
        false,
      ]);
      expect(($(".svc-license") as HTMLElement).hidden).toBe(true);
      expect($("#svc-note").textContent).toBe("Pulled the first time; its data stays in Docker volumes.");
      expect(add.disabled).toBe(false);
      await submit();
      expect($("#svc-error").textContent).toBe("Give the image to run, like mongo:7.");
      ($("#svc-image") as HTMLInputElement).value = "redis:7-alpine";
      ($("#svc-port") as HTMLInputElement).value = "46379";
      ($("#svc-env") as HTMLTextAreaElement).value = "A=b\n\n C=d ";
      await submit();
      expect(calls("add_docker_service").at(-1)![1]).toMatchObject({
        name: null,
        image: "redis:7-alpine",
        container: null,
        port: 46379,
        containerPort: null,
        env: ["A=b", "C=d"],
      });
      // The name Anvil picked is the one shown.
      expect($('#list [aria-current="true"]').dataset.name).toBe("mongo-swift-ember");

      // A container that is there: picked from Docker's list, its port with it.
      await openAddService();
      ($("#svc-kinds-adopt") as HTMLElement).click();
      await wait();
      expect([shown("#svc-container"), shown("#svc-port"), shown("#svc-image")]).toEqual([true, false, false]);
      expect($$("#svc-container option").map((o) => o.textContent)).toEqual([
        "queue-redis (redis:7-alpine, running)",
        "old-mysql (mysql:5.7, exited)",
      ]);
      ($("#svc-name") as HTMLInputElement).value = "queue";
      await submit();
      expect(calls("add_docker_service").at(-1)![1]).toMatchObject({
        name: "queue",
        image: null,
        container: "queue-redis",
        port: 6380,
        containerPort: 6379,
        env: [],
      });

      // No Docker: said in the sheet, and Add waits.
      w.mockDockerError = "Docker isn't running";
      await openAddService();
      ($("#svc-kinds-docker") as HTMLElement).click();
      await wait();
      expect($("#svc-error").hidden).toBe(false);
      expect($("#svc-error").textContent).toBe("Docker isn’t running. Start it, then pick this again.");
      expect(add.disabled).toBe(true);
      // A server elsewhere needs no Docker: its kind's port, a host, the login.
      ($("#svc-kinds-external") as HTMLElement).click();
      await wait();
      expect($("#svc-error").hidden).toBe(true);
      expect(add.disabled).toBe(false);
      expect(($("#svc-port") as HTMLInputElement).value).toBe("3306");
      const kind = $("#svc-ext-kind") as HTMLSelectElement;
      kind.value = "postgres";
      kind.dispatchEvent(new Event("change"));
      expect(($("#svc-port") as HTMLInputElement).value).toBe("5432");
      ($("#svc-host") as HTMLInputElement).value = "db.lan";
      ($("#svc-user") as HTMLInputElement).value = "app";
      ($("#svc-password") as HTMLInputElement).value = "s3cret";
      await submit();
      expect(calls("add_external_service").at(-1)![1]).toMatchObject({
        name: null,
        kind: "postgres",
        host: "db.lan",
        port: 5432,
        user: "app",
        password: "s3cret",
        database: null,
      });
    } finally {
      delete w.mockDockerError;
      w.mockServices.splice(n);
      if (($("#new-service") as HTMLDialogElement).open) ($("#new-service") as HTMLDialogElement).close();
      ($("#svc-kinds-mysql") as HTMLElement)?.click();
      w.loadServices();
      $('.modes [data-mode="apps"]').click();
      await wait(40);
    }
  });

  test("Add service on a Mac too old for MySQL: says why in the sheet and Add stays off", async () => {
    w.mockOldMac = true;
    try {
      const { openAddService } = await import("../src/services");
      await openAddService({ kind: "mysql", version: "8.4.11" });
      await wait(30);
      expect($("#svc-kinds-mysql").textContent).toContain("Needs macOS 14 or later");
      expect($("#svc-kinds-redis").textContent).not.toContain("Needs");
      expect($("#svc-error").hidden).toBe(false);
      expect($("#svc-error").textContent).toBe("MySQL 8.4.11 needs macOS 14 or later; this Mac has 13.6.");
      expect($("#svc-note").textContent).not.toContain("downloaded");
      expect(($("#svc-version") as HTMLSelectElement).selectedOptions[0].textContent).toBe("8.4.11 (not on this Mac)");
      expect(($(".svc-license") as HTMLElement).hidden).toBe(true);
      expect(($("#svc-create") as HTMLButtonElement).disabled).toBe(true);
      // Redis runs here: the reason goes away and Add follows the license again.
      ($("#svc-kinds-redis") as HTMLElement).click();
      expect($("#svc-error").hidden).toBe(true);
    } finally {
      delete w.mockOldMac;
      ($("#new-service") as HTMLDialogElement).close();
    }
  });
});

describe("project file", () => {
  test("one quiet Overview line for what .anvil.toml asks and Anvil lacks: Install and Add", async () => {
    const need = (kind, version, install, label, met = false, overridden = null) => ({ kind, version, install, label, met, overridden });
    w.mockSnap.projects = {
      shop: [
        need("php", "8.3", "8.3", "PHP 8.3"),
        need("node", "22", "22", "Node.js 22", true),
        need("mysql", "8.4", "8.4.11", "MySQL 8.4"),
        need("redis", "", "8.10.2", "Redis", true),
      ],
      vuefinder: [need("node", "22", "22", "Node.js 22", true)],
    };
    // The test before leaves the add_service mock's null as the service list.
    await w.loadServices();
    $('.modes [data-mode="apps"]').click();
    w.refresh();
    await wait(80);
    try {
      await select("vuefinder");
      expect($$('[data-panel="overview"] dt').map((d) => d.textContent)).not.toContain("Project");
      await select("shop");
      const row = $$('[data-panel="overview"] .row').find((r) => r.querySelector("dt")!.textContent === "Project")!;
      expect(row.querySelector("dd")!.firstChild!.textContent).toBe("This project asks for PHP 8.3 and MySQL 8.4");
      const [install, add] = [...row.querySelectorAll("button")] as HTMLButtonElement[];
      expect([install.textContent, add.textContent]).toEqual(["Install PHP 8.3", "Add MySQL 8.4"]);
      // Settings: unset would follow the file only once its PHP is installed.
      expect(($("#php") as HTMLSelectElement).options[0].textContent).toBe("Default (8.4)");
      add.click();
      await wait(60);
      expect(($("#new-service") as HTMLDialogElement).open).toBe(true);
      expect(($("#svc-version") as HTMLSelectElement).value).toBe("8.4.11");
      expect($("#svc-license-text").textContent).toContain("MySQL 8.4.11");
      expect(($("#svc-create") as HTMLButtonElement).disabled).toBe(true);
      ($("#new-service") as HTMLDialogElement).close();
      install.click();
      await wait(60);
      expect(calls("php_install").at(-1)![1]).toEqual({ version: "8.3" });
    } finally {
      delete w.mockSnap.projects;
      w.refresh();
      await wait(80);
    }
  });

  test("missing_line_offers_extension: Add turns it on for the app, Building… and errors inline", async () => {
    w.mockSnap.projects = {
      shop: [{ kind: "ext", version: "xdebug", install: "xdebug", label: "xdebug", met: false, overridden: null }],
    };
    w.mockDelay = { app_ext: 100 };
    const line = () => $$('[data-panel="overview"] .row').find((r) => r.querySelector("dt")!.textContent === "Project")!;
    const button = () => line().querySelector("button") as HTMLButtonElement;
    try {
      await wait(550);
      w.refresh();
      await wait(80);
      await select("shop");
      expect(line().querySelector("dd")!.firstChild!.textContent).toBe("This project asks for xdebug");
      expect(button().textContent).toBe("Add xdebug");
      button().click();
      await wait(10);
      expect(calls("app_ext").at(-1)![1]).toEqual({ site: "shop", name: "xdebug", on: true });
      expect([button().textContent, button().disabled]).toEqual(["Building…", true]);
      await wait(150);
      expect([button().textContent, button().disabled]).toEqual(["Add xdebug", false]);

      delete w.mockDelay.app_ext;
      w.mockExtError = "Building xdebug failed";
      button().click();
      await wait(80);
      expect(line().textContent).toContain("Building xdebug failed");
      expect($$('[role="alert"]:not([hidden]), .toast:not([hidden])').length).toBe(0);
    } finally {
      delete w.mockExtError;
      delete w.mockSnap.projects;
      const shop = w.mockSnap.sites.find((s: any) => s.name === "shop");
      shop.ext = [];
      shop.own_master = false;
      w.mockDelay = {};
      w.refresh();
      await wait(80);
    }
  });
});

describe("mail", () => {
  test("an app sending to an Anvil Mailpit gets a Mail line: Start while stopped, then Open inbox", async () => {
    const mailpit = w.mockServices.find((s: any) => s.id === "mailpit");
    const row = () => $('[data-panel="overview"] .mail-row');
    try {
      await w.loadServices();
      $('.modes [data-mode="apps"]').click();
      await select("vuefinder");
      expect(row().hidden).toBe(true);
      await select("shop");
      expect(row().hidden).toBe(false);
      expect(row().querySelector("dd")!.textContent).toBe("mailpit is stopped Start");
      mailpit.running = true; // what service_run hands back
      (row().querySelector("button") as HTMLButtonElement).click();
      await wait(40);
      expect(calls("service_run").at(-1)![1]).toEqual({ id: "mailpit", action: "start" });
      expect(row().querySelector("dd")!.textContent).toBe("mailpit Open inbox");
      (row().querySelector("button") as HTMLButtonElement).click();
      expect(calls("open_url").at(-1)![1]).toEqual({ url: "http://127.0.0.1:8025" });
    } finally {
      mailpit.running = false;
      await w.loadServices();
    }
  });
});

describe("share", () => {
  const row = () => $('[data-panel="overview"] .share-row');
  const state = async () => (await import("../src/app")).call("state");
  test("Request log off in Settings › Features: no Requests tab", async () => {
    w.mockSnap.request_log = false;
    try {
      await state();
      await select("shop");
      expect(($('.tabs [data-tab="requests"]') as HTMLElement).hidden).toBe(true);
    } finally {
      w.mockSnap.request_log = true;
      await state();
    }
    await select("shop");
    expect(($('.tabs [data-tab="requests"]') as HTMLElement).hidden).toBe(false);
  });

  test("off in Settings › Features: no Share line", async () => {
    await select("shop");
    expect(row().hidden).toBe(true);
  });

  test("Share asks first, then shows the public address with Copy and Stop, and the app's note", async () => {
    w.mockSnap.tunnel = true;
    try {
      await state();
      await select("notes"); // a folder has no address
      expect(row().hidden).toBe(true);
      await select("shop");
      expect(row().hidden).toBe(false);
      expect(row().querySelector("dd")!.textContent).toBe("Share…");
      (row().querySelector("button") as HTMLButtonElement).click();
      // Nothing is public before the confirm.
      expect(calls("share_start").length).toBe(0);
      const pop = $(".pop-confirm");
      expect(pop.textContent).toContain("Anyone with the address can open shop");
      expect(pop.textContent).toContain("changes every time");
      (pop.querySelector("button.primary") as HTMLButtonElement).click();
      await wait(40);
      expect(calls("share_start").at(-1)![1]).toEqual({ site: "shop" });
      const dd = row().querySelector("dd")!;
      expect(dd.querySelector("a")!.textContent).toBe("https://quiet-river.trycloudflare.com");
      expect([...dd.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["Copy", "Stop"]);
      expect(dd.querySelector(".share-note")!.textContent).toContain("shop.test");
      (dd.querySelector("a") as HTMLElement).click();
      expect(calls("open_url").at(-1)![1]).toEqual({ url: "https://quiet-river.trycloudflare.com" });
      ([...dd.querySelectorAll("button")].at(-1) as HTMLButtonElement).click();
      await wait(40);
      expect(calls("share_stop").at(-1)![1]).toEqual({ site: "shop" });
      expect(row().querySelector("dd")!.textContent).toBe("Share…");
    } finally {
      w.mockSnap.tunnel = false;
      await state();
    }
  });

  test("a tunnel that couldn't open says why on its line, not in the banner", async () => {
    w.mockSnap.tunnel = true;
    w.mockShareFail = "Anvil's web server isn't running";
    try {
      await state();
      await select("shop");
      (row().querySelector("button") as HTMLButtonElement).click();
      ($(".pop-confirm button.primary") as HTMLButtonElement).click();
      await wait(40);
      expect(row().querySelector(".share-error")!.textContent).toBe("Anvil's web server isn't running");
      expect($("#error").hidden).toBe(true);
      // Starting, then failed later: the backend's reason on the same line.
      w.mockShareFail = null;
      w.mockSnap.shares = { shop: { state: "failed", error: "Couldn't reach Cloudflare", note: null } };
      await state();
      expect(row().querySelector(".share-error")!.textContent).toBe("Couldn't reach Cloudflare");
      w.mockSnap.shares = { shop: { state: "starting", note: null } };
      await state();
      expect(row().querySelector("dd")!.textContent).toContain("Opening…");
    } finally {
      w.mockSnap.tunnel = false;
      w.mockShareFail = null;
      w.mockSnap.shares = {};
      await state();
    }
  });

  test("a Stop that failed says why on the line, the address still shown", async () => {
    w.mockSnap.tunnel = true;
    w.mockSnap.shares = { shop: { state: "ready", url: "https://quiet-river.trycloudflare.com", note: null } };
    w.mockShareStopFail = "cloudflared didn't stop";
    try {
      await state();
      await select("shop");
      ([...row().querySelectorAll("button")].at(-1) as HTMLButtonElement).click();
      await wait(40);
      expect(row().querySelector(".share-error")!.textContent).toBe("cloudflared didn't stop");
      expect(row().querySelector("a")!.textContent).toBe("https://quiet-river.trycloudflare.com");
    } finally {
      w.mockSnap.tunnel = false;
      w.mockShareStopFail = null;
      w.mockSnap.shares = {};
      await state();
    }
  });
});

describe("resources", () => {
  test("Delete Logs and Caches asks in the row, in Settings › Storage's words, then says what it freed", async () => {
    const item = (label: string, path: string, bytes: number, safety: string) => ({ label, path, bytes, safety, note: "" });
    w.mockResources = {
      total: 734003200,
      error: null,
      processes: [],
      services: [],
      items: [item("Logs", "storage/logs", 12582912, "safe"), item("Sessions", "storage/framework/sessions", 2097152, "safe")],
    };
    try {
      await select("shop");
      $('.tabs [data-tab="resources"]').click();
      await wait(80);
      expect($(".clean-all").textContent).toBe("Delete Logs and Caches (14 MB)");
      $(".clean-all").click();
      expect($(".res-head .asking .muted").textContent).toBe("Delete 14 MB? Users get logged out.");
      expect(calls("clean")).toEqual([]);
      $$(".res-head .asking button")[1].click();
      await wait(80);
      expect(calls("clean").map(([, a]) => a.path)).toEqual(["storage/logs", "storage/framework/sessions"]);
      expect($(".res-freed").textContent).toMatch(/^Freed \d/);
    } finally {
      delete w.mockResources;
      $('.tabs [data-tab="overview"]').click();
    }
  });
});

describe("mail catcher", () => {
  const rows = () => $$(".mail-list .log");
  const cell = (r: HTMLElement, c: string) => r.querySelector(c)?.textContent;
  const frame = () => $(".mail-list .log-detail iframe") as HTMLIFrameElement;
  const view = (id: string) => ($(`.mail-list .log-detail .seg [data-id="${id}"]`) as HTMLElement).click();

  test("off: no Mail tab; on: the Overview's Mail line says Anvil catches it, Show mail opens the tab", async () => {
    await select("shop");
    expect($('.tabs [data-tab="mail"]').hidden).toBe(true);
    w.mockSnap.catcher = { port: 2525, error: null, caught: ["shop"] };
    await wait(550);
    w.refresh();
    await wait(80);
    await select("shop");
    const tabs = $$(".tabs [role=tab]").map((t) => t.dataset.tab);
    expect(tabs.indexOf("debug")).toBe(tabs.indexOf("requests") + 1);
    expect(tabs.indexOf("mail")).toBe(tabs.indexOf("debug") + 1);
    expect($('.tabs [data-tab="mail"]').hidden).toBe(false);
    const row = $('[data-panel="overview"] .mail-row');
    expect(row.hidden).toBe(false);
    // The catcher instead of Mailpit, whose line shop would get otherwise.
    expect(row.querySelector("dd")!.textContent).toBe("Caught by Anvil Show mail");
    (row.querySelector("button") as HTMLElement).click();
    await wait(80);
    expect($('[data-panel="mail"]').hidden).toBe(false);
  });

  test("lists the newest first: time, from, to, subject, files and size; says how it catches", async () => {
    expect(calls("mail_list").at(-1)![1]).toEqual({ inbox: "shop" });
    const [first, second] = rows();
    expect(cell(first, ".mail-from")).toBe("Shop <hello@example.com>");
    expect(cell(first, ".mail-to")).toBe("user@example.com");
    expect(cell(first, ".log-msg")).toBe("Şifre sıfırlama");
    expect(cell(first, ".mail-files")).toBe("1");
    expect(cell(first, ".req-size")).toBe("1.5 KB");
    expect(cell(second, ".log-msg")).toBe("(no subject)");
    expect(second.querySelector(".mail-files")!.textContent).toBe("");
    expect($(".mail-how").textContent).toBe(
      "Mail shop sends lands here, not in real inboxes. A running process picks this up when it restarts.",
    );
    expect($(".mail-how").title).toBe("MAIL_HOST=127.0.0.1, MAIL_PORT=2525 and MAIL_USERNAME=shop, over its .env");
    expect(($(".mail-catch input") as HTMLInputElement).checked).toBe(true);
  });

  test("a mail opens to its HTML in a sandbox: no scripts, no remote loads until asked", async () => {
    (rows()[0].querySelector(".log-head") as HTMLElement).click();
    await wait(40);
    expect(calls("mail_read").at(-1)![1]).toEqual({ inbox: "shop", id: "1792505339198-2" });
    const f = frame();
    expect(f.getAttribute("sandbox")).toBe("allow-same-origin");
    expect(f.srcdoc).toContain(`content="default-src 'none'; img-src data:; style-src 'unsafe-inline'"`);
    expect(f.srcdoc).toContain("https://tracker.example/p.gif");
    const remote = $(".mail-remote") as HTMLButtonElement;
    expect(remote.hidden).toBe(false);
    remote.click();
    expect(frame().srcdoc).toContain("img-src data: https: http:");
    expect($(".mail-remote")).toBeNull();
  });

  test("Text, Headers and Source views; Save puts the file in Downloads and says where", async () => {
    view("text");
    expect($(".mail-list .log-detail .mail-text").textContent).toBe("Reset: https://shop.test/reset");
    view("headers");
    expect($(".mail-list .log-detail .req-headers").textContent).toContain("SubjectŞifre sıfırlama");
    view("source");
    await wait(30);
    expect(calls("mail_source").at(-1)![1]).toEqual({ inbox: "shop", id: "1792505339198-2" });
    expect($(".mail-list .log-detail .mail-text").textContent).toBe("From: x\r\n\r\nraw");
    const files = $$(".mail-list .log-detail .mail-file");
    expect(files.map((f) => f.querySelector("span")!.textContent)).toEqual(["invoice.pdf 13 B"]);
    (files[0].querySelector("button") as HTMLElement).click();
    await wait(30);
    expect(calls("mail_save").at(-1)![1]).toEqual({ inbox: "shop", id: "1792505339198-2", index: 1 });
    expect(files[0].textContent).toBe("invoice.pdf 13 B Saved to ~/Downloads/invoice.pdf");
  });

  test("new mail comes in on top while the tab is shown; Delete asks in place, then takes one out", async () => {
    const mail = await import("../src/mail");
    mail.poll(false); // ticks by hand
    w.mockMails.shop.unshift({ ...w.mockMails.shop[1], id: "1792505400000-9", subject: "Newest" });
    await mail.tick();
    expect(cell(rows()[0], ".log-msg")).toBe("Newest");
    expect(rows().length).toBe(3);
    // The open one stays open.
    expect(rows()[1].querySelector(".log-detail")).not.toBeNull();
    const n = calls("mail_delete").length;
    (rows()[1].querySelector(".mail-delete") as HTMLElement).click();
    const ask = rows()[1].querySelector(".mail-actions.asking") as HTMLElement;
    expect(ask.querySelector(".muted")!.textContent).toBe("Delete this message?");
    (ask.querySelectorAll("button")[0] as HTMLElement).click(); // Cancel
    expect(rows()[1].querySelector(".mail-actions.asking")).toBeNull();
    expect(calls("mail_delete").length).toBe(n);
    (rows()[1].querySelector(".mail-delete") as HTMLElement).click();
    (rows()[1].querySelectorAll(".mail-actions button")[1] as HTMLElement).click();
    await wait(30);
    expect(calls("mail_delete").at(-1)![1]).toEqual({ inbox: "shop", id: "1792505339198-2" });
    expect(rows().map((r) => cell(r, ".log-msg"))).toEqual(["Newest", "(no subject)"]);
  });

  test("Clear asks in the bar, no dialog; Cancel puts Clear back", async () => {
    const saved = structuredClone(w.mockMails.shop);
    $(".mail-clear").click();
    expect($(".mail-clear-box .muted").textContent).toBe("Delete all 2 messages? This can’t be undone.");
    $$(".mail-clear-box button")[0].click();
    expect($(".mail-clear-box .asking")).toBeNull();
    $(".mail-clear").click();
    $$(".mail-clear-box button")[1].click();
    await wait(30);
    expect(calls("mail_clear").at(-1)![1]).toEqual({ inbox: "shop" });
    expect(rows()).toEqual([]);
    expect($(".mail-clear").hidden).toBe(true);
    w.mockMails.shop = saved;
  });

  test("turning catching off or on while processes run offers to restart them, asked first", async () => {
    const box = $(".mail-catch input") as HTMLInputElement;
    expect($(".mail-restart")).toBeNull();
    const n = calls("process_run").length;
    box.checked = false;
    box.dispatchEvent(new Event("change"));
    await wait(60);
    const line = $(".mail-restart");
    expect(line.textContent).toMatch(/still sends? mail the old way until restarted\. Restart/);
    (line.querySelector("button") as HTMLElement).click();
    expect(calls("process_run").length).toBe(n);
    expect($(".pop-confirm").textContent).toMatch(/^Restart .+ for a moment\./);
    ($(".pop-confirm button.primary") as HTMLElement).click();
    await wait(60);
    expect(
      calls("process_run")
        .slice(n)
        .every(([, a]) => a.action === "restart" && a.site === "shop" && a.name),
    ).toBe(true);
    expect(calls("process_run").length).toBeGreaterThan(n);
    expect($(".mail-restart")).toBeNull();
    box.checked = true;
    box.dispatchEvent(new Event("change"));
    await wait(60);
  });

  test("the switch leaves the app to its own mail setup; the line says so", async () => {
    const box = $(".mail-catch input") as HTMLInputElement;
    box.checked = false;
    box.dispatchEvent(new Event("change"));
    await wait(60);
    expect(calls("set_mail_caught").at(-1)![1]).toEqual({ site: "shop", on: false });
    expect($(".mail-how").textContent).toBe("shop sends mail with its own settings; Anvil doesn’t catch it.");
    expect($('[data-panel="overview"] .mail-row dd').textContent).toBe("mailpit is stopped Start");
    w.mockSnap.catcher = null;
  });
});

describe("php.ini fields", () => {
  test("the upload limit sets both limits in one restart, said beside the field", async () => {
    await select("shop");
    $('.tabs [data-tab="settings"]').click();
    await wait(60);
    const n = calls("set_site_ini").length;
    const input = $("#ini-upload") as HTMLInputElement;
    input.value = "200M";
    input.dispatchEvent(new Event("change"));
    expect($(".field-note").textContent).toBe("Restarting the web server…");
    await wait(60);
    expect(calls("set_site_ini").slice(n)).toEqual([
      [
        "set_site_ini",
        {
          site: "shop",
          values: [
            ["upload_max_filesize", "200M"],
            ["post_max_size", "200M"],
          ],
        },
      ],
    ]);
    expect($(".field-note").textContent).toBe("Applied; the web server restarted.");
    input.value = "";
    input.dispatchEvent(new Event("change"));
    await wait(60);
    $('.tabs [data-tab="overview"]').click();
  });
});

describe("wordpress", () => {
  test("a WordPress site on a PHP without mysqli offers to build it, and says so in its type", async () => {
    w.mockSnap.sites.push(w.mockSite("press", "wordpress", { php: "8.4", root: "/Users/x/Sites/press", root_detected: "." }));
    w.mockSnap.php_no_mysqli = ["8.4"];
    const state = async () => {
      await (await import("../src/app")).call("state");
      await wait(40);
    };
    try {
      await state();
      await select("press");
      expect($('#site [data-field="runtime"]').textContent).toBe("WordPress on PHP 8.4 (default)");
      // First under the facts strip, which has Runs on.
      const row = $('#site [data-panel="overview"] .group > .row') as HTMLElement;
      expect(row.textContent).toBe("mysqliPHP 8.4 lacks mysqli, which WordPress needs for MySQL. Build mysqli");
      w.mockSnap.php_no_mysqli = [];
      (row.querySelector(".inline-action") as HTMLElement).click();
      await wait(80);
      expect(calls("php_mysqli").at(-1)![1]).toEqual({ version: "8.4" });
      expect($$("#site dt").some((d) => d.textContent === "mysqli")).toBe(false);
    } finally {
      w.mockSnap.sites.pop();
      delete w.mockSnap.php_no_mysqli;
      await state();
    }
  });
});

describe("run settings", () => {
  test("a .NET app has no version picker: dotnet picks the SDK from global.json", async () => {
    w.mockSnap.sites.push(w.mockSite("api", "dotnet", { runtime_version: "10.0" }));
    w.mockSnap.runtimes.dotnet = ["10.0", "9.0"];
    const state = async () => {
      await (await import("../src/app")).call("state");
      await wait(40);
    };
    try {
      await state();
      await select("vuefinder");
      expect($("#site #app-runtime")).not.toBeNull();
      await select("api");
      expect($("#site #app-runtime")).toBeNull();
      expect($("#site #app-command")).not.toBeNull();
    } finally {
      w.mockSnap.sites.pop();
      delete w.mockSnap.runtimes.dotnet;
      await state();
    }
  });

  test("a Go app on the developer's own Go says so in Runs on and in its version picker", async () => {
    w.mockSnap.sites.push(w.mockSite("svc", "go", { runtime_version: "system" }));
    w.mockSnap.sites.push(w.mockSite("ferris", "laravel-rust", { runtime_version: "system" }));
    w.mockSnap.kinds.push(["go", "Go"], ["laravel-rust", "Laravel Rust"]);
    w.mockSnap.runtimes.go = ["system", "1.27.2"];
    w.mockSnap.own_runtimes = {
      go: { version: "1.26.0", dir: "/usr/local/go/bin" },
      rust: { version: "1.99.0", dir: "/Users/x/.cargo/bin" },
    };
    const state = async () => {
      await (await import("../src/app")).call("state");
      await wait(40);
    };
    try {
      await state();
      await select("svc");
      expect($('#site [data-field="runtime"]').textContent).toBe("Go (your own, 1.26.0)");
      const options = [...($("#site #app-runtime") as HTMLSelectElement).options].map((o) => [o.textContent, o.value]);
      expect(options).toEqual([
        ["Automatic (your own, 1.26.0)", ""],
        ["Your own, 1.26.0", "system"],
        ["1.27.2", "1.27.2"],
      ]);
      // "Laravel Rust", not "Laravel Rust on Rust".
      await select("ferris");
      expect($('#site [data-field="runtime"]').textContent).toBe("Laravel Rust (your own Rust, 1.99.0)");
      // Your own counts as installed: nothing to install.
      expect($('#site [data-field="runtime"] .inline-action')).toBeNull();
    } finally {
      w.mockSnap.sites.splice(-2);
      w.mockSnap.kinds.splice(-2);
      delete w.mockSnap.runtimes.go;
      delete w.mockSnap.own_runtimes;
      await state();
    }
  });

  test("a Rust or Go app with none installs the newest version Settings offers from Runs on", async () => {
    w.mockSnap.sites.push(
      w.mockSite("tracker", "rust", { runtime_version: null }),
      w.mockSite("gopher", "laravel-go", { runtime_version: null }),
      w.mockSite("pinned", "go", { runtime_version: "1.26.8" }),
    );
    w.mockSnap.kinds.push(["rust", "Rust"], ["laravel-go", "Laravel Go"], ["go", "Go"]);
    const state = async () => {
      await (await import("../src/app")).call("state");
      await wait(40);
    };
    const button = () => $('#site [data-field="runtime"] .inline-action') as HTMLButtonElement;
    try {
      await state();
      await select("tracker");
      expect($('#site [data-field="runtime"]').textContent).toBe("Rust (not installed) Install Rust");
      w.mockDelay = { runtime_install: 300 };
      button().click();
      await wait(30);
      // Busy until it's in, also across a redraw.
      expect([button().textContent, button().disabled]).toEqual(["Installing Rust…", true]);
      await state();
      expect([button().textContent, button().disabled]).toEqual(["Installing Rust…", true]);
      await wait(350);
      expect(calls("runtime_install").at(-1)![1]).toEqual({ id: "rust", version: "stable" });
      expect(button().textContent).toBe("Install Rust");
      await select("gopher");
      expect(button().textContent).toBe("Install Go");
      button().click();
      await wait(400);
      expect(calls("runtime_install").at(-1)![1]).toEqual({ id: "go", version: "1.27.2" });
      // A failed install is said under the app's name, as Install PHP's.
      delete w.mockDelay;
      w.mockFail = { runtime_install: "go.dev didn't answer" };
      button().click();
      await wait(80);
      expect($("#site .run-error").textContent).toBe("go.dev didn't answer");
      expect(button().textContent).toBe("Install Go");
      await select("pinned");
      expect(button()).toBeNull();
    } finally {
      delete w.mockFail;
      delete w.mockDelay;
      w.mockSnap.sites.splice(-3);
      w.mockSnap.kinds.splice(-3);
      await state();
    }
  });

  test("Rebuild on save: a switch for plain Rust and Go apps, with their kind's files, saved when turned", async () => {
    w.mockSnap.sites.push(w.mockSite("tracker", "rust", { rebuild: true }), w.mockSite("svc", "go"), w.mockSite("ferris", "laravel-rust"));
    w.mockSnap.kinds.push(["rust", "Rust"], ["go", "Go"], ["laravel-rust", "Laravel Rust"]);
    const state = async () => {
      await (await import("../src/app")).call("state");
      await wait(40);
    };
    const row = () => $("#site .rebuild-row");
    const box = () => $("#site #app-rebuild") as HTMLInputElement;
    try {
      await state();
      await select("tracker");
      $('.tabs [data-tab="settings"]').click();
      expect(row().querySelector("label")!.textContent).toBe("Rebuild on save");
      expect(row().querySelector(".rebuild-hint")!.textContent).toBe(
        "Rebuilds and restarts the app when you save a .rs file, Cargo.toml or .env; its open pages reload.",
      );
      expect(box().checked).toBe(true);
      box().checked = false;
      box().dispatchEvent(new Event("change"));
      await wait(40);
      expect(calls("set_app").at(-1)![1]).toEqual({ site: "tracker", rebuild: false });
      expect(box().checked).toBe(false);
      await select("svc");
      expect(row().querySelector(".rebuild-hint")!.textContent).toBe(
        "Rebuilds and restarts the app when you save a .go file, go.mod or .env; its open pages reload.",
      );
      // Laravel Rust and Go rebuild under their own watcher; Node apps under theirs.
      await select("ferris");
      expect(row()).toBeNull();
      await select("vuefinder");
      expect(row()).toBeNull();
    } finally {
      $('.tabs [data-tab="overview"]').click();
      w.mockSnap.sites.splice(-3);
      w.mockSnap.kinds.splice(-3);
      await state();
    }
  });

  test("an app whose build failed: its row is red and says so, with the first error", async () => {
    w.mockSnap.sites.push(w.mockSite("tracker", "rust", { command: "cargo run", port: 41000 }));
    w.mockSnap.kinds.push(["rust", "Rust"]);
    w.mockOv.tracker = {
      rows: [
        w.mockRow({
          name: "server",
          command: "cargo run",
          source: "anvil",
          server: true,
          kind: "server",
          main: true,
          port: 41000,
          crashed: { code: null, at: Math.floor(Date.now() / 1000) - 5 },
          failed: true,
          last: "error[E0425]: cannot find value `y` in this scope (src/main.rs:6:5)",
        }),
      ],
      commands: [],
      containers: null,
      docker_error: null,
      hidden: [],
    };
    try {
      await (await import("../src/app")).call("state");
      await select("tracker");
      const proc = $(".run-card .proc");
      expect(proc.classList.contains("crashed")).toBe(true);
      expect(proc.querySelector(".dot")!.className).toBe("dot bad");
      // Not "ended by a signal": a Laravel app's watcher still runs.
      expect(proc.querySelector(".proc-end .up")!.textContent).toMatch(/^build failed · /);
      expect($(".run-card .run-card-count").textContent).toBe("1 crashed");
      // Dev: a plain app's ended, so ✕ dismisses; a Laravel app's watcher runs on, so ■ stops.
      const button = (label: string) => $$(".dev-head button").find((b) => b.getAttribute("aria-label") === label);
      $('.tabs [data-tab="dev"]').click();
      await wait(80);
      $('.dev-item[data-key="app"]').click();
      await wait(80);
      expect($(".dev-head .dev-exit.bad").textContent).toBe("build failed");
      expect(button("Dismiss server")).toBeTruthy();
      // The keys and the right-click menu go with ■/✕: Start here, Stop once a watcher runs.
      const press = async (key: string) => {
        const before = calls("app_run").length;
        $(".dev-list").dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
        await wait(80);
        return calls("app_run")
          .slice(before)
          .map(([, a]) => a.action);
      };
      const menu = async () => {
        $('.dev-item[data-key="app"]').dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
        await wait();
        return (w.mockMenu as any[]).map((i) => i.text ?? i.item);
      };
      expect(await press("x")).toEqual([]);
      expect(await press("s")).toEqual(["start"]);
      expect(await menu()).toContain("Start");
      expect(await menu()).not.toContain("Stop");
      w.mockOv.tracker.rows[0].pid = 4242;
      await (await import("../src/app")).call("state");
      $('.dev-item[data-key="app"]').click();
      await wait(80);
      expect(button("Dismiss server")).toBeUndefined();
      expect(button("Stop server")).toBeTruthy();
      expect(await press("x")).toEqual(["stop"]);
      expect(await press("s")).toEqual([]);
      expect((await menu()).slice(0, 2)).toEqual(["Stop", "Restart"]);
      expect(await menu()).not.toContain("Start");
      // r on All restarts it too: it's the row that needs a build.
      $('.dev-item[data-key="all"]').click();
      await wait(80);
      expect(await press("r")).toEqual(["restart"]);
    } finally {
      $('.tabs [data-tab="overview"]').click();
      delete w.mockOv.tracker;
      w.mockSnap.sites.pop();
      w.mockSnap.kinds.pop();
      await (await import("../src/app")).call("state");
    }
  });

  test("a change that restarts the running app says so beside the field; stopped, nothing; refused, why", async () => {
    const state = async () => {
      await (await import("../src/app")).call("state");
      await wait(40);
    };
    const change = async (sel: string, value: string) => {
      const input = $(`#site ${sel}`) as HTMLInputElement;
      input.value = value;
      input.dispatchEvent(new Event("change"));
      const during = input.parentElement!.querySelector(".field-note")?.textContent ?? null;
      await wait(60);
      return [during, $(`#site ${sel}`).parentElement!.querySelector(".field-note")?.textContent ?? null];
    };
    const site = w.mockSnap.sites.find((x) => x.name === "vuefinder");
    const was = { command: site.command, command_custom: site.command_custom, port: site.port };
    w.mockSnap.app_states.vuefinder = "running";
    try {
      await state();
      await select("vuefinder");
      $('.tabs [data-tab="settings"]').click();
      await wait(60);
      expect(await change("#app-command", "pnpm dev --host")).toEqual(["Restarting vuefinder…", "Applied; vuefinder restarted."]);
      expect(calls("set_app").at(-1)![1]).toEqual({ site: "vuefinder", command: "pnpm dev --host" });
      expect(await change("#app-port", "5174")).toEqual(["Restarting vuefinder…", "Applied; vuefinder restarted."]);
      w.mockSetAppFail = "Port 5174 is taken by another app";
      expect(await change("#app-port", "5175")).toEqual(["Restarting vuefinder…", "Port 5174 is taken by another app"]);
      expect($("#site #app-port").parentElement!.querySelector(".field-note")!.classList.contains("error-text")).toBe(true);
      delete w.mockSetAppFail;
      delete w.mockSnap.app_states.vuefinder;
      await state();
      expect(await change("#app-port", "5176")).toEqual([null, null]);
    } finally {
      delete w.mockSetAppFail;
      delete w.mockSnap.app_states.vuefinder;
      Object.assign(site, was);
      await state();
      $('.tabs [data-tab="overview"]').click();
    }
  });
});

describe("worktrees", () => {
  const wt = "shop--feature-x";
  const sheetOpen = () => ($("#ask") as HTMLDialogElement).open;
  const view = (o = {}) => ({
    db: "copy",
    choices: ["copy"],
    prepared: true,
    database: "shop_feature_x",
    main_database: "shop",
    pending: false,
    preparing: null,
    compose: false,
    cached_config: false,
    error: null,
    copies: ["shop_feature_x"],
    adopted: false,
    missing: { copy: [], installs: [] },
    same: [],
    ...o,
  });
  const ovText = () => $('[data-panel="overview"]').textContent!;
  const dbRow = () => $$('[data-panel="overview"] .row').find((r) => r.querySelector("dt")?.textContent === "Database")!;
  async function show(o = {}, name = wt) {
    w.mockSnap.worktrees = { [wt]: view(o) };
    await (await import("../src/app")).call("state");
    await wait(40);
    await select(name);
  }
  beforeAll(() => {
    w.mockSnap.sites.push(
      w.mockSite(wt, "laravel", {
        worktree_of: "shop",
        branch: "feature/login",
        path: `/Users/x/Sites/${wt}`,
        root: `/Users/x/Sites/${wt}/public`,
      }),
    );
  });

  test("a worktree's Overview: what it is, its own database with the choice, what stays shared", async () => {
    await show();
    // The header says whose worktree it is, its mark a branch; no line of its own.
    expect($("#site .meta").textContent).toContain("worktree of shop");
    expect($("#site .site-title .mark").classList.contains("wt-mark")).toBe(true);
    expect($('[data-panel="overview"] .worktree-of')).toBeNull();
    expect(dbRow().querySelector("dd")!.firstChild!.textContent).toBe("shop_feature_x (copy of shop)");
    // Made already: nothing left to choose, nothing that would remake it.
    expect(dbRow().querySelector("select")).toBeNull();
    expect(dbRow().textContent).not.toContain("Share");
    expect(ovText()).toContain("S3 buckets and search indexes are shared with shop");
    expect(ovText()).not.toContain("Docker services");
    expect(ovText()).not.toContain("config:clear");
    expect(dbRow().querySelector("button")).toBeNull(); // made already: no Prepare
  });

  test("the database row says which it is, with no choice to make; check warns with Rewrite, confirmed first", async () => {
    await show({ pending: true, prepared: false, copies: [], db: "empty", choices: ["copy", "empty"] });
    expect(dbRow().querySelector("dd")!.firstChild!.textContent).toBe("shop_feature_x (empty)");
    expect(dbRow().querySelector("select")).toBeNull();
    const env = () => $$('[data-panel="overview"] .row').find((r) => r.querySelector("dt")?.textContent === "Env");
    expect(env()).toBeUndefined();
    w.mockRewriteFail = "shop--feature-x has none of the env files its hooks copy";
    try {
      await show({ same: ["DB_DATABASE", "SESSION_COOKIE"] });
      expect(env()!.textContent).toContain("DB_DATABASE, SESSION_COOKIE have shop's value in its env files");
      (env()!.querySelector("button") as HTMLButtonElement).click();
      await wait();
      expect($(".pop-confirm").textContent).toContain("Only those lines change");
      expect(calls("worktree_rewrite").length).toBe(0);
      ($(".pop-confirm .primary") as HTMLButtonElement).click();
      await wait(80);
      expect(calls("worktree_rewrite").at(-1)![1]).toEqual({ site: wt });
      expect(env()!.textContent).toContain("has none of the env files its hooks copy");
    } finally {
      delete w.mockRewriteFail;
    }
  });

  test("Docker services and a cached config each get one line", async () => {
    await show({ compose: true, cached_config: true });
    expect(ovText()).toContain("Anvil doesn't start this worktree's Docker services");
    expect(ovText()).toContain("Cached config ignores the worktree's database; run php artisan config:clear");
  });

  test("Prepare database while it isn't made yet, with the preparing line inline", async () => {
    await show({ pending: true, copies: [] });
    const b = [...dbRow().querySelectorAll("button")].find((x) => x.textContent === "Prepare database") as HTMLButtonElement;
    expect(b).toBeTruthy();
    w.mockDelay = { worktree_prepare: 150 };
    b.click();
    await wait(40);
    expect(b.disabled).toBe(true);
    await wait(200);
    w.mockDelay = {};
    expect(calls("worktree_prepare").at(-1)![1]).toEqual({ site: wt });
    // A copy under way (from Start or this button) shows its line in place of the button.
    await show({ pending: true, copies: [], preparing: "Anvil: preparing shop_feature_x (copy of shop)" });
    expect(dbRow().textContent).toContain("Anvil: preparing shop_feature_x (copy of shop)");
    expect(dbRow().querySelector("button")).toBeNull();
    // A failure shows next to the button.
    w.mockPrepareFail = "Start mysql to prepare shop_feature_x";
    await show({ pending: true, copies: [] });
    (dbRow().querySelector("button") as HTMLButtonElement).click();
    await wait(80);
    expect(dbRow().textContent).toContain("Start mysql to prepare shop_feature_x");
    delete w.mockPrepareFail;
  });

  test("a database that is there but isn't Anvil's: Use existing, confirmed first", async () => {
    w.mockPrepareFail = "shop_feature_x already exists and Anvil didn't make it";
    try {
      await show({ pending: true, prepared: false, copies: [] });
      (dbRow().querySelector("button") as HTMLButtonElement).click();
      await wait(80);
      const use = [...dbRow().querySelectorAll("button")].find((b) => b.textContent === "Use existing shop_feature_x") as HTMLButtonElement;
      expect(use).toBeTruthy();
      use.click();
      await wait();
      expect($(".pop-confirm").textContent).toContain("Use shop_feature_x for this worktree?");
      expect(calls("worktree_adopt").length).toBe(0);
      ($(".pop-confirm .primary") as HTMLButtonElement).click();
      await wait(60);
      expect(calls("worktree_adopt").at(-1)![1]).toEqual({ site: wt });
    } finally {
      delete w.mockPrepareFail;
    }
    // Used: the line says so.
    await show({ adopted: true });
    expect(dbRow().querySelector("dd")!.firstChild!.textContent).toBe("shop_feature_x (existing)");
  });

  test("a worktree without .env or packages: Copy .env, and installs confirmed before they run", async () => {
    const setup = () => $$('[data-panel="overview"] .row').find((r) => r.querySelector("dt")?.textContent === "Setup")!;
    await show();
    expect(setup()).toBeUndefined();
    await show({
      missing: {
        copy: [".env"],
        installs: [
          ["composer", "composer install"],
          ["js", "pnpm install"],
        ],
      },
    });
    const btn = (t: string) => [...setup().querySelectorAll("button")].find((b) => b.textContent === t) as HTMLButtonElement;
    btn("Copy .env from shop").click();
    await wait(60);
    expect(calls("worktree_copy_files").at(-1)![1]).toEqual({ site: wt });
    btn("composer install").click();
    await wait();
    expect($(".pop-confirm").textContent).toContain(`Run composer install in ${wt}?`);
    expect(calls("worktree_install").length).toBe(0);
    ($(".pop-confirm .primary") as HTMLButtonElement).click();
    await wait(60);
    expect(calls("worktree_install").at(-1)![1]).toEqual({ site: wt, what: "composer" });
    expect(btn("pnpm install")).toBeTruthy();
  });

  test("the Git tab has New Worktree… for an app's own folder, not for a worktree", async () => {
    const gitButtons = () => [...$$('[data-panel="git"] button')].map((b) => b.textContent);
    await show({}, "shop");
    await wait(80);
    expect(gitButtons()).toContain("New Worktree…");
    ($$('[data-panel="git"] button').find((b) => b.textContent === "New Worktree…") as HTMLButtonElement).click();
    await wait();
    expect(sheetOpen()).toBe(true);
    expect($("#ask-label").textContent).toBe("New worktree of shop");
    // Create says it works while git and the copied files take their time; a refusal stays.
    ($("#ask-input") as HTMLInputElement).value = "feature/y";
    w.mockDelay = { worktree_add: 100 };
    w.mockAddFail = "/Users/x/Sites/shop--feature-y already exists";
    $("#ask-form").dispatchEvent(new Event("submit", { cancelable: true }));
    await wait(30);
    expect($("#ask-ok").textContent).toBe("Creating…");
    await wait(120);
    expect($("#ask-ok").textContent).toBe("Create");
    expect($("#ask-error").textContent).toContain("already exists");
    w.mockDelay = {};
    delete w.mockAddFail;
    $("#ask-cancel").click();
    expect(sheetOpen()).toBe(false);
    await select(wt);
    await wait(80);
    expect(gitButtons()).not.toContain("New Worktree…");
  });

  test("New Worktree… is offered for a linked app that isn't an alias", async () => {
    w.mockSnap.sites.push(w.mockSite("linked-app", "laravel", { linked: true, path: "/Users/x/elsewhere/linked-app", parked_in: null }));
    try {
      await show({}, "linked-app");
      $$("#list [data-name]")
        .find((r) => r.dataset.name === "linked-app")!
        .dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
      await wait(80);
      expect((w.mockMenu as any[]).map((i) => i.text)).toContain("New Worktree…");
    } finally {
      w.mockSnap.sites.pop();
    }
  });

  test("the main app's Overview: a database left from a removed worktree, Delete (confirmed) or Keep", async () => {
    w.mockSnap.leftovers = [{ app: "shop", worktree: "x", service: "mysql", database: "blog" }];
    try {
      await show({}, "shop");
      await wait(80);
      const row = $$('[data-panel="overview"] .leftover')[0];
      expect(row.firstChild!.textContent).toBe("Database left from x (1.0 MB)");
      const [del, keep] = [...row.querySelectorAll("button")] as HTMLButtonElement[];
      expect([del.textContent, keep.textContent]).toEqual(["Delete", "Keep"]);
      del.click();
      await wait();
      expect($(".pop-confirm").textContent).toContain("Delete blog?");
      expect(calls("leftover_drop").length).toBe(0);
      ($(".pop-confirm .primary") as HTMLButtonElement).click();
      await wait(60);
      expect(calls("leftover_drop").at(-1)![1]).toEqual({ service: "mysql", database: "blog" });
      keep.click();
      await wait(60);
      expect(calls("leftover_keep").at(-1)![1]).toEqual({ app: "shop", worktree: "x" });
    } finally {
      delete w.mockSnap.leftovers;
    }
  });

  const menuItem = (items: any[], text: string): any => {
    for (const i of items) {
      if (i.text === text) return i;
      const found = i.items && menuItem(i.items, text);
      if (found) return found;
    }
  };
  const openMenu = async (text: string) => {
    $('#list [data-name="shop"]').dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait(80);
    menuItem(w.mockMenu, text).action();
    await wait();
  };
  const openNew = async () => {
    await show({}, "shop");
    await openMenu("New Worktree…");
  };
  const checks = () => $$("#ask-checks input") as HTMLInputElement[];
  const submit = async () => {
    $("#ask-form").dispatchEvent(new Event("submit"));
    await wait(80);
  };

  test("New Worktree… is a sheet: the branch, said to be existing or new, Copy the database too as the hooks set it", async () => {
    w.mockNewDb = { can_copy: true, copy: true, main_database: "shop" };
    try {
      await openNew();
      expect(sheetOpen()).toBe(true);
      expect($("#ask").classList.contains("sheet")).toBe(true);
      expect($("#ask-label").textContent).toBe("New worktree of shop");
      expect($("#ask-ok").textContent).toBe("Create");
      // No "New branch" box: a name that isn't a branch yet is made.
      expect($$("#ask-checks label").map((l) => l.textContent!.trim())).toEqual(["Copy the database too"]);
      expect(checks().map((c) => c.checked)).toEqual([true]);
      const input = $("#ask-input") as HTMLInputElement;
      input.value = "feature/login";
      input.dispatchEvent(new Event("input"));
      expect($("#ask-hint").textContent).toBe("Existing branch · shop--feature-login.test");
      input.value = "feature-a";
      input.dispatchEvent(new Event("input"));
      expect($("#ask-hint").textContent).toBe("New branch · shop--feature-a.test");
      input.value = "feature/login";
      checks()[0].checked = false;
      // Refused: said in the sheet, which stays open.
      w.mockAddFail = "/Users/x/Sites/shop--feature-login already exists";
      await submit();
      expect(sheetOpen()).toBe(true);
      expect($("#ask-error").hidden).toBe(false);
      expect($("#ask-error").textContent).toContain("already exists");
      delete w.mockAddFail;
      await submit();
      expect(calls("worktree_add").at(-1)![1]).toEqual({ site: "shop", branch: "feature/login", new: false, copyDb: false });
      expect(sheetOpen()).toBe(false);
    } finally {
      delete w.mockNewDb;
      delete w.mockAddFail;
      w.mockSnap.sites = w.mockSnap.sites.filter((x) => x.name !== "shop--feature-login");
    }
  });

  test("New Worktree… shows the database checkbox only when main's can be copied", async () => {
    try {
      w.mockNewDb = { can_copy: false, copy: false, main_database: "shop" };
      await openNew();
      expect(checks().length).toBe(0);
      $("#ask-cancel").click();
      w.mockNewDb = { can_copy: true, copy: false, main_database: null };
      await openNew();
      expect(checks().length).toBe(0);
      ($("#ask-input") as HTMLInputElement).value = "x";
      await submit();
      expect(calls("worktree_add").at(-1)![1]).toEqual({ site: "shop", branch: "x", new: true, copyDb: null });
    } finally {
      delete w.mockNewDb;
      w.mockSnap.sites = w.mockSnap.sites.filter((x) => x.name !== "shop--x");
    }
  });

  test("after New Worktree, its after-create commands are offered and run only on Run", async () => {
    w.mockNewDb = { can_copy: true, copy: false, main_database: "shop" };
    w.mockAfter = ["composer install", "php artisan migrate"];
    try {
      await openNew();
      ($("#ask-input") as HTMLInputElement).value = "hooks";
      await submit();
      expect(sheetOpen()).toBe(true);
      expect($("#ask-label").textContent).toBe("shop--hooks is ready");
      expect($$("#ask-body li").map((l) => l.textContent)).toEqual(["composer install", "php artisan migrate"]);
      expect($("#ask-field").hidden).toBe(true);
      expect(calls("worktree_after_create").length).toBe(0);
      expect($("#ask-ok").textContent).toBe("Run");
      // It starts on Cancel: a held Return runs nothing.
      expect(document.activeElement).toBe($("#ask-cancel"));
      expect(calls("worktree_after_create_list").at(-1)![1]).toEqual({ site: "shop--hooks" });
      await submit();
      expect(calls("worktree_after_create").at(-1)![1]).toEqual({
        site: "shop--hooks",
        commands: ["composer install", "php artisan migrate"],
      });
      expect(sheetOpen()).toBe(false);
    } finally {
      delete w.mockNewDb;
      delete w.mockAfter;
      w.mockSnap.sites = w.mockSnap.sites.filter((x) => x.name !== "shop--hooks");
    }
  });

  test("after New Worktree, a failed after-create list shows in the sheet, and Try again lists them", async () => {
    w.mockNewDb = { can_copy: true, copy: false, main_database: "shop" };
    w.mockAfterListFail = "this app: keys isn't a hooks field";
    const ran = calls("worktree_after_create").length;
    try {
      await openNew();
      ($("#ask-input") as HTMLInputElement).value = "broken";
      await submit();
      expect(sheetOpen()).toBe(true);
      expect($("#ask-label").textContent).toBe("shop--broken is ready");
      expect($("#ask-error").hidden).toBe(false);
      expect($("#ask-error").textContent).toBe("this app: keys isn't a hooks field");
      expect($("#ask-ok").textContent).toBe("Try again");
      // Still failing: the error stays, the sheet too.
      await submit();
      expect(sheetOpen()).toBe(true);
      delete w.mockAfterListFail;
      w.mockAfter = ["composer install"];
      await submit();
      expect(sheetOpen()).toBe(true);
      expect($("#ask-error").hidden).toBe(true);
      expect($$("#ask-body li").map((l) => l.textContent)).toEqual(["composer install"]);
      expect($("#ask-ok").textContent).toBe("Run");
      expect(calls("worktree_after_create").length).toBe(ran);
    } finally {
      delete w.mockNewDb;
      delete w.mockAfter;
      delete w.mockAfterListFail;
      $("#ask-cancel").click();
      w.mockSnap.sites = w.mockSnap.sites.filter((x) => x.name !== "shop--broken");
    }
  });

  test("Add Alias and New Group are the same sheet, with their errors inline", async () => {
    await show({}, "shop");
    const cases: [string, string, string, string][] = [
      ["Add Alias…", "New domain for shop", "add_alias", "alias"],
      ["New Group…", "Group for shop", "set_group", "group"],
    ];
    for (const [item, title, cmd, arg] of cases) {
      await openMenu(item);
      expect(sheetOpen()).toBe(true);
      expect([$("#ask-label").textContent, $("#ask-ok").textContent]).toEqual([title, "Add"]);
      expect(checks().length).toBe(0);
      ($("#ask-input") as HTMLInputElement).value = "admin.shop";
      w.mockAskFail = "That name is taken";
      await submit();
      expect(sheetOpen()).toBe(true);
      expect($("#ask-error").textContent).toBe("That name is taken");
      delete w.mockAskFail;
      await submit();
      expect(calls(cmd).at(-1)![1]).toEqual({ site: "shop", [arg]: "admin.shop" });
      expect(sheetOpen()).toBe(false);
    }
  });

  test("the Settings tab's Worktrees section: a checklist, its source as a tag, Customize… opens the editors in a sheet, Done and Reset to preset", async () => {
    w.mockProblems = ["this app: copyy isn't a hooks field, or its value isn't the right kind"];
    await show({}, "shop");
    await wait(80);
    const box = $('[data-panel="settings"] .wt-hooks');
    expect(box.hidden).toBe(false);
    expect(box.querySelector(".error-text:not([hidden])")!.textContent).toBe(
      "this app: copyy isn't a hooks field, or its value isn't the right kind",
    );
    delete w.mockProblems;
    // Closed: a lead, a checklist (env key names on hover), the offered commands in one line;
    // where it comes from as a tag, the sentence on hover; Customize… at the top.
    const btn = (t: string) => [...box.querySelectorAll("button")].find((b) => b.textContent === t) as HTMLButtonElement;
    expect(box.querySelector(".wt-lead")!.textContent).toBe("A new worktree of this app gets:");
    const gets = [...box.querySelectorAll(".wt-gets li")] as HTMLElement[];
    expect(gets.map((li) => li.textContent)).toEqual([".env copied", "Its own empty database", "Its own address"]);
    expect(gets.map((li) => li.title)).toEqual(["", "Set in DB_DATABASE", "Set in APP_URL"]);
    expect(box.querySelector(".wt-offers")!.textContent).toBe("Then offers: composer install");
    const tag = box.querySelector(".wt-tag") as HTMLElement;
    expect(tag.textContent).toBe("Changed for this app");
    expect(tag.title).toBe("Changed for this app; the rest from the Laravel preset and .anvil.toml");
    expect(box.querySelector(".wt-head .wt-toggle")!.textContent).toBe("Customize…");
    expect(btn("Done")).toBeUndefined();
    expect(box.querySelectorAll(".row").length).toBe(1);
    expect(box.querySelector("textarea")).toBeNull();
    btn("Customize…").click();
    await wait(60);
    // The editors open in a sheet; the section keeps its summary.
    const sheet = $(".wt-sheet") as HTMLDialogElement;
    expect(sheet.open).toBe(true);
    expect(box.querySelectorAll(".row").length).toBe(1);
    const sbtn = (t: string) => [...sheet.querySelectorAll("button")].find((b) => b.textContent === t) as HTMLButtonElement;
    const rows = [...sheet.querySelectorAll(".row")].map((r) => r.querySelector("dt")!.textContent);
    expect(rows).toEqual(["Copy files", "Database", "Env keys", "After create"]);
    expect(sheet.querySelector(".wt-lead")!.textContent).toBe("Changes save as you make them, for this app only.");
    // The footer: Reset to preset as this app has its own changes, and Done.
    expect([...sheet.querySelectorAll(".sheet-actions button")].map((b) => b.textContent)).toEqual(["Reset to preset", "Done"]);
    const [copy, db, keys, after] = [...sheet.querySelectorAll(".hk")] as HTMLElement[];
    // Copy files: a row per path with ×, Add.
    (copy.querySelector(".hk-add input") as HTMLInputElement).value = ".env.local";
    (copy.querySelector(".hk-add .inline-action:last-child") as HTMLButtonElement).click();
    await wait(60);
    expect(calls("set_app_hooks").at(-1)![1]).toEqual({ site: "shop", field: "copy", value: [".env", ".env.local"] });
    // Database: a switch, off for an empty one.
    const sw = db.querySelector('input[role="switch"]') as HTMLInputElement;
    expect(sw.checked).toBe(false);
    sw.checked = true;
    sw.dispatchEvent(new Event("change"));
    await wait(60);
    expect(calls("set_app_hooks").at(-1)![1]).toEqual({ site: "shop", field: "copy_database", value: true });
    // Env keys: a plain chooser, no placeholders to learn; Custom… takes free text.
    const keysBox = () => [...sheet.querySelectorAll(".hk")][2] as HTMLElement;
    const sels = [...keys.querySelectorAll("select")] as HTMLSelectElement[];
    expect(sels.map((s) => s.selectedOptions[0].textContent)).toEqual([
      "This worktree’s address",
      "This worktree’s database",
      "This worktree’s database",
    ]);
    sels[0].value = "{prefix}";
    sels[0].dispatchEvent(new Event("change"));
    await wait(60);
    expect(calls("set_app_hooks").at(-1)![1]).toEqual({ site: "shop", field: "keys", value: { APP_URL: "{prefix}", DB_DATABASE: "{db}" } });
    const add = keysBox().querySelector(".hk-add")!;
    (add.querySelector("input.hk-key") as HTMLInputElement).value = "A";
    const sel = add.querySelector("select") as HTMLSelectElement;
    sel.value = "";
    sel.dispatchEvent(new Event("change"));
    const custom = add.querySelector(".hk-custom") as HTMLInputElement;
    expect(custom.hidden).toBe(false);
    custom.value = "{nope}";
    w.mockHooksFail = "A: {nope} isn't one of {db}, {url}, {prefix}, {port}, {name}";
    (add.querySelector(".inline-action:last-child") as HTMLButtonElement).click();
    await wait(60);
    expect(calls("set_app_hooks").at(-1)![1]).toEqual({
      site: "shop",
      field: "keys",
      value: { APP_URL: "{url}", DB_DATABASE: "{db}", A: "{nope}" },
    });
    // Refused: said in its row, the typed value kept.
    expect(keysBox().querySelector(".error-text")!.textContent).toContain("isn't one of");
    expect(custom.value).toBe("{nope}");
    delete w.mockHooksFail;
    (keysBox().querySelector(".hk-row .hk-x") as HTMLButtonElement).click();
    await wait(60);
    expect(calls("set_app_hooks").at(-1)![1]).toEqual({ site: "shop", field: "keys", value: { DB_DATABASE: "{db}" } });
    // After create: {install} offered as Install packages (the lock file's command).
    expect(after.textContent).not.toContain("{install}");
    ([...after.querySelectorAll("button")].find((b) => b.textContent === "Add Package Install") as HTMLButtonElement).click();
    await wait(60);
    expect(calls("set_app_hooks").at(-1)![1]).toEqual({ site: "shop", field: "after_create", value: ["composer install", "{install}"] });
    sbtn("Reset to preset").click();
    await wait(60);
    expect(calls("set_app_hooks").at(-1)![1]).toEqual({ site: "shop", field: null, value: null });
    sbtn("Done").click();
    await wait(60);
    expect(sheet.open).toBe(false);
    expect(box.querySelectorAll(".row").length).toBe(1);
  });

  test("hooks said plainly: {install} as the lock file's command, left out without one", async () => {
    const { summary, command } = await import("../src/hooksform");
    expect(command("{install}", "pnpm install")).toBe("Install packages (pnpm install)");
    expect(command("{install}")).toBe("Install packages (the lock file’s install)");
    const h = { copy: [], copy_database: true, keys: {}, after_create: ["{install}", "php artisan migrate"] };
    expect(summary(h, null)).toEqual({
      gets: [{ text: "No files copied" }, { text: "Its own database, a copy of main’s" }],
      offers: "Then offers: php artisan migrate",
    });
    expect(summary(h, "npm ci").offers).toBe("Then offers: npm ci · php artisan migrate");
    // Keys said by what they give it; the database ones go with the database line.
    const k = {
      copy: [".env", ".env.local"],
      keys: { APP_URL: "{url}", DB_URL: "{db}", CACHE_PREFIX: "{prefix}", REDIS_PREFIX: "{prefix}" },
      after_create: [],
    };
    expect(summary(k, null)).toEqual({
      gets: [
        { text: ".env and .env.local copied" },
        { text: "Its own empty database", title: "Set in DB_URL" },
        { text: "Its own address and cache prefix", title: "Set in APP_URL, CACHE_PREFIX, REDIS_PREFIX" },
      ],
      offers: null,
    });
  });

  test("Remove Worktree… says what's uncommitted, offers to delete its database, and removes anyway", async () => {
    await show();
    $(`#list [data-name="${wt}"]`).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait(80);
    const texts = (w.mockMenu as any[]).map((i) => i.text);
    expect(texts).not.toContain("New Worktree…");
    (w.mockMenu as any[]).find((i) => i.text === "Remove Worktree…").action();
    await wait(60);
    const pop = $(".pop-confirm");
    expect(pop.textContent).toContain("3 uncommitted changes");
    expect(pop.textContent).toContain("Also delete shop_feature_x");
    const yes = $(".pop-confirm .primary") as HTMLButtonElement;
    expect(yes.textContent).toBe("Remove anyway");
    expect(calls("worktree_remove").length).toBe(0);
    ($(".pop-confirm input[type=checkbox]") as HTMLInputElement).checked = true;
    w.mockDelay = { worktree_remove: 120 };
    yes.click();
    await wait(40);
    // While it works the row says so, not only once the folder is gone.
    expect($(`#list [data-name="${wt}"] .removing`).textContent).toBe("Removing…");
    await wait(150);
    w.mockDelay = {};
    expect(calls("worktree_remove").at(-1)![1]).toEqual({ site: wt, dropDb: true, force: true });
    expect($(`#list [data-name="${wt}"] .removing`)).toBeNull();
  });

  test("Remove Worktree… names the ignored data that goes with the folder", async () => {
    w.mockGitClean = true;
    w.mockLosses = ["database/database.sqlite", ".env"];
    try {
      await show({ copies: [] });
      $(`#list [data-name="${wt}"]`).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
      await wait(80);
      (w.mockMenu as any[]).find((i) => i.text === "Remove Worktree…").action();
      await wait(60);
      expect(calls("worktree_losses").at(-1)![1]).toEqual({ site: wt });
      const said = [...document.querySelectorAll(".pop-confirm p")].map((p) => p.textContent);
      expect(said[1]).toBe("These will be deleted with the folder: database/database.sqlite, .env.");
      expect($(".pop-confirm .primary").textContent).toBe("Remove");
    } finally {
      delete w.mockGitClean;
      delete w.mockLosses;
    }
  });

  test("Remove Worktree… on a clean worktree without a copy: just Remove", async () => {
    w.mockGitClean = true;
    try {
      await show({ copies: [] });
      $(`#list [data-name="${wt}"]`).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
      await wait(80);
      (w.mockMenu as any[]).find((i) => i.text === "Remove Worktree…").action();
      await wait(60);
      expect($(".pop-confirm .primary").textContent).toBe("Remove");
      expect($(".pop-confirm input[type=checkbox]")).toBeNull();
      ($(".pop-confirm .primary") as HTMLButtonElement).click();
      await wait(60);
      expect(calls("worktree_remove").at(-1)![1]).toEqual({ site: wt, dropDb: false, force: false });
    } finally {
      delete w.mockGitClean;
    }
  });

  test("Remove Worktree… refused (commits on no branch): says why in place, then Remove anyway", async () => {
    w.mockGitClean = true;
    w.mockRemoveFail = `${wt} has commits on no branch, lost with the worktree`;
    try {
      await show({ copies: [] });
      $(`#list [data-name="${wt}"]`).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
      await wait(80);
      (w.mockMenu as any[]).find((i) => i.text === "Remove Worktree…").action();
      await wait(60);
      ($(".pop-confirm .primary") as HTMLButtonElement).click();
      await wait(60);
      expect($(".pop-confirm").textContent).toContain("has commits on no branch, lost with the worktree");
      const yes = $(".pop-confirm .primary") as HTMLButtonElement;
      expect(yes.textContent).toBe("Remove anyway");
      yes.click();
      await wait(60);
      expect(calls("worktree_remove").at(-1)![1]).toEqual({ site: wt, dropDb: false, force: true });
    } finally {
      delete w.mockGitClean;
      delete w.mockRemoveFail;
    }
  });
});

describe("sidebar worktrees", () => {
  const mk = (slug: string, branch: string) =>
    w.mockSite(`shop--${slug}`, "laravel", {
      worktree_of: "shop",
      branch,
      path: `/Users/x/Sites/shop--${slug}`,
      aliases: [`admin--${slug}.test`],
    });
  let saved: any[];
  const refresh = async () => {
    await (await import("../src/app")).call("state");
    await wait(60);
  };
  beforeAll(async () => {
    saved = w.mockSnap.sites;
    w.mockSnap.sites = [...saved.filter((s) => !s.worktree_of), mk("feature-login", "feature/login"), mk("agent-1a2b", "agent/1a2b")];
    w.mockSnap.app_states = { "shop--feature-login": "running" };
    await refresh();
  });

  test("aliases leave the list; worktrees nest under their app with a branch mark", () => {
    // An alias is no row: its app's header lists it.
    expect($(`#list [data-name="admin.shop"]`)).toBeNull();
    expect($$("#list .kids .item").map((r) => r.dataset.name)).toEqual(["shop--agent-1a2b", "shop--feature-login"]);
    const kids = $$("#list .kids .item.child");
    expect(kids.map((k) => k.querySelector(".name")!.textContent)).toEqual(["agent/1a2b", "feature/login"]);
    // A bare branch glyph, no mark of an app's; green while it runs.
    expect(kids.map((k) => !!k.querySelector(".mark"))).toEqual([false, false]);
    expect(kids.map((k) => k.querySelector(".wt-glyph")!.classList.contains("on"))).toEqual([false, true]);
    const disc = $(`#list [data-name="shop"] .disclosure`);
    expect(disc.querySelector("svg")).toBeTruthy();
    expect(disc.querySelector(".count")!.textContent).toBe("2");
  });

  test("the header chip still lists an app's aliases, and a worktree's derived hosts", async () => {
    await select("shop");
    const chip = $("#site .alias-chip");
    expect(chip.textContent).toBe("+2");
    chip.click();
    expect($$(".alias-pop .alias-url").map((e) => e.textContent!.replace(/^https?:\/\//, ""))).toEqual([
      "shop.test",
      "admin.shop.test",
      "api.shop.test",
    ]);
    document.querySelector(".pop")?.remove();
    await select("shop--feature-login");
    $("#site .alias-chip").click();
    expect($$(".alias-pop .alias-url").map((e) => e.textContent)).toContain("admin--feature-login.test");
    document.querySelector(".pop")?.remove();
  });

  test("a folder or Compose project shows a grey folder or stack where an address's lock goes", async () => {
    expect($(`#list [data-name="notes"] .name .lock`)!.className).toBe("lock none");
    expect($(`#list [data-name="stack"] .name .lock`)!.className).toBe("lock none");
  });

  test("Logs and Packages are hidden while there's nothing in them", async () => {
    const [logs, pkgs] = [w.mockLogSources, w.mockPackages];
    try {
      w.mockLogSources = [];
      w.mockPackages = { ...pkgs, ecosystems: [] };
      await select("notes");
      await select("shop");
      await wait(60);
      expect($('#site .tabs [data-tab="logs"]').hidden).toBe(true);
      expect($('#site .tabs [data-tab="packages"]').hidden).toBe(true);
    } finally {
      w.mockLogSources = logs;
      w.mockPackages = pkgs;
      await select("notes");
      await select("shop");
      await wait(60);
    }
    expect($('#site .tabs [data-tab="logs"]').hidden).toBe(false);
    expect($('#site .tabs [data-tab="packages"]').hidden).toBe(false);
  });

  test("Overview › Aliases: a group of its own, a row per address that opens it, Remove confirmed in the row; a worktree's without Remove", async () => {
    const before = w.mockSnap.sites;
    try {
      await select("shop");
      const box = $('[data-panel="overview"] .aliases');
      expect(box.hidden).toBe(false);
      const rows = [...box.querySelectorAll<HTMLElement>(".row")];
      expect(rows.map((r) => r.querySelector(".alias-go")!.textContent)).toEqual(["admin.shop.test", "api.shop.test"]);
      // A green closed lock for HTTPS, a red open one for plain HTTP (api.shop).
      expect(rows.map((r) => r.querySelector(".lock")!.className)).toEqual(["lock on", "lock off"]);
      (rows[0].querySelector(".alias-go") as HTMLElement).click();
      expect(calls("open_url").at(-1)![1]).toEqual({ url: "https://admin.shop.test" });
      expect((box.querySelector(".aliases-add") as HTMLElement).hidden).toBe(false);
      (rows[0].querySelector(".alias-remove") as HTMLElement).click();
      expect(calls("remove_site").length).toBe(0);
      expect(rows[0].querySelector("dd")!.textContent).toBe("Remove this address? The folder stays.CancelRemove");
      expect($(".pop")).toBeNull();
      (rows[0].querySelectorAll(".alias-remove")[0] as HTMLElement).click();
      expect(rows[0].querySelector("dd")!.textContent).toBe("Remove");
      (rows[0].querySelector(".alias-remove") as HTMLElement).click();
      (rows[0].querySelector(".alias-remove.danger") as HTMLElement).click();
      await wait(60);
      expect(calls("remove_site").at(-1)![1]).toEqual({ site: "admin.shop" });
      await select("shop--feature-login");
      const wt = $('[data-panel="overview"] .aliases');
      expect(wt.querySelectorAll(".alias-remove").length).toBe(0);
      expect((wt.querySelector(".aliases-add") as HTMLElement).hidden).toBe(true);
      expect(wt.querySelector(".aliases-none")!.textContent).toBe("Added and removed on shop");
      (wt.querySelector(".aliases-none .app-link") as HTMLElement).click();
      await wait(60);
      expect($(`#list [data-name="shop"]`).getAttribute("aria-current")).toBe("true");
    } finally {
      w.mockSnap.sites = before;
      await refresh();
    }
  });

  test("a linked app keeps its worktrees under it, and its alias is no row of its own", async () => {
    const before = w.mockSnap.sites;
    const p = "/Users/x/Code/api";
    w.mockSnap.sites = [
      ...before,
      w.mockSite("api", "laravel", { linked: true, parked_in: null, path: p }),
      w.mockSite("backend", "laravel", { linked: true, parked_in: null, path: p }),
      w.mockSite("api--x", "laravel", {
        worktree_of: "api",
        branch: "x",
        parked_in: null,
        path: "/Users/x/Code/api-wt/x",
        aliases: ["backend--x.test"],
      }),
    ];
    try {
      await refresh();
      expect($(`#list [data-name="backend"]`)).toBeNull();
      const kids = $(`#list [data-name="api"]`).nextElementSibling!;
      expect([...kids.querySelectorAll<HTMLElement>(".item")].map((r) => r.dataset.name)).toEqual(["api--x"]);
      await select("api");
      expect($("#site .alias-chip").textContent).toBe("+1");
    } finally {
      w.mockSnap.sites = before;
      await refresh();
    }
  });

  test("a worktree whose app is gone still shows, as a plain row with its branch", async () => {
    w.mockSnap.sites = [
      ...w.mockSnap.sites,
      w.mockSite("lost--fix", "laravel", { worktree_of: "lost", branch: "fix/it", path: "/Users/x/Sites/lost--fix" }),
    ];
    await refresh();
    const r = $(`#list [data-name="lost--fix"]`);
    expect(r.classList.contains("child")).toBe(false);
    expect(r.querySelector(".name")!.textContent).toBe("fix/it");
    w.mockSnap.sites = w.mockSnap.sites.filter((s: any) => s.name !== "lost--fix");
  });

  test("more than five worktrees start collapsed", async () => {
    localStorage.removeItem("wt-folded");
    localStorage.removeItem("collapsed");
    w.mockSnap.sites = [...w.mockSnap.sites, ...[1, 2, 3, 4].map((n) => mk(`b${n}`, `b${n}`))];
    await refresh();
    expect($(`#list [data-name="shop"] + .kids`).classList.contains("closed")).toBe(true);
    expect($(`#list [data-name="shop"] .count`).textContent).toBe("6");
  });
});

describe("agent activity", () => {
  const now = new Date(); // today's actions say only the time
  const at = (h: number, m: number) => new Date(now.getFullYear(), now.getMonth(), now.getDate(), h, m).getTime() / 1000;
  const act = (what: string, h: number, m: number, more = {}) => ({
    at: at(h, m),
    client: "Claude Code",
    site: "vuefinder",
    what,
    ok: true,
    detail: null,
    ...more,
  });
  const lines = () => $$("#site .agents .row").map((r) => r.querySelector(".agent-line")!.textContent);
  const refreshed = async () => {
    await wait(550); // refresh reads the state again only half a second after the last read
    w.refresh();
    await wait(80);
  };

  test("overview_lists_agent_actions: that app's newest, through the existing refresh", async () => {
    await select("vuefinder");
    w.mockAgents = [act("restarted api", 14, 2), act("started queue", 13, 58), act("stopped dev", 13, 40, { client: "Terminal" })];
    await refreshed();
    expect($("#site .agents").hidden).toBe(false);
    expect($("#site .agents .res-sub").textContent).toBe("Agents");
    expect(lines()).toEqual(["Claude Code restarted api · 14:02", "Claude Code started queue · 13:58", "Terminal stopped dev · 13:40"]);
    expect(calls("agent_activity").at(-1)![1]).toEqual({ site: "vuefinder" });
    w.mockAgents = [...w.mockAgents, ...[1, 2, 3].map((n) => act(`started p${n}`, 12, n))];
    await refreshed();
    expect(lines()).toHaveLength(5);
  });

  test("overview_hides_agents_when_empty", async () => {
    w.mockAgents = [];
    await refreshed();
    expect($("#site .agents").hidden).toBe(true);
  });

  test("failed_action_shows_detail: inline, in the error colour", async () => {
    w.mockAgents = [act("couldn't restart api", 14, 2, { ok: false, detail: "No process api" })];
    await refreshed();
    expect(lines()).toEqual(["Claude Code couldn't restart api · 14:02"]);
    const d = $("#site .agents .row .agent-detail");
    expect([d.textContent, d.classList.contains("error-text")]).toEqual(["No process api", true]);
    w.mockAgents = [];
  });
});

describe("browser errors", () => {
  const box = () => $("#app-browser") as HTMLInputElement;
  const line = () => $('[data-panel="overview"] .browser-line');

  test("a PHP app's and a dev server's Settings have the switch, off; a Compose app's and a folder's none", async () => {
    for (const name of ["stack", "notes"]) {
      await select(name);
      expect($("#app-browser")).toBeNull();
    }
    await select("vuefinder");
    expect(box().checked).toBe(false);
    await select("shop");
    expect(box().checked).toBe(false);
    expect(line().textContent).not.toContain("rror");
    expect($(".browser-blocked").hidden).toBe(true);
  });

  test("on: the Overview's Browser line counts the errors since the first", async () => {
    w.mockBrowser = { on: true, errors: 3, since: 1792504953, blocked: false };
    box().checked = true;
    box().dispatchEvent(new Event("change"));
    await wait(80);
    expect(calls("set_browser").at(-1)![1]).toEqual({ site: "shop", on: true });
    expect(box().checked).toBe(true);
    const hm = new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit" }).format(new Date(1792504953000));
    expect(line().hidden).toBe(false);
    expect($('[data-panel="overview"] .browser-line dd').textContent).toBe(`3 errors since ${hm} · 2 dumps`);
  });

  test("an app whose CSP keeps the script out says so in Settings and on the Overview", async () => {
    w.mockBrowser = { on: true, errors: 0, since: null, blocked: true };
    for (const on of [false, true]) {
      box().checked = on;
      box().dispatchEvent(new Event("change"));
      await wait(80);
    }
    expect(line().hidden).toBe(false);
    expect($(".browser-blocked").hidden).toBe(false);
    expect($('[data-panel="overview"] .browser-line dd').textContent).toBe("Blocked by the app’s Content-Security-Policy · 2 dumps");
    w.mockBrowser = undefined;
  });
});

describe("Overview debug line", () => {
  const dd = () => $('[data-panel="overview"] .browser-line dd');
  const line = () => $('[data-panel="overview"] .browser-line');
  const shop = () => w.mockSnap.sites.find((s: any) => s.name === "shop");
  const state = async () => (await import("../src/app")).call("state");
  const reopen = async () => {
    await state();
    await select("notes");
    await select("shop");
    await wait(80);
  };
  afterEach(() => {
    vi.useRealTimers();
    shop().browser = false;
    w.mockBrowser = undefined;
    w.mockDumpsMore = undefined;
    w.mockDumps = undefined;
    localStorage.removeItem("debug-cleared:shop");
  });

  test("bridge on: errors and dumps, a link to the Debug tab", async () => {
    shop().browser = true;
    w.mockBrowser = { on: true, errors: 3, since: 1792504953, blocked: false };
    vi.useFakeTimers({ toFake: ["Date"] }); // the last test's cached answer is stale
    vi.setSystemTime(Date.now() + 60000);
    await reopen();
    const hm = new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit" }).format(new Date(1792504953000));
    expect(dd().textContent).toBe(`3 errors since ${hm} · 2 dumps`);
    const b = $('[data-panel="overview"] .browser-line dd button.log-link');
    b.click();
    expect($('.tabs [data-tab="debug"]').getAttribute("aria-selected")).toBe("true");
  });

  test("bridge off: the dumps alone; none at all: hidden", async () => {
    await reopen();
    expect(line().hidden).toBe(false);
    expect(dd().textContent).toBe("2 dumps");
    await select("vuefinder");
    expect(line().hidden).toBe(true);
  });

  test("a later read adds from the end; Clear lowers the count", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    await reopen();
    expect(dd().textContent).toBe("2 dumps");
    expect(calls("dumps").some(([, a]) => a.site === "shop" && a.from === 0)).toBe(true);
    w.mockDumpsMore = {
      on: true,
      dumps: [{ t: 1796640009, kind: "dump", file: "a.php", line: 1, method: "GET", url: "/", text: "1" }],
      end: 600,
      reset: false,
    };
    vi.setSystemTime(Date.now() + 120000); // past the 5 s cache, and past test 1's clock
    await reopen();
    expect(calls("dumps").some(([, a]) => a.site === "shop" && a.from === 512)).toBe(true);
    expect(dd().textContent).toBe("3 dumps");
    localStorage.setItem("debug-cleared:shop", "1796640003.2");
    await reopen();
    expect(dd().textContent).toBe("1 dump");
  });

  test("a read that resets replaces the count: a log with only its old copy is read from 0 again, not added twice", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    const one = { t: 1796640001, kind: "dump", file: "a.php", line: 1, method: null, url: null, text: "1" };
    w.mockDumps = () => ({ dumps: [one], end: 0, reset: true });
    vi.setSystemTime(Date.now() + 240000);
    await reopen();
    expect(dd().textContent).toBe("1 dump");
    vi.setSystemTime(Date.now() + 10000);
    await reopen();
    expect(
      calls("dumps")
        .filter(([, a]) => a.site === "shop")
        .at(-1)![1].from,
    ).toBe(0);
    expect(dd().textContent).toBe("1 dump");
  });
});

describe("dumps", () => {
  const box = () => $("#app-dumps") as HTMLInputElement;

  test("a PHP app's Settings have the switch, on; a static app's none", async () => {
    await select("notes");
    expect($("#app-dumps")).toBeNull();
    await select("shop");
    expect(box().checked).toBe(true);
  });

  test("a PHP app without var-dumper: no switch, and no Debug tab or dumps until Browser errors is on", async () => {
    const shop = w.mockSnap.sites.find((x: any) => x.name === "shop");
    shop.can_dump = false;
    shop.browser = false;
    await (await import("../src/app")).call("state");
    await select("notes");
    const n = calls("dumps").length;
    await select("shop");
    expect($("#app-dumps")).toBeNull();
    expect($('.tabs [data-tab="debug"]').hidden).toBe(true);
    expect($('[data-panel="overview"] .browser-line').hidden).toBe(true);
    const bridge = $("#app-browser") as HTMLInputElement;
    bridge.checked = true;
    bridge.dispatchEvent(new Event("change"));
    await wait(80);
    // At once, without a restart or a probe of the dump log.
    expect($('.tabs [data-tab="debug"]').hidden).toBe(false);
    $('.tabs [data-tab="debug"]').click();
    await wait(80);
    // No Dumps segment for an app that can't copy any.
    expect($$('[data-panel="debug"] .seg button').map((b) => b.textContent)).toEqual(["All 2", "Browser 2"]);
    $$('[data-panel="debug"] .logs-bar button')
      .find((b) => b.textContent === "Clear")!
      .click();
    expect($('[data-panel="debug"] .dbg-empty').textContent).not.toContain("dump()");
    expect(calls("dumps")).toHaveLength(n);
    $('.tabs [data-tab="overview"]').click();
    localStorage.setItem("debug-cleared:shop", "0");
    shop.can_dump = true;
    shop.browser = false;
    await (await import("../src/app")).call("state");
  });

  test("unchecking sends set_dumps off", async () => {
    await select("shop");
    box().checked = false;
    box().dispatchEvent(new Event("change"));
    await wait(80);
    expect(calls("set_dumps").at(-1)![1]).toEqual({ site: "shop", on: false });
    // The Debug tab follows it (the bridge is off).
    expect($('.tabs [data-tab="debug"]').hidden).toBe(true);
    box().checked = true;
    box().dispatchEvent(new Event("change"));
    await wait(80);
    expect($('.tabs [data-tab="debug"]').hidden).toBe(false);
  });
});

describe("hide", () => {
  test("Hide from Anvil leaves a slim row in place with Undo, no toast; Undo brings the app back", async () => {
    $('.modes [data-mode="apps"]').click();
    await wait(40);
    $(`#list [data-name="notes"]`).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait(80);
    (w.mockMenu as any[]).find((i) => i.text === "Hide from Anvil").action();
    await wait(80);
    expect(calls("remove_site").at(-1)![1]).toEqual({ site: "notes" });
    const row = $('#list .hid-row[data-name="notes"]');
    expect(row.textContent).toBe("notes hidden·Undo");
    expect($('#list .item[data-name="notes"]')).toBeNull();
    expect($(".toast")).toBeNull();
    (row.querySelector("button") as HTMLElement).click();
    await wait(80);
    expect(calls("unhide_site").at(-1)![1]).toEqual({ site: "notes" });
    expect($("#list .hid-row")).toBeNull();
    expect($('#list .item[data-name="notes"]')).not.toBeNull();
  });
});

describe("errors where they happen", () => {
  test("an app's failed action shows in its header, a service's on its page; the banner only for the rest", async () => {
    $('.modes [data-mode="apps"]').click();
    await select("shop");
    w.mockFail = { set_secure: "Caddy didn't reload" };
    $('#list [data-name="shop"]').dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    await wait(80);
    (w.mockMenu as any[]).find((i) => i.text === "Use HTTPS").action();
    await wait(120);
    expect($("#site .run-error").textContent).toBe("Caddy didn't reload");
    expect($("#site .run-error").hidden).toBe(false);
    expect($("#error").hidden).toBe(true);
    // Another app: its own header, without shop's error.
    await select("vuefinder");
    expect($("#site .run-error").hidden).toBe(true);

    w.mockFail = { service_run: "Port 5432 is in use" };
    $('.modes [data-mode="services"]').click();
    await wait(40);
    $('#list [data-name="postgres"]').click();
    await wait(80);
    ($('#site [data-svc="start"]') as HTMLElement).click();
    await wait(80);
    expect($("#site .run-error").textContent).toBe("Port 5432 is in use");
    expect($("#error").hidden).toBe(true);
    w.mockFail = null;
    ($('#site [data-svc="start"]') as HTMLElement).click();
    await wait(80);
    expect($("#site .run-error").hidden).toBe(true);
    $('.modes [data-mode="apps"]').click();
    await wait(40);

    // A process's Restart on the Overview: the header too, not over it in the banner.
    await select("shop");
    w.mockFail = { process_run: "Port 5174 is in use" };
    ($$("#site .run-card .proc button").find((b) => b.textContent === "Restart") as HTMLElement).click();
    await wait(120);
    expect($("#site .run-error").textContent).toBe("Port 5174 is in use");
    expect($("#error").hidden).toBe(true);
    w.mockFail = null;
    ($$("#site .run-card .proc button").find((b) => b.textContent === "Restart") as HTMLElement).click();
    await wait(120);
    expect($("#site .run-error").hidden).toBe(true);
    // A double click restarts once.
    const sent = calls("process_run").length;
    w.mockDelay = { ...w.mockDelay, process_run: 60 };
    const restart = $$("#site .run-card .proc button").find((b) => b.textContent === "Restart") as HTMLElement;
    restart.click();
    restart.click();
    await wait(150);
    delete w.mockDelay.process_run;
    expect(calls("process_run").length).toBe(sent + 1);

    // Opening the app in Finder, a terminal or the editor: its header as well.
    const app = await import("../src/app");
    w.mockFail = { open: "No application knows how to open ~/Sites/shop" };
    await app.open("terminal");
    await wait(40);
    expect($("#site .run-error").textContent).toBe("No application knows how to open ~/Sites/shop");
    expect($("#error").hidden).toBe(true);
    w.mockFail = null;
    await app.open("terminal");
    await wait(40);
    expect($("#site .run-error").hidden).toBe(true);

    // An error with no place: the banner, dismissible.
    app.showError("Something else");
    expect($("#error").hidden).toBe(false);
    $("#error-close").click();
    expect($("#error").hidden).toBe(true);
  });
});

describe("welcome", () => {
  test("no apps yet: the steps in order, and a failed step says why under itself", async () => {
    const app = await import("../src/app");
    const sites = w.mockSnap.sites;
    const setupWas = w.mockSetup;
    const had = [w.mockSnap.runtimes, w.mockSnap.php_installed, w.mockSnap.own_runtimes];
    try {
      w.mockSetup = { resolver: true, ports: true, trusted: true, php: true, shims: true };
      w.mockSnap.sites = [];
      w.mockSnap.runtimes = {};
      w.mockSnap.php_installed = [];
      w.mockSnap.own_runtimes = {};
      w.refresh(); // the setup steps
      await app.call("state");
      await wait(80);
      const titles = () => $$(".welcome-steps .step-text > strong").map((s) => s.textContent);
      expect(titles()).toEqual(["Set up Anvil", "Install your languages", "Add your projects"]);
      // A place to drop the folder, with a picker for who'd rather choose it.
      expect($(".welcome-drop strong").textContent).toBe("Drop a project folder here");
      expect($$(".welcome-drop button").map((b) => b.textContent)).toEqual(["Choose Folder…"]);
      expect($$(".welcome-steps li.done .step-text > strong").map((s) => s.textContent)).toEqual(["Set up Anvil"]);
      // Every language on offer, none picked for you: each has its own Install.
      expect($$(".welcome-langs strong").map((s) => s.textContent)).toEqual(["PHP", "Node.js", "Go", "Rust", ".NET", "Python"]);
      expect($$(".welcome-langs button").map((b) => b.getAttribute("aria-label"))).toEqual([
        "Install PHP",
        "Install Node.js",
        "Install Go",
        "Install Rust",
        "Install .NET",
        "Install Python",
      ]);
      const install = (name: string) => $(`.welcome-langs button[aria-label="Install ${name}"]`) as HTMLButtonElement;
      w.mockFail = { setup_fix: "Couldn't download go1.27.5.darwin-arm64.tar.gz from go.dev: timed out" };
      install("Go").click();
      await wait(150);
      expect(calls("setup_fix").at(-1)![1].step).toBe("go");
      // Under Go's row, not in the banner over the window.
      const err = $(".welcome-langs .step-error");
      expect(err.textContent).toBe("Couldn't download go1.27.5.darwin-arm64.tar.gz from go.dev: timed out");
      expect(err.previousElementSibling!.getAttribute("aria-label")).toBe("Install Go");
      expect($("#error").hidden).toBe(true);
      // Tried again and done: the error goes, the row says the version, the step is ticked.
      w.mockFail = null;
      install("Go").click();
      // Said on the click, the other languages waiting for it.
      expect($$(".welcome-langs button").map((b) => b.textContent)).toContain("Installing Go…");
      expect(install("Rust").disabled).toBe(true);
      await wait(150);
      await app.call("state");
      await wait(80);
      expect($(".welcome-steps .step-error")).toBeNull();
      expect(install("Go")).toBeNull();
      expect($(".welcome-langs .lang-ok").textContent).toBe("1.27.5");
      expect($$(".welcome-steps li.done .step-text > strong").map((s) => s.textContent)).toEqual([
        "Set up Anvil",
        "Install your languages",
      ]);
      expect(install("Rust").disabled).toBe(false);
      // Add Folder: its error under it too.
      const pick = w.__TAURI__.dialog.open;
      w.__TAURI__.dialog.open = async () => "/Users/x/Sites";
      w.mockFail = { park_folder: "/Users/x/Sites is already one of the application folders" };
      ($(".welcome-drop button") as HTMLElement).click();
      await wait(80);
      w.__TAURI__.dialog.open = pick;
      const folderErr = $(".welcome-steps .step-error");
      expect(folderErr.textContent).toBe("/Users/x/Sites is already one of the application folders");
      expect(folderErr.previousElementSibling!.querySelector(".step-text > strong")!.textContent).toBe("Add your projects");
      expect($("#error").hidden).toBe(true);
    } finally {
      w.mockFail = null;
      w.mockSetup = setupWas;
      w.mockSnap.sites = sites;
      [w.mockSnap.runtimes, w.mockSnap.php_installed, w.mockSnap.own_runtimes] = had;
      w.refresh(); // the setup steps
      await app.call("state");
      await wait(80);
    }
  });
});

describe("motion", () => {
  test("selection highlight follows the selected app", async () => {
    await select("shop");
    expect($("#list .sel-hl").dataset.row).toBe("shop");
    await select("vuefinder");
    expect($("#list .sel-hl").dataset.row).toBe("vuefinder");
    expect($$("#list .sel-hl")).toHaveLength(1);
  });

  test("folding places the highlight at once, with no slide to wait for", async () => {
    await select("shop");
    const row = $('#list .item[data-name="shop"]');
    Object.defineProperty(row, "offsetTop", { configurable: true, value: 123 });
    const head = row.closest(".fold")!.previousElementSibling!.querySelector("button") as HTMLElement;
    head.click();
    expect($("#list .sel-hl").hidden).toBe(true);
    head.click();
    expect($("#list .sel-hl").hidden).toBe(false);
    expect($("#list .sel-hl").style.transform).toContain("123px");
  });

  test("the ink moves when another tab is shown or hidden", async () => {
    $('#site .tabs [data-tab="git"]').click();
    const git = $('#site .tabs [data-tab="git"]');
    Object.defineProperty(git, "offsetLeft", { configurable: true, value: 100 });
    $('#site .tabs [data-tab="dev"]').hidden = true;
    await wait();
    expect($("#site .tabs .tab-ink").style.left).toBe("106px");
    // Moved by a tab shown or hidden, not by a click: in place, no slide.
    expect($("#site .tabs .tab-ink").style.transition).toBe("none");
    $('#site .tabs [data-tab="dev"]').hidden = false;
    await wait();
    $('#site .tabs [data-tab="overview"]').click();
  });

  test("tab ink follows the tab", async () => {
    $('#site .tabs [data-tab="git"]').click();
    expect($("#site .tabs .tab-ink").dataset.tab).toBe("git");
    $('#site .tabs [data-tab="overview"]').click();
    expect($("#site .tabs .tab-ink").dataset.tab).toBe("overview");
    expect($$("#site .tabs .tab-ink")).toHaveLength(1);
    // Another tab: it slides, and a second call meanwhile (the bar's watcher) doesn't stop it;
    // the same app drawn again: no slide.
    expect($("#site .tabs .tab-ink").style.transition).toBe("");
    window.dispatchEvent(new Event("resize"));
    await wait();
    expect($("#site .tabs .tab-ink").style.transition).toBe("");
    const name = $("#site .site-name").textContent;
    ($(`#list .item[data-name="${name}"]`) as HTMLElement).click();
    expect($("#site .tabs .tab-ink").style.transition).toBe("none");
    // One sliding ink, no underline drawn under each selected tab.
    const css = readFileSync(resolve(import.meta.dirname, "../style.css"), "utf8");
    expect(css).not.toContain('.tabs [role="tab"][aria-selected="true"]::after');
  });

  test("behind another window every endless loop but a spinner holds still", () => {
    const has = document.hasFocus;
    try {
      document.hasFocus = () => false;
      window.dispatchEvent(new Event("blur"));
      expect(document.documentElement.classList.contains("unfocused")).toBe(true);
      document.hasFocus = () => true;
      window.dispatchEvent(new Event("focus"));
      expect(document.documentElement.classList.contains("unfocused")).toBe(false);
    } finally {
      document.hasFocus = has;
    }
    // While one runs, WindowServer redraws the whole window on every refresh. A spinner
    // keeps turning: it says work goes on.
    const css = readFileSync(resolve(import.meta.dirname, "../style.css"), "utf8");
    const start = css.indexOf(".unfocused ");
    const rest = css.slice(start, css.indexOf("{ animation: none; }", start));
    const loops = [...css.matchAll(/^([^{}@\n]+?)\s*\{[^}]*animation: (?!spin)\w+ [^;]*infinite/gm)].map((m) => m[1].trim());
    expect(loops.length).toBeGreaterThanOrEqual(3);
    for (const sel of loops) expect(rest).toContain(`.unfocused ${sel}`);
  });

  test("a segmented control's knob follows the pressed item", async () => {
    const app = await import("../src/app");
    const box = app.seg(
      "Show",
      [
        ["a", "A"],
        ["b", "B"],
      ],
      "a",
      () => {},
    );
    document.body.append(box);
    await wait();
    expect($$(".knob").filter((k) => box.contains(k))).toHaveLength(1);
    expect((box.querySelector(".knob") as HTMLElement).dataset.on).toBe("a");
    (box.querySelector('[data-id="b"]') as HTMLElement).click();
    await wait();
    expect((box.querySelector(".knob") as HTMLElement).dataset.on).toBe("b");
    box.remove();
  });

  test("the header glows only while an app has a live process", async () => {
    const alive = () => $("#site").classList.contains("alive");
    await select("shop"); // queue runs
    expect(alive()).toBe(true);
    await select("notes"); // a folder: nothing runs
    expect(alive()).toBe(false);
    await select("shop");
    expect(alive()).toBe(true);
    // Served by Caddy with no dev process: still alive.
    const shop = w.mockOv.shop;
    w.mockOv.shop = { ...shop, rows: shop.rows.filter((r) => r.kind === "site") };
    try {
      await select("notes");
      await select("shop");
      expect(alive()).toBe(true);
      // Nothing running or crashed: cold.
      w.mockOv.shop = { ...shop, rows: shop.rows.map((r) => ({ ...r, running: false, crashed: null })) };
      await select("notes");
      await select("shop");
      expect(alive()).toBe(false);
    } finally {
      w.mockOv.shop = shop;
      await select("notes");
      await select("shop");
    }
  });

  test("a Compose app's containers and a crashed-only row make the header glow", async () => {
    const alive = () => $("#site").classList.contains("alive");
    const stack = w.mockOv.stack;
    const shop = w.mockOv.shop;
    try {
      await select("stack");
      expect(alive()).toBe(true);
      w.mockOv.stack = { ...stack, containers: stack.containers.map((c) => ({ ...c, state: "exited", exit_code: 0 })) };
      await select("notes");
      await select("stack");
      expect(alive()).toBe(false);
      w.mockOv.shop = {
        ...shop,
        rows: shop.rows.map((r) => ({ ...r, running: false, crashed: r.id === "logs" ? { code: 1, at: 1 } : null })),
      };
      await select("shop");
      expect(alive()).toBe(true);
    } finally {
      w.mockOv.stack = stack;
      w.mockOv.shop = shop;
      await select("notes");
      await select("shop");
    }
  });

  test("the silk sits behind every header, inert", () => {
    const css = readFileSync(resolve(import.meta.dirname, "../style.css"), "utf8");
    expect($("#site .site-top > .silk > canvas")).toBeTruthy();
    expect(css).toMatch(/\.silk\s*{[^}]*pointer-events: none/);
    expect(css).not.toContain(".glow");
    expect(css).toMatch(/\.power\[data-on="true"\] \.ingot\s*{[^}]*breathe 2\.4s/);
  });

  test("while the web server starts the pill says so in amber, and a click waits", async () => {
    const app = await import("../src/app");
    const css = readFileSync(resolve(import.meta.dirname, "../style.css"), "utf8");
    expect(css).toMatch(/\.power\[data-on="starting"\] \.ingot\s*{[^}]*var\(--amber\)/);
    const was = { running: w.mockSnap.running };
    try {
      Object.assign(w.mockSnap, { running: false, starting: true, downloading: true });
      await app.call("state");
      expect($("#power").dataset.on).toBe("starting");
      expect($("#power-label").textContent).toBe("Starting…");
      expect($("#power").title).toBe("Downloading the web server…");
      const before = calls("set_running").length;
      $("#power").click();
      await wait();
      expect(calls("set_running").length).toBe(before);
    } finally {
      Object.assign(w.mockSnap, { ...was, starting: false, downloading: false });
      await app.call("state");
    }
    expect($("#power-label").textContent).toBe("Serving");
    expect($("#power").title).toBe("Web server and local domains for all your applications");
  });

  test("the pill's own Start and Restart say Starting… until they answer, and its poll asks one snapshot at a time", async () => {
    const app = await import("../src/app");
    const pill = () => [$("#power").dataset.on, $("#power-label").textContent];
    try {
      w.mockSnap.running = false;
      await app.call("state");
      expect(pill()).toEqual(["false", "Stopped"]);
      w.mockDelay = { set_running: 200 };
      $("#power").click();
      await wait(50);
      expect(pill()).toEqual(["starting", "Starting…"]);
      await wait(250);
      expect(pill()).toEqual(["true", "Serving"]);
      $("#power").click();
      await wait();
      (w.mockMenu as any[]).find((i) => i.text === "Restart").action();
      await wait(50);
      expect(pill()).toEqual(["starting", "Starting…"]);
      await wait(250);
      expect(pill()).toEqual(["true", "Serving"]);
      // While the web server starts, a snapshot that waits (on a restart) isn't asked again meanwhile.
      w.mockSnap.starting = true;
      await app.call("state");
      w.mockDelay = { state: 300 };
      const asked = calls("state").length;
      await Promise.all([app.followStart(), app.followStart()]);
      expect(calls("state").length).toBe(asked + 1);
    } finally {
      w.mockDelay = {};
      Object.assign(w.mockSnap, { running: true, starting: false });
      await app.call("state");
    }
  });

  test("reduced motion stops animations but not spinners", () => {
    const css = readFileSync(resolve(import.meta.dirname, "../style.css"), "utf8");
    const reduce = css.slice(css.indexOf("@media (prefers-reduced-motion: reduce)"));
    const block = reduce.slice(0, reduce.indexOf("\n}") + 2);
    expect(block).toContain("animation: none !important");
    // `*` alone doesn't reach pseudo-elements (.modes::before, .run-badge::after).
    expect(block).toMatch(/\*::before,\s*\*::after/);
    expect(block).toContain(".spin-dot");
  });
});

describe("the app list", () => {
  const rows = () => $$("#list .item");
  const current = () => $$('#list .item[aria-current="true"]').map((r) => r.dataset.name);

  test("selecting another app keeps the rows and moves aria-current", async () => {
    await select("vuefinder");
    const before = rows();
    expect(current()).toEqual(["vuefinder"]);
    await select("shop");
    expect(rows()).toHaveLength(before.length);
    expect(rows().every((r, i) => r === before[i])).toBe(true);
    expect(current()).toEqual(["shop"]);
    expect($("#site .site-head").textContent).toContain("shop");
  });

  test("a changed status still updates its row", async () => {
    expect($('#list [data-name="shop"] .run-badge')).toBeNull();
    await wait(550);
    w.mockSnap.app_states.shop = "running";
    w.refresh();
    await wait(80);
    expect($('#list [data-name="shop"] .run-badge.on')).not.toBeNull();
    w.mockSnap.app_states = {};
    await wait(550);
    w.refresh();
    await wait(80);
    expect($('#list [data-name="shop"] .run-badge')).toBeNull();
  });

  test("a refresh that reads the same snapshot draws nothing", async () => {
    const before = rows();
    await wait(550);
    const asked = calls("state").length;
    w.refresh();
    await wait(80);
    expect(calls("state").length).toBe(asked + 1);
    expect(rows().every((r, i) => r === before[i])).toBe(true);
  });

  test("a new app is selected even though its row is not there yet", async () => {
    w.mockSnap.sites.push({ ...w.mockSnap.sites[0], name: "fresh", host: "fresh.test", path: "/Users/x/Sites/fresh" });
    await wait(550);
    w.refresh();
    await wait(80);
    await select("fresh");
    expect(current()).toEqual(["fresh"]);
  });
});

describe("debug", () => {
  const shop = () => w.mockSnap.sites.find((s: any) => s.name === "shop");
  const state = async () => (await import("../src/app")).call("state");
  const rows = () => $$('[data-panel="debug"] li.log');
  async function open(browser = true) {
    localStorage.setItem("debug-cleared:shop", "0");
    shop().browser = browser;
    await state();
    await select("notes");
    await select("shop");
    $('.tabs [data-tab="debug"]').click();
    await wait(80);
  }
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    shop().browser = false;
    w.mockDumps = undefined;
    w.mockDumpsMore = undefined;
  });

  test("the bar and the rows: newest first, dumps marked", async () => {
    await open();
    expect($$('[data-panel="debug"] .seg button').map((b) => b.textContent)).toEqual(["All 4", "Dumps 2", "Browser 2"]);
    expect(rows()).toHaveLength(4);
    expect($$('[data-panel="debug"] button.log-head')).toHaveLength(4);
    expect(rows().filter((r) => r.classList.contains("lv-dump"))).toHaveLength(2);
    // By time: the TypeError group (…005), the dd() (…003), the deprecation (…002), the dump (…000).
    expect(rows().map((r) => r.querySelector(".log-msg")!.textContent!.slice(0, 5))).toEqual(["TypeE", '"cart', "Depre", "array"]);
  });

  test("switching apps clears the last app's rows at once, even while its answer is slow", async () => {
    await open();
    expect(rows()).toHaveLength(4);
    // shop's next answer is still on its way when the app changes, and so is vuefinder's
    w.mockDelay = { dumps: 300, browser_events: 300 };
    $('.tabs [data-tab="overview"]').click();
    $('.tabs [data-tab="debug"]').click();
    const other = w.mockSnap.sites.find((x: any) => x.name === "vuefinder");
    other.browser = true; // a dev server with the bridge on has the tab too
    await state();
    await select("vuefinder");
    $('.tabs [data-tab="debug"]').click();
    expect($('.tabs [data-tab="debug"]').getAttribute("aria-selected")).toBe("true");
    expect(rows()).toHaveLength(0);
    expect($$('[data-panel="debug"] button')).toHaveLength(0);
    await wait(700);
    expect(calls("browser_events").some(([, a]) => a.site === "vuefinder")).toBe(true);
    // A dev server has no dump log to ask for.
    expect(calls("dumps").some(([, a]) => a.site === "vuefinder")).toBe(false);
    w.mockDelay = undefined;
    other.browser = false;
  });

  test("a filter leaves its kind", async () => {
    await open();
    $$('[data-panel="debug"] .seg button')[1].click();
    expect(rows()).toHaveLength(2);
  });

  test("an open dump shows its text and copies for AI", async () => {
    await open();
    const row = rows().find((r) => r.textContent!.includes("array:2"))!;
    (row.querySelector(".log-head") as HTMLElement).click();
    expect(row.querySelector("pre.dbg-dump")).toBeTruthy();
    const write = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, "clipboard", { value: { writeText: write }, configurable: true });
    const btn = $$("button").find((b) => b.textContent === "Copy for AI")!;
    btn.click();
    await wait();
    const text = (write.mock.calls[0] as any)[0] as string;
    expect(text.startsWith("dump() at app/Http/Controllers/CheckoutController.php:42\nPOST /checkout ·")).toBe(true);
    expect(text).toContain('```\narray:2 [\n  "total" => 4200');
  });

  test("Clear hides every row and remembers when", async () => {
    await open();
    $$('[data-panel="debug"] .logs-bar button')
      .find((b) => b.textContent === "Clear")!
      .click();
    expect(rows()).toHaveLength(0);
    expect($('[data-panel="debug"] .dbg-empty h3').textContent).toBe("Nothing caught yet");
    expect(Number(localStorage.getItem("debug-cleared:shop"))).toBeGreaterThanOrEqual(1796640005);
  });

  test("Clear keeps a dump later in the same second", async () => {
    await open(false);
    $$('[data-panel="debug"] .logs-bar button')
      .find((b) => b.textContent === "Clear")!
      .click();
    expect(localStorage.getItem("debug-cleared:shop")).toBe("1796640003.2");
    const later = { t: 1796640003.7, kind: "dump", file: "a.php", line: 1, method: null, url: null, text: '"later"' };
    w.mockDumpsMore = { dumps: [later], end: 600, reset: false };
    $('.tabs [data-tab="overview"]').click();
    $('.tabs [data-tab="debug"]').click();
    await wait(80);
    expect(rows().map((r) => r.querySelector(".log-msg")!.textContent)).toEqual(['"later"']);
  });

  test("Copy for AI fences a dump holding ``` with a longer fence", async () => {
    const text = '"""\n  ```js\n  x()\n  ```\n  """';
    w.mockDumps = () => ({
      dumps: [{ t: 1796640001, kind: "dump", file: "a.php", line: 1, method: null, url: null, text }],
      end: 0,
      reset: true,
    });
    await open(false);
    (rows()[0].querySelector(".log-head") as HTMLElement).click();
    const write = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, "clipboard", { value: { writeText: write }, configurable: true });
    $$("button")
      .find((b) => b.textContent === "Copy for AI")!
      .click();
    await wait();
    const copied = (write.mock.calls[0] as any)[0] as string;
    expect(copied.endsWith(`\n\n\`\`\`\`\n${text}\n\`\`\`\``)).toBe(true);
  });

  test("a block over 40 lines starts folded, even at the top; one of 40 opens", async () => {
    const { dumpLines } = await import("../src/debug");
    const block = (n: number) => `array:${n} [\n${Array.from({ length: n }, (_, i) => `  ${i} => ${i}`).join("\n")}\n]`;
    const pre = document.createElement("pre");
    pre.append(...dumpLines(block(150)));
    expect(pre.querySelector("button.dbg-fold")!.getAttribute("aria-expanded")).toBe("false");
    expect(pre.textContent).not.toContain("149 => 149");
    const fits = document.createElement("pre");
    fits.append(...dumpLines(block(40)));
    expect(fits.querySelector("button.dbg-fold")!.getAttribute("aria-expanded")).toBe("true");
  });

  test("a third level is folded; its children come with the click", async () => {
    const { dumpLines } = await import("../src/debug");
    const pre = document.createElement("pre");
    pre.append(...dumpLines('a [\n  b [\n    c [\n      "x" => 1\n    ]\n  ]\n]'));
    const folds = [...pre.querySelectorAll("button.dbg-fold")] as HTMLElement[];
    expect(folds.map((f) => f.getAttribute("aria-expanded"))).toEqual(["true", "true", "false"]);
    expect(pre.textContent).not.toContain('"x"');
    folds[2].click();
    expect(folds[2].getAttribute("aria-expanded")).toBe("true");
    expect(pre.textContent).toContain('"x" => 1');
  });

  test("a 64 KB dump renders at most 200 lines, folded", async () => {
    const { dumpLines } = await import("../src/debug");
    const body = Array.from({ length: 1500 }, (_, i) => `  "key${i}" => "value value value ${i}"`).join("\n");
    const flat = Array.from({ length: 3000 }, (_, i) => `line ${i} ........................`).join("\n");
    for (const text of [`array:1500 [\n${body}\n]`, flat, `x [\n  y [\n${body}\n  ]\n]`]) {
      expect(text.length).toBeGreaterThan(30000);
      const pre = document.createElement("pre");
      const t0 = performance.now();
      pre.append(...dumpLines(text));
      console.log(`dumpLines ${text.length} chars: ${(performance.now() - t0).toFixed(1)} ms`);
      expect(pre.querySelectorAll(".dbg-line").length).toBeLessThanOrEqual(200);
      expect(pre.textContent).not.toContain("key1400");
      expect(pre.textContent).not.toContain("line 2999");
    }
  });

  test("it polls from the end it knows, every second, only while it can be seen", async () => {
    await open();
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    $('.tabs [data-tab="overview"]').click();
    $('.tabs [data-tab="debug"]').click();
    await vi.advanceTimersByTimeAsync(1000);
    expect(calls("dumps").at(-1)![1]).toEqual({ site: "shop", from: 512 });
    const n = calls("dumps").length;
    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    await vi.advanceTimersByTimeAsync(3000);
    expect(calls("dumps")).toHaveLength(n);
    $('.tabs [data-tab="overview"]').click();
    vi.spyOn(document, "hasFocus").mockReturnValue(true);
    await vi.advanceTimersByTimeAsync(3000);
    expect(calls("dumps")).toHaveLength(n);
  });

  test("a read that resets replaces the rows: from 0 again, the same dump is one row", async () => {
    const one = { t: 1796640001, kind: "dump", file: "a.php", line: 1, method: null, url: null, text: "1" };
    w.mockDumps = () => ({ dumps: [one], end: 0, reset: true });
    await open(false);
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    $('.tabs [data-tab="overview"]').click();
    $('.tabs [data-tab="debug"]').click();
    await vi.advanceTimersByTimeAsync(2000);
    expect(calls("dumps").at(-1)![1]).toEqual({ site: "shop", from: 0 });
    expect(rows()).toHaveLength(1);
    w.mockDumps = undefined;
  });

  test("a missing or empty log, read from 0 on every poll, leaves the panel as it is: same node, focus kept", async () => {
    w.mockDumps = () => ({ on: true, dumps: [], end: 0, reset: true });
    await open(false);
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    $('.tabs [data-tab="overview"]').click();
    $('.tabs [data-tab="debug"]').click();
    await vi.advanceTimersByTimeAsync(1000);
    const empty = $('[data-panel="debug"] .dbg-empty');
    const on = $$('[data-panel="debug"] .dbg-empty button').find((b) => b.textContent === "Turn On Browser Errors")!;
    on.focus();
    await vi.advanceTimersByTimeAsync(2000);
    expect(calls("dumps").at(-1)![1]).toEqual({ site: "shop", from: 0 });
    expect($('[data-panel="debug"] .dbg-empty')).toBe(empty);
    expect(document.activeElement).toBe(on);
  });

  test("without the bridge: no Browser segment, and a link to turn it on", async () => {
    await open(false);
    expect($$('[data-panel="debug"] .seg button').map((b) => b.textContent)).toEqual(["All 2", "Dumps 2"]);
    $$('[data-panel="debug"] .logs-bar button')
      .find((b) => b.textContent === "Clear")!
      .click();
    const link = $$('[data-panel="debug"] .dbg-empty button').find((b) => b.textContent === "Turn On Browser Errors")!;
    link.click();
    expect($('.tabs [data-tab="settings"]').getAttribute("aria-selected")).toBe("true");
  });
});

describe("a renamed folder", () => {
  const card = () => $("#site .rename-card");
  const state = async () => {
    await (await import("../src/app")).call("state");
    await wait(60);
  };
  const offer = async () => {
    w.mockSnap.folder_renames = { shop: "store" };
    await select("shop");
    await state();
  };
  afterEach(async () => {
    delete w.mockSnap.folder_renames;
    const s = w.mockSnap.sites.find((x: any) => x.name === "store");
    if (s) s.name = "shop";
    await state();
    await select("shop");
  });

  test("offers the folder's name; Use renames the app and keeps it selected", async () => {
    await offer();
    expect(card()!.textContent).toBe("NameIts folder is now called store. Use store.test Keep shop");
    $("#site .rename-card .inline-action").click();
    await wait(80);
    expect(calls("use_folder_name").at(-1)![1]).toEqual({ site: "shop" });
    expect($("#site .site-name").textContent).toBe("store");
    expect(card()).toBeNull();
  });

  test("Keep drops the offer", async () => {
    await offer();
    $$("#site .rename-card button")[1].click();
    await wait(80);
    expect(calls("keep_app_name").at(-1)![1]).toEqual({ site: "shop" });
    expect(card()).toBeNull();
  });
});

describe("set up", () => {
  const card = () => $("#site .setup-card");
  const text = () => $("#site .setup-card dd").firstChild!.textContent;
  const steps = () => $$("#site .setup-step").map((l) => [l.className.replace("setup-step ", ""), l.textContent]);
  const state = async () => {
    await (await import("../src/app")).call("state");
    await wait(60);
  };
  afterEach(async () => {
    delete w.mockOv.shop.setup;
    w.mockOv.shop.commands = w.mockOv.shop.commands.filter((c: any) => c.source !== "Packages");
    await state();
  });

  test("a fresh Laravel clone: the card lists what is missing, asks first, counts the steps, then is gone", async () => {
    await select("shop");
    expect(card()).toBeNull();
    w.mockOv.shop.setup = ["composer", "env", "key", "database"];
    await state();
    expect($("#site .setup-card dd").textContent).toBe("Not set up yet: dependencies, .env, app key and database Set up");
    const runs = calls("package_run").length;
    $("#site .setup-card .inline-action").click();
    await wait();
    // Asked first, with what it runs where.
    expect(calls("package_run")).toHaveLength(runs);
    expect($$(".pop-confirm p").map((p) => p.textContent)).toEqual([
      "Set up runs these in ~/Sites/shop:",
      "composer install\ncp .env.example .env\nphp artisan key:generate\nphp artisan migrate",
    ]);
    ($(".pop-confirm .primary") as HTMLElement).click();
    await wait(60);
    expect(calls("package_run").at(-1)![1]).toMatchObject({ site: "shop", id: "pkg-composer-install" });
    expect(text()).toBe("Setting up (1 of 4)");
    expect(steps()).toEqual([
      ["run", "composer install"],
      ["wait", "cp .env.example .env"],
      ["wait", "php artisan key:generate"],
      ["wait", "php artisan migrate"],
    ]);
    expect($("#site .setup-step.run .spin-dot")).not.toBeNull();
    // Each starts once the one before exited 0 and the backend no longer lists it.
    expect(calls("setup_env")).toHaveLength(0);
    w.mockOv.shop.setup = ["env", "key", "database"];
    w.mockPackageExit({ code: 0, at: 1 });
    await wait(80);
    expect(calls("setup_env").at(-1)![1]).toEqual({ site: "shop" });
    expect(calls("package_run").at(-1)![1]).toMatchObject({ site: "shop", id: "pkg-key-generate" });
    expect(text()).toBe("Setting up (3 of 4)");
    expect(steps().map(([s]) => s)).toEqual(["done", "done", "run", "wait"]);
    w.mockOv.shop.setup = ["database"];
    w.mockPackageExit({ code: 0, at: 2 });
    await wait(80);
    expect(calls("package_run").at(-1)![1]).toMatchObject({ site: "shop", id: "pkg-migrate" });
    expect(text()).toBe("Setting up (4 of 4)");
    w.mockOv.shop.setup = [];
    w.mockPackageExit({ code: 0, at: 3 });
    await wait(80);
    expect(text()).toBe("Dependencies, .env, app key and database are in place");
    expect(steps().map(([s]) => s)).toEqual(["done", "done", "done", "done"]);
    expect($$("#site .setup-step.done svg")).toHaveLength(4);
    // A refresh doesn't take it before it's read; leaving the app does.
    await state();
    expect(text()).toBe("Dependencies, .env, app key and database are in place");
    await select("vuefinder");
    await select("shop");
    expect(card()).toBeNull();
  });

  test("a failed step stops the run: which one and why in the card, its output in Dev", async () => {
    await select("shop");
    w.mockOv.shop.setup = ["composer", "key"];
    await state();
    expect($("#site .setup-card dd").textContent).toBe("Not set up yet: dependencies and app key Set up");
    $("#site .setup-card .inline-action").click();
    ($(".pop-confirm .primary") as HTMLElement).click();
    await wait(60);
    expect(text()).toBe("Setting up (1 of 2)");
    w.mockPackageExit({ code: 1, at: 1 });
    await wait(80);
    expect($("#site .setup-card .error-text").textContent).toBe("composer install failed (exit code 1).");
    expect(steps().map(([s]) => s)).toEqual(["bad", "wait"]);
    expect(calls("package_run").at(-1)![1].id).toBe("pkg-composer-install");
    // Set up again is there while something is missing.
    expect($("#site .setup-card .inline-action").textContent).toBe("Set up");
    $$("#site .setup-card button")
      .find((b) => b.textContent === "Show in Dev")!
      .click();
    await wait(30);
    expect($('.tabs [data-tab="dev"]').getAttribute("aria-selected")).toBe("true");
    expect($('.dev-item[data-key="once:pkg-composer-install"]').getAttribute("aria-selected")).toBe("true");
    $('.tabs [data-tab="overview"]').click();
    // Exited 0 but the backend still finds it missing (key:generate that couldn't write the
    // key): failed, its output in Dev, not Done.
    w.mockOv.shop.setup = ["key"];
    await state();
    $("#site .setup-card .inline-action").click();
    ($(".pop-confirm .primary") as HTMLElement).click();
    await wait(60);
    expect(calls("package_run").at(-1)![1].id).toBe("pkg-key-generate");
    w.mockPackageExit({ code: 0, at: 2 });
    await wait(80);
    expect($("#site .setup-card .error-text").textContent).toBe("The app key is still missing.");
    expect(steps().map(([s]) => s)).toEqual(["bad"]);
    expect($$("#site .setup-card button").map((b) => b.textContent)).toEqual(["Show in Dev", "Set up"]);
    // migrate that exited 0 and left the database file empty: said so.
    w.mockOv.shop.setup = ["database"];
    await state();
    $("#site .setup-card .inline-action").click();
    ($(".pop-confirm .primary") as HTMLElement).click();
    await wait(60);
    expect(calls("package_run").at(-1)![1].id).toBe("pkg-migrate");
    w.mockPackageExit({ code: 0, at: 3 });
    await wait(80);
    expect($("#site .setup-card .error-text").textContent).toBe("The database is still empty.");
    // A step refused before it ran (the .env copy): why, and no output to show.
    w.mockOv.shop.setup = ["env", "key"];
    w.mockFail = { setup_env: "/Users/x/Sites/shop/.env.example links outside the app folder" };
    await state();
    $("#site .setup-card .inline-action").click();
    ($(".pop-confirm .primary") as HTMLElement).click();
    await wait(60);
    delete w.mockFail;
    expect($("#site .setup-card .error-text").textContent).toBe("/Users/x/Sites/shop/.env.example links outside the app folder");
    expect($$("#site .setup-card button").map((b) => b.textContent)).toEqual(["Set up"]);
    // Fixed by hand: nothing missing, the card goes once another app was shown.
    w.mockOv.shop.setup = [];
    await state();
    expect($("#site .setup-card .error-text").textContent).toBe("/Users/x/Sites/shop/.env.example links outside the app folder");
    await select("vuefinder");
    await select("shop");
    expect(card()).toBeNull();
  });

  test("a migrate that failed halfway: its line stays until another app is shown, without Set up", async () => {
    await select("shop");
    w.mockOv.shop.setup = ["database"];
    await state();
    $("#site .setup-card .inline-action").click();
    ($(".pop-confirm .primary") as HTMLElement).click();
    await wait(60);
    expect(calls("package_run").at(-1)![1].id).toBe("pkg-migrate");
    // Some tables made, then an error: the backend no longer lists the step.
    w.mockOv.shop.setup = [];
    w.mockPackageExit({ code: 1, at: 1 });
    await wait(80);
    expect($("#site .setup-card .error-text").textContent).toBe("php artisan migrate failed (exit code 1).");
    expect(steps()).toEqual([["bad", "php artisan migrate"]]);
    expect($$("#site .setup-card button").map((b) => b.textContent)).toEqual(["Show in Dev"]);
    // A refresh doesn't take it; leaving the app does.
    await state();
    expect($("#site .setup-card .error-text").textContent).toBe("php artisan migrate failed (exit code 1).");
    await select("vuefinder");
    await select("shop");
    expect(card()).toBeNull();
  });
});
