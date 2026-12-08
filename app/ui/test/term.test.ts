import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, test } from "vite-plus/test";
import { ansi, clean, colorize, type LinkApp } from "../src/term";

describe("clean", () => {
  test("keeps what a terminal would show after \\r and backspaces", () => {
    expect(clean("12%\r50%\r100%")).toBe("100%");
    expect(clean("abX\bc")).toBe("abc");
    expect(clean("a\x01b\tc")).toBe("ab\tc");
  });
  test("drops escape codes", () => {
    expect(clean("\x1b[31mred\x1b[0m ok")).toBe("red ok");
    expect(clean("\x1b[2Kline")).toBe("line");
    expect(clean("a\r\n\x1b[?25lb\x1b[3;1Hc")).toBe("a\nbc");
  });
});

describe("clean follows cursor moves on a line", () => {
  // Symfony's ProgressBar (composer install): Cursor::moveToColumn(1), then clearLine().
  test("composer's progress bar is one bar, as it ends", () => {
    const bar = (n: number, fill: string, pct: string) => ` ${String(n).padStart(3)}/109 [${fill}]  ${pct}%`;
    const raw =
      "Installing dependencies from lock file\n" +
      bar(0, ">" + "-".repeat(27), "  0") +
      "\x1b[1G\x1b[2K" +
      bar(26, "======>" + "-".repeat(21), " 23") +
      "\x1b[1G\x1b[2K" +
      bar(109, "=".repeat(28), "100") +
      "\n";
    expect(clean(raw)).toBe(`Installing dependencies from lock file\n${bar(109, "=".repeat(28), "100")}\n`);
    // Unfinished, as the Dev tab draws its live line.
    expect(clean(raw.slice(0, raw.lastIndexOf("\x1b[1G")))).toBe(
      `Installing dependencies from lock file\n${bar(26, "======>" + "-".repeat(21), " 23")}`,
    );
  });
  // npm 10's spinner: readline's cursorTo(0) (ESC[1G) and clearLine(1) (ESC[0K).
  test("npm's spinner leaves only its last frame, and the line after it", () => {
    expect(clean("⠋\x1b[1G\x1b[0K⠙\x1b[1G\x1b[0K⠹\x1b[1G\x1b[0K\nadded 3 packages")).toBe("\nadded 3 packages");
    expect(clean("⠋\x1b[1G\x1b[0K⠙")).toBe("⠙");
  });
  // pnpm (log-update, ansi-escapes' eraseLines(2)): ESC[2K ESC[1A ESC[2K ESC[G.
  test("pnpm's two-line redraw goes up a line", () => {
    const raw = "Progress: resolved 1\nPackages: +3\x1b[2K\x1b[1A\x1b[2K\x1b[GProgress: resolved 9\nPackages: +9";
    expect(clean(raw)).toBe("Progress: resolved 9\nPackages: +9");
    // On one line (the Dev tab draws line by line) up stays on it.
    expect(clean("abc\x1b[1A\x1b[2K\x1b[Gxy")).toBe("xy");
  });
  // pnpm in a terminal (a one-off run's pty): ESC[K ESC[0J, then up as many rows as it
  // drew; the rows below are dropped, not left half-written.
  test("pnpm's terminal redraw erases below; down adds rows", () => {
    const raw =
      "Progress: resolved 484, reused 0, downloaded 1\nDownloading x: 0 B/18 MB\n" +
      "\x1b[K\x1b[0J\r\x1b[2AProgress: resolved 484, reused 0, downloaded 484, done\n" +
      "\x1b[K\x1b[0J\rdependencies:\n+ react 19";
    expect(clean(raw)).toBe("Progress: resolved 484, reused 0, downloaded 484, done\ndependencies:\n+ react 19");
    expect(clean("ab\x1b[1Bc")).toBe("ab\n  c");
    expect(clean("a\nb\nc\x1b[2A\x1b[1B\x1b[Gx")).toBe("a\nx\nc");
    expect(clean("abcd\x1b[3G\x1b[J")).toBe("ab");
    expect(clean("abcd\x1b[3G\x1b[1J")).toBe("   d");
    expect(clean("a\nb\nc\x1b[1A\x1b[2Jz")).toBe("a\n z");
  });
  test("columns, forward and back, partial erases", () => {
    expect(clean("abcdef\x1b[3Gx")).toBe("abxdef");
    expect(clean("abcdef\x1b[3G\x1b[K")).toBe("ab");
    expect(clean("abcdef\x1b[3G\x1b[1K")).toBe("   def");
    expect(clean("ab\x1b[2Cx")).toBe("ab  x");
    expect(clean("abcd\x1b[2Dx")).toBe("abxd");
    expect(clean("\x1b[5Gx")).toBe("    x");
  });
  test("\\r starts over only once something follows", () => {
    expect(clean("long line\rshort")).toBe("short");
    expect(clean("kept\r")).toBe("kept");
  });
  test("an erased color's reset is kept, so the color doesn't run on", () => {
    expect(clean("\x1b[32m 50%\x1b[0m\x1b[1G\x1b[2K100%", true)).toBe("\x1b[0m100%");
    const div = document.createElement("div");
    div.append(colorize(clean("\x1b[32mgo\x1b[0m\x1b[1G\x1b[2Kdone\nnext", true)));
    expect(div.querySelector(".ansi2")).toBeNull();
    expect(div.textContent).toBe("done\nnext");
  });
  test("redraws don't pile codes up", () => {
    const raw = Array.from({ length: 500 }, (_, i) => `\x1b[1G\x1b[2K\x1b[36m${i}\x1b[0m`).join("");
    expect(clean(raw)).toBe("499");
    expect(clean(raw, true).length).toBeLessThan(40);
  });
});

describe("ansi", () => {
  const render = (text: string) => {
    const div = document.createElement("div");
    div.append(ansi(text));
    return div;
  };
  test("colored runs become spans; text stays text", () => {
    const div = render("plain \x1b[91mbright <red>\x1b[0m done");
    expect(div.textContent).toBe("plain bright <red> done");
    const span = div.querySelector("span.ansi9");
    expect(span?.textContent).toBe("bright <red>");
    expect(div.innerHTML).not.toContain("\x1b");
  });
  test("bold, and reset ends it", () => {
    const div = render("\x1b[1mB\x1b[0m n");
    expect(div.querySelector("span.ansi-b")?.textContent).toBe("B");
    expect(div.lastChild?.textContent).toBe(" n");
  });
});

describe("ansi colors beyond the 16", () => {
  const render = (text: string) => {
    const div = document.createElement("div");
    div.append(ansi(text));
    return div.firstElementChild as HTMLElement;
  };
  test("backgrounds, 256 and RGB colors", () => {
    expect(render("\x1b[37;44m INFO \x1b[39;49m").className).toBe("ansi7 ansi-bg4");
    expect(render("\x1b[38;2;147;197;253mserver\x1b[0m").style.color).toBe("rgb(147, 197, 253)");
    expect(render("\x1b[38;5;196mred\x1b[0m").style.color).toBe("rgb(255, 0, 0)");
    expect(render("\x1b[38;5;9mred\x1b[0m").className).toBe("ansi9");
    expect(render("\x1b[2;3;4mx\x1b[22;23;24m").className).toBe("ansi-dim ansi-i ansi-u");
  });
});

describe("colorize", () => {
  const render = (text: string) => {
    const div = document.createElement("div");
    div.append(colorize(text));
    return div;
  };
  test("a plain line's leading time is muted and its level words colored", () => {
    const text = "[2026-10-17 10:00:01] local.WARNING: slow\n[17-Oct-2026 10:00:02] NOTICE: fpm is running";
    const div = render(text);
    expect([...div.querySelectorAll(".term-time")].map((s) => s.textContent)).toEqual(["[2026-10-17 10:00:01]", "[17-Oct-2026 10:00:02]"]);
    expect(div.querySelector(".ansi3")?.textContent).toBe("WARNING");
    expect(div.querySelector(".ansi6")?.textContent).toBe("NOTICE");
    expect(div.textContent).toBe(text);
  });
  test("lines with escape codes keep theirs, carried to the next line", () => {
    const div = render("\x1b[31mERROR one\ntwo\x1b[0m\nINFORMATION at 10:00:00");
    expect([...div.querySelectorAll(".ansi1")].map((s) => s.textContent)).toEqual(["ERROR one", "two"]);
    // Not a whole word, and no leading time: left alone.
    expect(div.querySelector(".ansi4, .term-time")).toBeNull();
  });
});

describe("progress and badges", () => {
  const render = (text: string) => {
    const div = document.createElement("div");
    div.append(colorize(clean(text, true)));
    return div;
  };

  test("backspaces between color resets overwrite, as docker logs of a counter show them", () => {
    // The real bytes of elpida-sphere's counter: ESC[0m pairs around every \b.
    const r = "\x1b[0m\x1b[0m";
    let raw = `${r}0%`;
    for (let n = 1; n <= 100; n++) raw += `${r}\b`.repeat(String(n - 1).length + 1) + `${r}${n}%`;
    raw += "\n";
    expect(clean(raw)).toBe("100%\n");
    const div = render(raw);
    expect(div.textContent).toBe("100%\n");
    expect(div.textContent).not.toContain("[0");
    // The same with \r.
    expect(render("0%\r\x1b[0m1%\r\x1b[32m100%\x1b[0m\n").textContent).toBe("100%\n");
  });

  test("badges keep their contrast: black on green, white on blue, black on cyan and yellow", () => {
    const css = document.createElement("style");
    css.textContent = readFileSync(resolve(import.meta.dirname, "../style.css"), "utf8");
    document.head.append(css);
    const badge = (text: string) => {
      const div = render(text);
      document.body.append(div);
      const span = div.querySelector("span")!;
      return [span.textContent, getComputedStyle(span).color, getComputedStyle(span).backgroundColor];
    };
    // Pint's PASS: bright black on green, bold.
    const [pass, fg] = badge("  \x1b[90;42;1m  PASS  \x1b[39;49;22m 1 file");
    expect(pass).toBe("  PASS  ");
    expect(["#000", "#000000", "rgb(0, 0, 0)"]).toContain(fg);
    for (const t of ["\x1b[30;42m PASS \x1b[39;49m", "\x1b[30;46m INFO \x1b[0m", "\x1b[30;43m WARN \x1b[0m"])
      expect(["#000", "#000000", "rgb(0, 0, 0)"]).toContain(badge(t)[1]);
    expect(["#fff", "#ffffff", "rgb(255, 255, 255)"]).toContain(badge("\x1b[37;44m INFO \x1b[0m")[1]);
    css.remove();
  });

  test("inverse swaps the colors, and the default ones too", () => {
    const span = render("\x1b[7m sel \x1b[27m").querySelector("span")!;
    expect(span.className).toBe("ansi0 ansi-bg7");
    expect(render("\x1b[32;7mok\x1b[0m").querySelector("span")!.className).toBe("ansi0 ansi-bg2");
  });
});

describe("links", () => {
  const render = (text: string) => {
    const div = document.createElement("div");
    div.append(colorize(clean(text, true)));
    document.body.append(div);
    return div;
  };
  const links = (div: HTMLElement) => [...div.querySelectorAll<HTMLElement>(".term-link")];

  test("URLs are found, also when a color splits one; text stays the same", () => {
    const div = render(
      "  ➜  Local:   \x1b[36mhttp://localhost:\x1b[1m5174\x1b[22m/\x1b[39m\nsee https://laravel.com/docs, then http://shop.test.",
    );
    expect(links(div).map((a) => a.dataset.url)).toEqual(["http://localhost:5174/", "https://laravel.com/docs", "http://shop.test"]);
    expect(links(div)[0].textContent).toBe("http://localhost:5174/");
    expect(links(div)[0].querySelector(".ansi-b")?.textContent).toBe("5174");
    expect(links(div)[0].title).toBe("⌘-click to open");
    expect(div.textContent).toBe("  ➜  Local:   http://localhost:5174/\nsee https://laravel.com/docs, then http://shop.test.");
  });

  test("many URLs cost one pass: 5000 lines, each with a colored URL, well under the old minutes", () => {
    const text = Array.from({ length: 5000 }, (_, i) => `\x1b[32m10:00:0${i % 10}\x1b[39m GET http://localhost:5173/f${i}.ts 200`).join(
      "\n",
    );
    const t = performance.now();
    const div = render(text);
    expect(performance.now() - t).toBeLessThan(5000);
    expect(links(div).length).toBe(5000);
    expect(links(div).at(-1)!.dataset.url).toBe("http://localhost:5173/f4999.ts");
    expect(div.textContent).toBe(clean(text));
  });

  test("⌘-click opens through open_url; a plain click opens nothing", async () => {
    const calls: [string, any][] = [];
    (window as any).__TAURI__ = { core: { invoke: async (cmd: string, args: any) => void calls.push([cmd, args]) } };
    const a = links(render("at http://localhost:5173/ now"))[0];
    a.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    expect(calls).toEqual([]);
    a.dispatchEvent(new MouseEvent("click", { bubbles: true, metaKey: true }));
    expect(calls).toEqual([["open_url", { url: "http://localhost:5173/" }]]);
  });

  test("⌘ held marks the page so a hovered link underlines", () => {
    dispatchEvent(new KeyboardEvent("keydown", { key: "Meta", metaKey: true }));
    expect(document.documentElement.classList.contains("link-mod")).toBe(true);
    dispatchEvent(new KeyboardEvent("keyup", { key: "Meta" }));
    expect(document.documentElement.classList.contains("link-mod")).toBe(false);
  });
});

describe("file locations", () => {
  const app: LinkApp = { site: "shop", path: "/Users/dev/shop", editor: "Zed" };
  const links = (text: string, a: LinkApp | null = app) => {
    const div = document.createElement("div");
    div.append(colorize(text, undefined, a ?? undefined));
    return [...div.querySelectorAll<HTMLElement>(".term-link")].map((l): Record<string, string> => ({
      ...l.dataset,
      text: l.textContent!,
      title: l.title,
    }));
  };
  const file = (text: string) => links(text).map((l) => `${l.file}:${l.line}`);

  test("rustc, panics, Go, PHP and Node locations link to the app's file and line", () => {
    expect(file("  --> src/bin/api.rs:1:12")).toEqual(["src/bin/api.rs:1"]);
    expect(file("   ::: src/lib.rs:3:5")).toEqual(["src/lib.rs:3"]);
    expect(file("thread 'main' panicked at src/main.rs:5:9:")).toEqual(["src/main.rs:5"]);
    expect(file("./main.go:4:2: undefined: y")).toEqual(["main.go:4"]);
    expect(file("handlers/user.go:12:9: cannot use x")).toEqual(["handlers/user.go:12"]);
    expect(file("Parse error in /Users/dev/shop/index.php:3")).toEqual(["index.php:3"]);
    expect(file("Warning: x in /Users/dev/shop/app/x.php on line 12")).toEqual(["app/x.php:12"]);
    expect(file("    at fn (/Users/dev/shop/server/x.js:42:7)")).toEqual(["server/x.js:42"]);
  });
  test("the link is the location, with a tooltip naming the editor, on a colored line too", () => {
    const [l] = links("\x1b[1m\x1b[94m--> \x1b[0msrc/bin/api.rs:1:12 and more");
    expect(l).toMatchObject({ text: "src/bin/api.rs:1:12", site: "shop", editor: "Zed", file: "src/bin/api.rs", line: "1" });
    expect(l.title).toMatch(/open in Zed$/);
  });
  test("dependencies, the toolchain and anything outside the app don't link", () => {
    for (const t of [
      "at /Users/dev/shop/vendor/laravel/x.php:10",
      "at /Users/dev/shop/node_modules/x/y.js:1:2",
      "--> vendor/x/y.php:3",
      "--> /Users/me/.cargo/registry/src/index.crates.io-1/serde-1.0/src/lib.rs:1:1",
      "--> /rustc/abc123/library/core/src/option.rs:2:5",
      "/usr/local/go/src/fmt/print.go:12:3",
      "/Users/dev/other/src/main.rs:1:1",
      "--> ../elsewhere/src/main.rs:1:1",
      "--> registry/src/foo.rs",
    ])
      expect(links(t), t).toEqual([]);
  });
  test("Node ESM and PHP stack frames link; a call that looks like one doesn't", () => {
    expect(file("    at file:///Users/dev/shop/server.mjs:4:7")).toEqual(["server.mjs:4"]);
    expect(file("#1 /Users/dev/shop/app/Jobs/X.php(34): App\\Jobs\\X->handle()")).toEqual(["app/Jobs/X.php:34"]);
    expect(links("console.log(5): done")).toEqual([]);
    expect(links("#1 /Users/dev/other/X.php(34): f()")).toEqual([]);
  });
  test("host:port is a host, not a file; a bare file with a line still links", () => {
    for (const t of ["api.example.com:443", "shop.test:443", '{"host":"shop.test:443"}', "DB_HOST=db.example.com:5432"])
      expect(links(t), t).toEqual([]);
    expect(links("shop.mac:443", { ...app, tld: "mac" })).toEqual([]);
    expect(file("./main.go:4:2: undefined: y")).toEqual(["main.go:4"]);
    expect(file("main.rs:5 failed")).toEqual(["main.rs:5"]);
    expect(file("src/main.rs:5:9")).toEqual(["src/main.rs:5"]);
  });
  test("dependencies are told by the part inside the app: an app may live in a vendor folder", () => {
    const inside: LinkApp = { ...app, path: "/Users/dev/vendor/shop" };
    expect(links("at /Users/dev/vendor/shop/src/a.php:3", inside).map((l) => l.file)).toEqual(["src/a.php"]);
    expect(links("at /Users/dev/vendor/shop/vendor/x/a.php:3", inside)).toEqual([]);
    expect(links("at /rustc/abc/library/core/src/option.rs:2:5", { ...app, path: "/rustc/abc" })).toEqual([]);
  });
  test("a line with a URL and a file links both, and a URL's own :port isn't a file", () => {
    expect(links("see https://example.com/docs and src/main.rs:5:9").map((l) => l.url ?? l.file)).toEqual([
      "https://example.com/docs",
      "src/main.rs",
    ]);
    expect(links("http://localhost:5173/src/main.js:12")).toHaveLength(1);
  });
  test("no app or no editor: no file links, URLs still link", () => {
    expect(links("src/main.rs:5:9", null)).toEqual([]);
    expect(links("src/main.rs:5:9", { ...app, editor: "" })).toEqual([]);
    expect(links("http://a.dev/x src/main.rs:5:9", { ...app, editor: undefined }).map((l) => l.url)).toEqual(["http://a.dev/x"]);
  });
  test("5,000 lines of cargo output are colored in well under a second", () => {
    const sample = [
      "   Compiling serde v1.0.229",
      "error[E0425]: cannot find value `x`",
      "  --> src/bin/api.rs:1:12",
      "    Finished `dev` profile in 3.41s",
      "INFO listening on http://127.0.0.1:8080",
    ];
    const lines = Array.from({ length: 5000 }, (_, i) => sample[i % sample.length]);
    const t = performance.now();
    for (const l of lines) colorize(l, undefined, app);
    expect(performance.now() - t).toBeLessThan(1000);
  });
});
