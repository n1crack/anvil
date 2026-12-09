//! What kind of application a folder is, and running apps that bring their own
//! server (Node, Rust, Go, .NET): Anvil starts them on a private port and Caddy
//! proxies `<name>.<tld>` to it.

use crate::platform::OwnGroup;
use crate::{Config, Site, Stopping, home, kill_orphans, runtimes};
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::Duration;

/// Every kind Anvil knows, in detection order.
pub const KINDS: [&str; 20] = [
    "laravel",
    "statamic",
    "symfony",
    "wordpress",
    "php",
    "next",
    "nuxt",
    "vite",
    "node",
    "laravel-rust",
    "laravel-go",
    "rust",
    "go",
    "dotnet",
    "django",
    "fastapi",
    "flask",
    "compose",
    "static",
    "folder",
];

pub fn label(kind: &str) -> &'static str {
    match kind {
        "laravel" => "Laravel",
        "statamic" => "Statamic",
        "symfony" => "Symfony",
        "wordpress" => "WordPress",
        "php" => "PHP",
        "next" => "Next.js",
        "nuxt" => "Nuxt",
        "vite" => "Vite",
        "node" => "Node.js",
        "laravel-rust" => "Laravel Rust",
        "laravel-go" => "Laravel Go",
        "rust" => "Rust",
        "go" => "Go",
        "dotnet" => ".NET",
        "django" => "Django",
        "fastapi" => "FastAPI",
        "flask" => "Flask",
        "compose" => "Docker Compose",
        "folder" => "Folder",
        _ => "Static",
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

/// Recognise a project from the files in its folder.
/// Whether the app's composer.json requires `package` (or for development).
pub fn requires(dir: &Path, package: &str) -> bool {
    let Ok(text) = fs::read_to_string(dir.join("composer.json")) else {
        return false;
    };
    // Most apps don't have it: no need to parse their composer.json. The name's last part,
    // as JSON may escape the slash (`laravel\/octane`).
    text.contains(package.rsplit('/').next().unwrap_or(package))
        && serde_json::from_str::<serde_json::Value>(&text).is_ok_and(|c| {
            ["require", "require-dev"]
                .iter()
                .any(|k| c[k].get(package).is_some())
        })
}

pub fn detect(dir: &Path) -> &'static str {
    let has = |f: &str| dir.join(f).exists();
    if has("artisan") {
        return if read(&dir.join("composer.json")).contains("\"statamic/cms\"") {
            "statamic"
        } else {
            "laravel"
        };
    }
    if has("bin/console")
        && read(&dir.join("composer.json")).contains("\"symfony/framework-bundle\"")
    {
        return "symfony";
    }
    // WordPress: its core at the top, or Bedrock's layout (core in web/wp, served from web).
    let bedrock = || {
        has("web/wp-config.php") && read(&dir.join("composer.json")).contains("\"roots/wordpress")
    };
    if has("wp-includes") && (has("wp-load.php") || has("wp-config.php")) || bedrock() {
        return "wordpress";
    }
    if has("composer.json") || has("index.php") || has("public/index.php") {
        return "php";
    }
    // Laravel for Rust and Go by their dependency on the framework; its own repositories
    // (`name = "laravel-rust"`, `module go.laravel.com`) are plain Rust and Go.
    if has("Cargo.toml") {
        let laravel = read(&dir.join("Cargo.toml")).lines().any(|l| {
            let l = l.trim();
            l == "[dependencies.laravel-rust]"
                || l.strip_prefix("laravel-rust")
                    .is_some_and(|r| r.trim_start().starts_with(['=', '.']))
        });
        return if laravel { "laravel-rust" } else { "rust" };
    }
    if has("go.mod") {
        let laravel = read(&dir.join("go.mod")).lines().any(|l| {
            let l = l.trim();
            let l = l.strip_prefix("require").map_or(l, str::trim_start);
            l.starts_with("go.laravel.com ") || l.starts_with("go.laravel.com/")
        });
        return if laravel { "laravel-go" } else { "go" };
    }
    let dotnet = fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        n.ends_with(".csproj") || n.ends_with(".fsproj") || n.ends_with(".sln")
    });
    if dotnet {
        return "dotnet";
    }
    // Python before package.json: Django and friends often carry a frontend too.
    if has("manage.py") && read(&dir.join("manage.py")).contains("django") {
        return "django";
    }
    let py = format!(
        "{}{}",
        read(&dir.join("pyproject.toml")),
        read(&dir.join("requirements.txt"))
    )
    .to_lowercase();
    // Next.js with a Flask API folder is a Node app; a Python app has its entry here.
    let entry = ["main.py", "app.py", "wsgi.py", "app/main.py"]
        .iter()
        .any(|f| has(f));
    if entry || !has("package.json") {
        if py.contains("fastapi") {
            return "fastapi";
        }
        if py.contains("flask") {
            return "flask";
        }
    }
    if has("package.json") {
        let pkg = read(&dir.join("package.json"));
        return if pkg.contains("\"next\"") {
            "next"
        } else if pkg.contains("\"nuxt\"") {
            "nuxt"
        } else if pkg.contains("\"vite\"") || pkg.contains("\"vite-plus\"") {
            // Vite+ is Vite: its `vp dev` needs `--port`, as $PORT means nothing to it.
            "vite"
        } else {
            "node"
        };
    }
    // A page to serve: any .html at the top or in public/.
    let page = |d: &Path| {
        fs::read_dir(d).into_iter().flatten().flatten().any(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n.ends_with(".html") || n.ends_with(".htm")
        })
    };
    let pages = page(dir) || page(&dir.join("public"));
    // A compose file beside dekit.yaml or mprocs.yaml is the deploy, not how it runs in dev.
    if crate::compose::file(dir).is_some() && !pages && crate::processes::task_file(dir).is_none() {
        return "compose";
    }
    // Nothing to serve: a project folder, not a site.
    if pages { "static" } else { "folder" }
}

/// A folder that is one project itself, not a folder of them: its kind. Adding it as a
/// folder of applications would serve its `app`, `vendor`, `node_modules`… as apps.
pub fn project_kind(dir: &Path) -> Option<&'static str> {
    let git = dir.join(".git").exists();
    // Pages alone don't make one: the old ~/Sites came with an index.html beside its sites.
    let sites_inside = || {
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.path().is_dir() && detect(&e.path()) != "folder")
    };
    match detect(dir) {
        "folder" if !git => None,
        "static" if !git && sites_inside() => None,
        kind => Some(kind),
    }
}

/// Whether Anvil gives the app an address: a Compose project's containers answer on
/// their own ports, and a plain folder has no page.
pub fn serves(kind: &str) -> bool {
    !matches!(kind, "compose" | "folder")
}

/// PHP kinds go through PHP-FPM; these run their own server behind the proxy.
pub fn runs_process(kind: &str) -> bool {
    runtime(kind).is_some()
}

pub fn runtime(kind: &str) -> Option<&'static str> {
    match kind {
        "next" | "nuxt" | "vite" | "node" => Some("node"),
        "rust" | "laravel-rust" => Some("rust"),
        "go" | "laravel-go" => Some("go"),
        "dotnet" => Some("dotnet"),
        "django" | "fastapi" | "flask" => Some("python"),
        _ => None,
    }
}

/// Laravel for Rust and Go: their own server behind the proxy, run as `laravel dev` runs them.
pub fn is_laravel_native(kind: &str) -> bool {
    matches!(kind, "laravel-rust" | "laravel-go")
}

/// Rust and Go apps build before they answer: their address says so (`Page`).
pub fn builds(kind: &str) -> bool {
    matches!(runtime(kind), Some("rust" | "go"))
}

/// What `laravel dev` starts in a Laravel Rust or Go app: package.json's `dev`, a
/// `concurrently` of `server`, `queue` and `vite`, as (name, command).
pub fn laravel_dev(dir: &Path) -> Vec<(String, String)> {
    crate::processes::script_texts(dir)
        .get("dev")
        .and_then(|s| crate::processes::concurrently(s))
        .unwrap_or_default()
}

pub fn is_php(kind: &str) -> bool {
    matches!(
        kind,
        "laravel" | "statamic" | "symfony" | "wordpress" | "php"
    )
}

/// The package manager a JS project uses, by its lockfile; npm without one.
pub fn js_manager(dir: &Path) -> &'static str {
    [
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("bun.lockb", "bun"),
        ("bun.lock", "bun"),
    ]
    .into_iter()
    .find(|(f, _)| dir.join(f).exists())
    .map_or("npm", |(_, m)| m)
}

const PNPM_INSTALL: &str = "pnpm install --config.strict-dep-builds=false";

/// pnpm's env name of `--config.virtual-store-type`.
pub const SHARED_VAR: &str = "pnpm_config_virtual_store_type";

/// The app's "Shared dependencies" as pnpm's setting, for every pnpm run with the app's
/// env (its processes, a terminal's `pnpm` shim): a plain `pnpm install` without it
/// quietly makes a full node_modules of the app's own again.
pub fn shared_env(site: &Site) -> Option<(String, String)> {
    (site.shared_deps == Some(true)).then(|| (SHARED_VAR.into(), "global".into()))
}

/// Whether a pnpm app's node_modules link into pnpm's store (its global virtual store):
/// the user's choice, else on for a worktree (a new checkout installs in a moment) and
/// off for an app. Never for Next.js: Turbopack doesn't compile files outside the project.
pub fn shared_deps(kind: &str, set: Option<bool>, worktree: bool) -> bool {
    kind != "next" && set.unwrap_or(worktree)
}

/// The shell command installing a JS project's dependencies with `manager`.
/// yarn comes through Corepack when it isn't on the PATH; pnpm is the user's or
/// Anvil's (`runtimes::pnpm_ready`). pnpm 11 fails an install whose dependencies'
/// build scripts it skipped (esbuild); a dev server runs without them, so that's no
/// reason to stop. `shared`: pnpm links node_modules into its store (`shared_deps`).
pub fn js_install(manager: &str, shared: bool) -> String {
    let via = |m: &str| {
        format!("$(command -v {m} || echo env COREPACK_ENABLE_DOWNLOAD_PROMPT=0 corepack {m})")
    };
    match manager {
        "pnpm" if shared => format!("{PNPM_INSTALL} --config.virtual-store-type=global"),
        "pnpm" => PNPM_INSTALL.into(),
        "yarn" => format!("{} install", via("yarn")),
        "bun" => "bun install".into(),
        _ => "npm install".into(),
    }
}

/// Whether a shell command runs a package script or a package's binary
/// (`npm run dev`, `pnpm build`, `yarn`, `bun run x`, `npx vite`), so needs node_modules.
fn runs_package_script(command: &str) -> bool {
    let words: Vec<&str> = command
        .split(|c: char| c.is_whitespace() || ";&|()'\"".contains(c))
        .filter(|w| !w.is_empty())
        .collect();
    words.iter().enumerate().any(|(i, w)| {
        let next = words.get(i + 1).copied().unwrap_or("");
        match *w {
            "npx" | "pnpx" | "bunx" => true,
            "npm" => matches!(next, "run" | "run-script" | "start" | "test" | "exec"),
            "bun" => matches!(next, "run" | "x" | "dev" | "start"),
            "pnpm" | "yarn" => !matches!(next, "install" | "i" | "add" | "dlx" | "create"),
            _ => false,
        }
    })
}

/// Remove `public/hot` once the dev server it names is gone. Laravel's Vite plugin writes
/// it on start and removes it when told to stop; one that ended any other way (crashed,
/// or ended on Windows, which can't tell a windowless process to stop) leaves it, and
/// pages then load their CSS and JS from nothing, ignoring `npm run build`'s.
pub fn clear_vite_hot(dir: &Path) {
    let hot = dir.join("public").join("hot");
    let Ok(url) = fs::read_to_string(&hot) else {
        return;
    };
    // `http://[::1]:5173`, `http://localhost:5173`, `http://127.0.0.1:5173`.
    let rest = url.trim().split_once("://").map_or("", |(_, r)| r);
    let Some((host, port)) = rest.trim_end_matches('/').rsplit_once(':') else {
        return;
    };
    let Ok(port) = port.parse::<u16>() else {
        return;
    };
    if !matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
        return;
    }
    let answers = |ip: std::net::IpAddr| {
        let addr = std::net::SocketAddr::new(ip, port);
        std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok()
    };
    if !answers([127, 0, 0, 1].into()) && !answers(std::net::Ipv6Addr::LOCALHOST.into()) {
        let _ = fs::remove_file(hot);
    }
}

/// `command`, first installing node_modules with the lockfile's manager when it
/// runs a package script and they are missing, so the install shows in its log.
/// It stops if the install fails, so its error is the last thing in the log.
/// An app's rows start together (Laravel Rust and Go: server, queue, Vite): one installs
/// under a lock in `run` (Anvil's own, never a shared /tmp another account could hold)
/// while the others wait for it, then find node_modules there.
pub fn with_js_install(dir: &Path, command: &str, shared: bool, run: &Path) -> String {
    if !runs_package_script(command) || !dir.join("package.json").exists() {
        return command.to_string();
    }
    let install = js_install(js_manager(dir), shared);
    if cfg!(windows) {
        // ponytail: rows starting together each install on Windows; lock it there when it bites.
        return format!("(if not exist node_modules {install}) && {command}");
    }
    let once = crate::shims::sh_quote(&format!("[ -d node_modules ] || {install}"));
    let lock = run.join(format!(
        "install-{:x}.lock",
        crate::stable_hash(&dir.display().to_string())
    ));
    let lock = crate::shims::sh_quote(&lock.display().to_string());
    // macOS has lockf, Linux util-linux's flock; both let go when the holder ends.
    let locked = if cfg!(target_os = "macos") {
        format!("lockf -k {lock} sh -c {once}")
    } else {
        format!(
            "if command -v flock >/dev/null; then flock {lock} sh -c {once}; else sh -c {once}; fi"
        )
    };
    // Always through the lock: a row starting mid-install sees node_modules half made.
    format!("{locked} && {command}")
}

/// `go run .`, or `go run ./cmd/<name>` when the root has no Go files and `cmd/` has one main.
fn go_run(dir: &Path) -> String {
    let go = |d: &Path| {
        fs::read_dir(d).is_ok_and(|r| {
            r.flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(".go"))
        })
    };
    let mains: Vec<String> = fs::read_dir(dir.join("cmd"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("main.go").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    match mains.as_slice() {
        [name] if !go(dir) => format!("go run ./cmd/{name}"),
        _ => "go run .".into(),
    }
}

/// `cargo run`, or `cargo run --bin <package>` when the crate has several binaries, no
/// `default-run`, and one is named like the package (cargo itself can't choose then).
fn cargo_run(dir: &Path) -> String {
    let toml: toml::Table = read(&dir.join("Cargo.toml")).parse().unwrap_or_default();
    let package = toml.get("package").and_then(|p| p.as_table());
    let name = package.and_then(|p| p.get("name")).and_then(|n| n.as_str());
    let (Some(name), false) = (name, package.is_some_and(|p| p.contains_key("default-run"))) else {
        return "cargo run".into();
    };
    let explicit = toml
        .get("bin")
        .and_then(|b| b.as_array())
        .cloned()
        .unwrap_or_default();
    let mut bins: Vec<String> = explicit
        .iter()
        .filter_map(|b| b.get("name")?.as_str().map(String::from))
        .collect();
    // Cargo infers src/main.rs and src/bin/* unless autobins is off (or a 2015 manifest with
    // [[bin]]), and src/main.rs not when a [[bin]] already points at it.
    let infers = package
        .is_some_and(|p| p.get("autobins").and_then(|a| a.as_bool()) != Some(false))
        && (explicit.is_empty() || package.is_some_and(|p| p.contains_key("edition")));
    let renamed = explicit
        .iter()
        .any(|b| b.get("path").and_then(|p| p.as_str()) == Some("src/main.rs"));
    if infers && !renamed && dir.join("src/main.rs").is_file() {
        bins.push(name.into());
    }
    for e in fs::read_dir(dir.join("src/bin"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|_| infers)
    {
        let p = e.path();
        let file = p.extension().is_some_and(|x| x == "rs");
        if file || p.join("main.rs").is_file() {
            bins.push(
                p.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    bins.sort();
    bins.dedup();
    if bins.len() > 1 && bins.iter().any(|b| b == name) {
        format!("cargo run --bin {name}")
    } else {
        "cargo run".into()
    }
}

/// The command Anvil runs when the app has no custom one. `$PORT` is set.
/// `spawn` installs node_modules first (`with_js_install`).
pub fn default_command(kind: &str, dir: &Path) -> Option<String> {
    let npm = |script: &str| format!("npm run {script}");
    Some(match kind {
        // Next ignores $HOSTNAME and would listen on every interface.
        "next" => npm("dev -- --hostname 127.0.0.1"),
        "nuxt" => npm("dev"),
        // Vite ignores $PORT, so pass it explicitly.
        "vite" => npm("dev -- --port $PORT --strictPort --host 127.0.0.1"),
        "node" => {
            let pkg = read(&dir.join("package.json"));
            if pkg.contains("\"dev\"") {
                npm("dev")
            } else {
                npm("start")
            }
        }
        // `laravel dev`'s server: it rebuilds and restarts on a change (nodemon or air).
        "laravel-rust" | "laravel-go" => laravel_dev(dir)
            .into_iter()
            .find(|(n, _)| n == "server")
            .map(|(_, c)| c)
            .unwrap_or_else(|| {
                if kind == "laravel-rust" {
                    "cargo run"
                } else {
                    "go run ."
                }
                .into()
            }),
        "rust" => cargo_run(dir),
        "go" => go_run(dir),
        "dotnet" => "dotnet run --urls http://127.0.0.1:$PORT".into(),
        "django" => uv_run(dir, "django", "python manage.py runserver 127.0.0.1:$PORT"),
        "fastapi" => uv_run(
            dir,
            "fastapi",
            &format!(
                "--with uvicorn uvicorn {}:app --host 127.0.0.1 --port $PORT --reload",
                asgi_module(dir)
            ),
        ),
        // Flask finds app.py or wsgi.py by itself.
        "flask" => uv_run(
            dir,
            "flask",
            "flask run --host 127.0.0.1 --port $PORT --debug",
        ),
        _ => return None,
    })
}

/// `uv run` with the project's dependencies: a pyproject.toml project gets its
/// own environment; requirements.txt goes into uv's cache, not the project; a
/// project declaring neither gets just its framework. Without its own [project],
/// --no-project keeps uv from adopting a pyproject.toml in a parent folder.
fn uv_run(dir: &Path, framework: &str, cmd: &str) -> String {
    // A pyproject.toml with only tool settings (ruff, poetry) isn't a uv project.
    if read(&dir.join("pyproject.toml")).contains("[project]") {
        format!("uv run {cmd}")
    } else if dir.join("requirements.txt").exists() {
        format!("uv run --no-project --with-requirements requirements.txt {cmd}")
    } else {
        format!("uv run --no-project --with {framework} {cmd}")
    }
}

const NEXT_CONFIGS: [&str; 5] = [
    "next.config.ts",
    "next.config.mjs",
    "next.config.js",
    "next.config.cjs",
    "next.config.mts",
];

fn next_config(dir: &Path) -> Option<PathBuf> {
    NEXT_CONFIGS
        .iter()
        .map(|f| dir.join(f))
        .find(|p| p.exists())
}

/// Whether a Next.js app accepts `.<tld>`. In development Next only answers
/// `localhost` and `*.localhost` unless `allowedDevOrigins` lists the address;
/// anywhere else the page loads but never becomes interactive.
pub fn next_allows(dir: &Path, tld: &str) -> bool {
    tld == "localhost"
        || next_config(dir).is_some_and(|p| {
            let text = read(&p);
            text.contains("allowedDevOrigins")
                && ['\'', '"', '`']
                    .iter()
                    .any(|q| text.contains(&format!(".{tld}{q}")))
        })
}

/// Add `allowedDevOrigins: ['**.<tld>']` to a Next.js app's config. Only a config
/// with one plain top-level object is edited; anything else is left to the user.
pub fn allow_next_origin(dir: &Path, tld: &str) -> Result<()> {
    let line = format!("  allowedDevOrigins: ['**.{tld}'],");
    let Some(path) = next_config(dir) else {
        return Ok(fs::write(
            dir.join("next.config.mjs"),
            format!("export default {{\n{line}\n}};\n"),
        )?);
    };
    let text = read(&path);
    let file = path.file_name().unwrap().to_string_lossy();
    if text.contains("allowedDevOrigins") {
        bail!("{file} already sets allowedDevOrigins; add '**.{tld}' to it");
    }
    let opens = |l: &str| {
        let l = l.trim_end();
        l == "export default {"
            || l.ends_with("= {")
                && ["const ", "let ", "var ", "module.exports"]
                    .iter()
                    .any(|p| l.starts_with(p))
    };
    let mut lines: Vec<&str> = text.lines().collect();
    let found: Vec<usize> = (0..lines.len()).filter(|&i| opens(lines[i])).collect();
    let [at] = found[..] else {
        bail!(
            "Couldn't find the config object in {file}; add {} to it",
            line.trim()
        );
    };
    lines.insert(at + 1, &line);
    Ok(fs::write(&path, lines.join("\n") + "\n")?)
}

/// Where a FastAPI app's `app` lives: main.py, app/main.py or app.py.
fn asgi_module(dir: &Path) -> &'static str {
    if dir.join("main.py").exists() {
        "main"
    } else if dir.join("app/main.py").exists() {
        "app.main"
    } else if dir.join("app.py").exists() {
        "app"
    } else {
        "main"
    }
}

/// Pick the runtime version for a project: `.anvil.toml`'s `node`, then `.nvmrc` /
/// `.node-version` for Node, otherwise the newest installed. Only installed ones count.
pub fn runtime_version(runtime: &str, dir: &Path) -> Option<String> {
    runtime_version_in(runtime, dir, runtimes::installed(runtime))
}

fn runtime_version_in(runtime: &str, dir: &Path, installed: Vec<String>) -> Option<String> {
    if runtime == "node" {
        if let Some(v) = crate::project::node(dir, &installed) {
            return Some(v);
        }
        for f in [".nvmrc", ".node-version"] {
            let want = read(&dir.join(f));
            let major = want
                .trim()
                .trim_start_matches('v')
                .split('.')
                .next()
                .unwrap_or("")
                .to_string();
            if installed.contains(&major) {
                return Some(major);
            }
        }
    }
    // uv's .python-version, e.g. 3.13 or 3.13.5.
    if runtime == "python" {
        let want: String = read(&dir.join(".python-version"))
            .trim()
            .split('.')
            .take(2)
            .collect::<Vec<_>>()
            .join(".");
        if installed.contains(&want) {
            return Some(want);
        }
    }
    installed.into_iter().next()
}

/// A stable private port per app: the configured one, or one derived from the
/// name, moved past ports other apps already took.
pub fn assign_ports(cfg: &Config, sites: &mut [Site]) {
    let mut taken: Vec<u16> = sites.iter().filter_map(|s| s.port).collect();
    for s in sites
        .iter_mut()
        .filter(|s| runs_process(&s.kind) && s.port.is_none())
    {
        // ponytail: hash-derived ports can shift if a new app collides first; set a port in the app to pin it.
        let port = hashed_port(&s.name, 41000, &taken, cfg);
        taken.push(port);
        s.port = Some(port);
    }
}

/// A stable port from `key` in `base..base + 4000`, moved up past `taken` and Anvil's own web ports.
pub fn hashed_port(key: &str, base: u16, taken: &[u16], cfg: &Config) -> u16 {
    let hash = crate::stable_hash(key);
    let mut port = base + (hash % 4000) as u16;
    while taken.contains(&port) || cfg.https_port == port || cfg.http_port == port {
        port += 1;
    }
    port
}

pub fn log_file(name: &str) -> PathBuf {
    log_in(&home(), name)
}

fn log_in(home: &Path, name: &str) -> PathBuf {
    home.join("log").join(format!("app-{name}.log"))
}

/// The last line a process printed, plain and short: what a crash notification says.
/// A Rust app's failed build says its first compiler error instead (`rust`).
pub fn last_line(name: &str, rust: bool) -> Option<String> {
    last_line_of(&log_file(name), rust)
}

/// A failed cargo build ends on its summary ("could not compile"; a watcher's `[...]` notes
/// may follow). The line of rustc's first error of that build, the latest one: after the
/// previous summary or restart marker, from its first `Compiling`/`Checking`.
fn rustc_error(lines: &[String]) -> Option<usize> {
    let summary = lines
        .iter()
        .rposition(|l| l.contains("could not compile"))?;
    if lines[summary + 1..].iter().any(|l| {
        !l.is_empty()
            && !l.starts_with('[')
            && !l.starts_with("warning: build failed, waiting for other jobs")
    }) {
        return None;
    }
    let restart = |l: &str| l.starts_with("[nodemon] restarting") || l.starts_with("[Running");
    let from = lines[..summary]
        .iter()
        .rposition(|l| l.contains("could not compile") || restart(l))
        .map_or(0, |i| i + 1);
    let from = lines[from..summary]
        .iter()
        .position(|l| l.starts_with("Compiling ") || l.starts_with("Checking "))
        .map_or(from, |i| from + i);
    (from..summary).find(|&i| {
        let l = &lines[i];
        (l.starts_with("error[E") || l.starts_with("error:")) && !l.contains("aborting due to")
    })
}

/// The last 8 KiB of a process's output as lines, without their colors.
fn tail(path: &Path) -> Option<Vec<String>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(8192))).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    Some(text.lines().map(crate::logs::strip_ansi).collect())
}

/// The first compiler error of a Rust or Go app's latest build, and where it is (rustc's
/// ` --> ` line), when that build failed. A watcher's latest build starts after its last
/// (re)start: nodemon's `[nodemon] starting`, cargo-watch's `[Running`, air's `… has changed`.
fn build_error(path: &Path, rust: bool) -> Option<(String, Option<String>)> {
    let lines: Vec<String> = tail(path)?.iter().map(|l| l.trim().to_string()).collect();
    let from = lines
        .iter()
        .rposition(|l| {
            l.starts_with("[nodemon] starting ")
                || l.starts_with("[Running ")
                || l.ends_with(" has changed")
        })
        .map_or(0, |i| i + 1);
    let lines = &lines[from..];
    if !rust {
        let first = lines.iter().find(|l| crate::logs::go_error(l))?;
        return Some((first.clone(), None));
    }
    let i = rustc_error(lines)?;
    let at = lines.get(i + 1).and_then(|l| l.strip_prefix("--> "));
    Some((lines[i].clone(), at.map(String::from)))
}

/// What a Rust or Go app's address shows while nothing answers there: a file Caddy serves
/// with a 502 (`pages`), which `Apps` rewrites as the app builds and ends.
#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    /// Loads the app once it answers.
    Building,
    /// The latest build's first error and where it is.
    Failed(String, Option<String>),
    NotRunning,
}

/// What a page asks for until the app answers: the app's own, else the page again, which
/// Caddy leaves out of the requests log.
pub const UP: &str = "/__anvil/up";

/// Where the pages are: `<app>.html`.
pub fn pages() -> PathBuf {
    home().join("run").join("pages")
}

fn page_in(home: &Path, name: &str) -> PathBuf {
    home.join("run").join("pages").join(format!("{name}.html"))
}

fn html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The page (mockup 11): Building asks every second, Failed every 2 s (a save rebuilds,
/// Rebuild on save); a different answer there (the app, or the next page) loads.
/// `no_clt`: a Rust app on a Mac without Apple's command line tools, which its build links
/// with; Failed says where to get them instead of where the output is.
fn page_html(name: &str, page: &Page, no_clt: bool) -> String {
    let name = html(name);
    let (title, body, every) = match page {
        Page::NotRunning => return crate::not_running_page(&name),
        Page::Building => (
            format!("{name} is building"),
            "<p>This page loads by itself when the build is done.</p>".to_string(),
            1000,
        ),
        Page::Failed(error, at) => {
            // rustc's `error[E0425]` in red; Go's line as it is.
            let error = match error.split_once(':') {
                Some((head, rest)) if head.starts_with("error") => {
                    format!("<b>{}</b>:{}", html(head), html(rest))
                }
                _ => html(error),
            };
            let at = at
                .as_deref()
                .map_or(String::new(), |a| format!("\n --&gt; {}", html(a)));
            let then = if no_clt {
                "Rust apps build with Apple's command line tools: Anvil › Finish setup.".into()
            } else {
                format!("The full output is in Anvil › {name} › Dev.")
            };
            (
                format!("{name} failed to build"),
                format!("<pre>{error}{at}</pre><p>{then}</p>"),
                2000,
            )
        }
    };
    let id = format!("{:08x}", crate::stable_hash(&format!("{title}{body}")));
    format!(
        "<!doctype html><title>{title}</title><meta name=\"color-scheme\" content=\"light dark\"><style>{PAGE_STYLE}</style><body><div><h2>{title}</h2>{body}</div><script>setInterval(async()=>{{try{{const r=await fetch(\"{UP}\",{{cache:\"no-store\",redirect:\"manual\"}});if(r.status!=502||!(await r.text()).includes(\"{id}\"))location.reload()}}catch{{}}}},{every})</script>"
    )
}

const PAGE_STYLE: &str = "body{margin:0;padding:8px;font:15px -apple-system,system-ui;display:grid;place-items:center;height:90vh;color:#444}p{color:inherit}pre{margin:14px 0;padding:10px 14px;border-radius:6px;background:#f3f1ef;color:#333;font:13px/1.5 ui-monospace,\"SF Mono\",Menlo,monospace;text-align:left;white-space:pre-wrap;overflow-wrap:anywhere;max-width:min(90vw,960px)}pre b{font-weight:600;color:#b3261e}@media (prefers-color-scheme:dark){body{background:#1c1b1a;color:#cfcac5}pre{background:#2a2826;color:#e6e1dc}pre b{color:#ff8a80}}";

/// Replace the app's page at once (Caddy never reads half of one); with `keep`, only make
/// one when there is none.
fn write_page(home: &Path, name: &str, page: &Page, keep: bool) {
    let file = page_in(home, name);
    if keep && file.exists() {
        return;
    }
    put(&file, &page_html(name, page, false), keep);
}

/// When the app started, new at each start of a plain Rust or Go app: its open pages
/// reload when it changes (`browser::reload_lines`, `r.js`).
fn write_started(home: &Path, name: &str) {
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    put(
        &page_in(home, name).with_extension("started"),
        &at.to_string(),
        false,
    );
}

/// `body` as `file` at once (Caddy never reads half of one); with `keep`, only when there
/// is none.
fn put(file: &Path, body: &str, keep: bool) {
    use std::io::Write;
    let dir = file.parent().unwrap_or(Path::new("."));
    let written = fs::create_dir_all(dir)
        .and_then(|()| tempfile::NamedTempFile::new_in(dir))
        .and_then(|mut t| {
            t.write_all(body.as_bytes())?;
            match keep {
                true => t.persist_noclobber(file).map(drop),
                false => t.persist(file).map(drop),
            }
            .map_err(|e| e.error)
        });
    if let Err(e) = written
        && !(keep && e.kind() == std::io::ErrorKind::AlreadyExists)
    {
        eprintln!("Anvil: couldn't write {}: {e}", file.display());
    }
}

/// A page for Caddy to serve for a Rust or Go app that hasn't run yet.
pub fn ensure_page(name: &str) {
    write_page(&home(), name, &Page::NotRunning, true);
}

fn last_line_of(path: &Path, rust: bool) -> Option<String> {
    let raw = tail(path)?;
    let lines: Vec<String> = raw.iter().map(|l| l.trim().to_string()).collect();
    let rustc = if rust { rustc_error(&lines) } else { None };
    let line = match rustc {
        Some(i) => match lines.get(i + 1).and_then(|l| l.strip_prefix("--> ")) {
            Some(at) => format!("{} ({at})", lines[i]),
            None => lines[i].clone(),
        },
        // A panic that ends the output: where and why, not the `note:` hint under it about a
        // backtrace. Another line after it (the panic was caught, the app went on) is the
        // cause instead; only its message, backtrace, blank and `note:` lines and cargo's
        // "process didn't exit" may follow.
        None => match rust
            .then(|| {
                let i = lines
                    .iter()
                    .rposition(|l| l.starts_with("thread '") && l.contains(" panicked at "))?;
                // Indented lines are the panic's only before its blank line, backtrace or note.
                let mut head = true;
                let mut own = |l: &String| {
                    let bt = crate::logs::backtrace_line(l);
                    let ok = l.trim().is_empty()
                        || bt
                        || l.starts_with("note:")
                        || l.starts_with("error: process didn't exit successfully")
                        || (head && l.starts_with([' ', '\t']));
                    head &= !(bt || l.trim().is_empty() || l.starts_with("note:"));
                    ok
                };
                (i + 2..lines.len()).all(|j| own(&raw[j])).then_some(i)
            })
            .flatten()
        {
            Some(i) => {
                let at = lines[i].split_once("panicked at ").map_or("", |(_, r)| r);
                match lines
                    .get(i + 1)
                    .filter(|m| !m.is_empty() && !m.starts_with("note:"))
                {
                    Some(msg) => format!("panicked at {} {msg}", at.trim_end_matches(':')),
                    None => format!("panicked at {at}"),
                }
            }
            None => lines.into_iter().rev().find(|l| !l.is_empty())?,
        },
    };
    Some(match line.char_indices().nth(160) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line,
    })
}

/// Empty the output of every app and process that no Anvil runs now: their screens
/// show only the current run. Commands run once (`<site>#<id>`) keep their logs.
pub fn clear_stale_logs() {
    clear_stale_in(&home());
}

fn clear_stale_in(home: &Path) {
    let Ok(dir) = fs::read_dir(home.join("log")) else {
        return;
    };
    for f in dir.flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        let Some(key) = name
            .strip_prefix("app-")
            .and_then(|n| n.strip_suffix(".log"))
        else {
            continue;
        };
        // A symlink is not ours to empty.
        let file = f.file_type().is_ok_and(|t| t.is_file());
        if !key.contains('#') && file && !running_in(home, key) {
            let _ = fs::OpenOptions::new()
                .write(true)
                .open(f.path())
                .and_then(|l| l.set_len(0));
        }
    }
    clear_stale_pages_in(home);
}

/// An app's address that no Anvil runs says not running, not "building" (a killed Anvil's
/// left over): the CLI's `anvil start` and the app's start.
pub fn clear_stale_pages() {
    clear_stale_pages_in(&home());
}

fn clear_stale_pages_in(home: &Path) {
    for f in fs::read_dir(home.join("run").join("pages"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let file = f.file_name().to_string_lossy().into_owned();
        if let Some(name) = file.strip_suffix(".html")
            && !running_in(home, name)
        {
            write_page(home, name, &Page::NotRunning, false);
        }
    }
}

fn pid_in(home: &Path, name: &str) -> PathBuf {
    home.join("run").join(format!("app-{name}.pids"))
}

/// Whether any Anvil (the app or `anvil start`) is running this app right now: its
/// own server or any of its processes (`<name>@<process>`, a queue or Vite).
pub fn running_anywhere(name: &str) -> bool {
    let home = home();
    let own = format!("app-{name}@");
    running_in(&home, name)
        || fs::read_dir(home.join("run")).is_ok_and(|dir| {
            dir.flatten().any(|f| {
                let file = f.file_name().to_string_lossy().into_owned();
                file.strip_prefix(&own)
                    .and_then(|k| k.strip_suffix(".pids"))
                    .is_some_and(|k| running_in(&home, &format!("{name}@{k}")))
            })
        })
}

fn running_in(home: &Path, name: &str) -> bool {
    fs::read_to_string(pid_in(home, name)).is_ok_and(|f| {
        f.lines()
            .skip(1)
            .any(|l| crate::alive(l.split(' ').next().unwrap_or(l)))
    })
}

/// Stop what a crashed Anvil left running: every app, process and tunnel whose pid file's
/// owner is gone (see `kill_orphans`). Run once at startup, before `clear_stale_logs`.
pub fn kill_all_orphans() {
    orphans_in(&home());
}

fn orphans_in(home: &Path) {
    let Ok(dir) = fs::read_dir(home.join("run")) else {
        return;
    };
    for f in dir.flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        // tunnel-<site>: a shared app's cloudflared (`tunnel`).
        if (name.starts_with("app-") || name.starts_with("tunnel-")) && name.ends_with(".pids") {
            kill_orphans(&f.path(), true);
        }
    }
    // Then what no pid file names any more, by the tag `spawn` gives a dev shell.
    let home = home.display().to_string();
    crate::kill_tagged_orphans(|t| t.strip_prefix(&home).is_some_and(|k| k.starts_with(':')));
}

/// How long a dev process gets to exit after SIGTERM before it is killed.
pub const GRACE: Duration = Duration::from_secs(5);

/// Apps started from Anvil, by site name.
pub struct Apps {
    /// Where pid and log files go (Anvil's home; a temp folder in tests).
    home: PathBuf,
    children: BTreeMap<String, Child>,
    /// When each child was started, in Unix seconds.
    started: BTreeMap<String, u64>,
    /// The folder each child was started in.
    dirs: BTreeMap<String, PathBuf>,
    /// Keys of `children` that are an app's other processes, not apps.
    processes: BTreeSet<String>,
    /// Keys of `processes` started by `run_once`, with the script's name: they are meant to end.
    once: BTreeMap<String, String>,
    /// How children that ended without `stop` ended, until stopped or started again.
    exits: BTreeMap<String, Exit>,
    /// Each app's terminal size in characters (its Dev output pane), as the UI last said.
    sizes: BTreeMap<String, (u16, u16)>,
    /// Rust and Go apps, from `start` to `take`: what their address shows (`Page`).
    builds: BTreeMap<String, Build>,
}

/// A Rust or Go app's build, for its page.
struct Build {
    rust: bool,
    /// Run by its own watcher (`laravel dev`'s nodemon or air), which lives on after a
    /// failed build and builds again on a change.
    watcher: bool,
    /// How long its output was when last read.
    read: u64,
    page: Page,
    /// Unix seconds when `page` last changed.
    since: u64,
}

/// COLUMNS and LINES when the UI hasn't said (autostart): Laravel's and Symfony's
/// padding fits a terminal this wide.
pub const TERM_SIZE: (u16, u16) = (100, 30);

/// How a process ended on its own.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Exit {
    /// `None` when a signal ended it.
    pub code: Option<i32>,
    /// Unix seconds.
    pub at: u64,
}

impl Default for Apps {
    fn default() -> Self {
        Apps::in_home(home())
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Keys whose folder is gone: one `stat` each, the cheap sign that a site vanished.
pub fn gone_dirs(running: &[(String, PathBuf)]) -> Vec<&str> {
    let gone = |(_, d): &&(String, PathBuf)| !d.exists();
    running
        .iter()
        .filter(gone)
        .map(|(k, _)| k.as_str())
        .collect()
}

impl Apps {
    fn in_home(home: PathBuf) -> Self {
        Apps {
            home,
            children: BTreeMap::new(),
            started: BTreeMap::new(),
            dirs: BTreeMap::new(),
            processes: Default::default(),
            once: Default::default(),
            exits: BTreeMap::new(),
            sizes: BTreeMap::new(),
            builds: BTreeMap::new(),
        }
    }

    /// The size of the pane `site`'s output shows in: processes started from now on are
    /// told it as COLUMNS and LINES.
    pub fn set_size(&mut self, site: &str, columns: u16, lines: u16) {
        self.sizes.insert(
            site.to_string(),
            (columns.clamp(20, 1000), lines.clamp(5, 500)),
        );
    }

    pub fn running(&mut self, name: &str) -> bool {
        let ended = self
            .children
            .get_mut(name)
            .and_then(|c| match c.try_wait() {
                Ok(None) => None,
                Ok(Some(status)) => Some(status.code()),
                Err(_) => Some(None),
            });
        if let Some(code) = ended {
            self.children.remove(name);
            self.started.remove(name);
            if let Some(dir) = self.dirs.get(name) {
                clear_vite_hot(dir);
            }
            let at = unix_now();
            self.exits.insert(name.to_string(), Exit { code, at });
        }
        // A Rust or Go app's address: why it ended (a failed build, else not running); under
        // its own watcher, whether the latest build failed or another one began.
        let alive = self.children.contains_key(name);
        if let Some(b) = self.builds.get_mut(name)
            && (ended.is_some() || (alive && b.watcher))
        {
            let log = log_in(&self.home, name);
            let len = fs::metadata(&log).map_or(0, |m| m.len());
            if ended.is_some() || len != b.read {
                b.read = len;
                let page = match build_error(&log, b.rust) {
                    Some((error, at)) => Page::Failed(error, at),
                    None if alive => Page::Building,
                    None => Page::NotRunning,
                };
                if page != b.page {
                    let no_clt = b.rust && !crate::clt_installed();
                    put(
                        &page_in(&self.home, name),
                        &page_html(name, &page, no_clt),
                        false,
                    );
                    b.page = page;
                    b.since = unix_now();
                }
            }
        }
        alive
    }

    /// Apps whose own watcher runs on after their latest build failed (`laravel dev`):
    /// crashed, as a plain Rust or Go app whose build fails is.
    pub fn failed_builds(&self) -> Vec<String> {
        self.builds
            .iter()
            .filter(|(k, b)| matches!(b.page, Page::Failed(..)) && self.children.contains_key(*k))
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// The first error of `name`'s latest build, with where, when it failed (`Page::Failed`),
    /// and since when: what its row says, and why no crash notification does.
    pub fn failed_build(&self, name: &str) -> Option<(String, u64)> {
        let b = self.builds.get(name)?;
        let Page::Failed(error, at) = &b.page else {
            return None;
        };
        let line = at
            .as_ref()
            .map_or(error.clone(), |at| format!("{error} ({at})"));
        Some((line, b.since))
    }

    /// Plain Rust and Go apps that run or ended on their own, with their folder and
    /// runtime: what Rebuild on save watches. Read from memory: asked every 2 s.
    pub fn plain_builds(&self) -> Vec<(String, PathBuf, &'static str)> {
        self.builds
            .iter()
            .filter(|(k, b)| {
                !b.watcher && (self.children.contains_key(*k) || self.exits.contains_key(*k))
            })
            .filter_map(|(k, b)| {
                let dir = self.dirs.get(k)?.clone();
                Some((k.clone(), dir, if b.rust { "rust" } else { "go" }))
            })
            .collect()
    }

    /// Processes that ended on their own (not `run_once` ones), newest record per key.
    pub fn crashed(&mut self) -> Vec<(String, Exit)> {
        let keys: Vec<String> = self.children.keys().cloned().collect();
        for k in keys {
            self.running(&k);
        }
        self.exits
            .iter()
            .filter(|(k, _)| !self.once.contains_key(*k))
            .map(|(k, e)| (k.clone(), e.clone()))
            .collect()
    }

    /// The script a `run_once` key runs (`build:all` for `<site>#build-all`).
    pub fn once_name(&self, key: &str) -> Option<&str> {
        self.once.get(key).map(String::as_str)
    }

    /// Every running or crashed process of `site`, `<site>@…` and `<site>#…`, whether
    /// or not detection still lists it (a renamed script, an edited `.anvil.toml`).
    pub fn process_keys(&self, site: &str) -> Vec<String> {
        let mine = |k: &&String| {
            k.strip_prefix(site)
                .is_some_and(|rest| rest.starts_with(['@', '#']))
        };
        let mut keys: Vec<String> = self.children.keys().filter(mine).cloned().collect();
        keys.extend(self.exits.keys().filter(mine).cloned());
        keys.sort();
        keys.dedup();
        keys
    }

    /// How a `run_once` command ended, once it has.
    pub fn finished(&mut self, key: &str) -> Option<Exit> {
        self.running(key);
        self.exits.get(key).cloned()
    }

    /// Running keys with their process-group pid; `true` for an app's other processes.
    pub fn list(&mut self) -> Vec<(String, u32, bool)> {
        let keys: Vec<String> = self.children.keys().cloned().collect();
        for k in keys {
            self.running(&k);
        }
        self.children
            .iter()
            .map(|(k, c)| (k.clone(), c.id(), self.processes.contains(k)))
            .collect()
    }

    /// A one-off script, as a process of the app (key `<site>#<id>`); its end is not a
    /// crash. Its log holds the last run.
    pub fn run_once(
        &mut self,
        site: &Site,
        script: &crate::processes::Script,
        cfg: &crate::Config,
    ) -> Result<()> {
        let key = crate::processes::once_key(&site.name, &script.id);
        if self.running(&key) {
            return Ok(());
        }
        if let Some(other) = other_composer(&script.id)
            && self.running(&crate::processes::once_key(&site.name, other))
        {
            bail!(
                "Composer is already running for {}. Wait for it to finish.",
                site.name
            );
        }
        self.spawn(
            &key,
            &site.path,
            &script.run,
            crate::processes::env(cfg, site, crate::processes::is_test_script(&script.name))?,
            true,
        )?;
        self.processes.insert(key.clone());
        self.once.insert(key, script.label().to_string());
        Ok(())
    }

    /// `cfg.tld` lets dev servers that check the Host header (Vite, Nuxt) accept `<name>.<tld>`.
    pub fn start(&mut self, site: &Site, cfg: &crate::Config) -> Result<()> {
        if self.running(&site.name) {
            return Ok(());
        }
        let runtime = runtime(&site.kind)
            .with_context(|| format!("{} apps are served by Anvil directly", label(&site.kind)))?;
        let version = site.runtime_version.clone().with_context(|| {
            format!(
                "{0} isn't installed in Anvil yet — add it in Settings › {0}",
                runtimes::name(runtime)
            )
        })?;
        runtimes::check_own(runtime, &version)?;
        let command = site
            .command
            .clone()
            .with_context(|| format!("No command to start {}", site.name))?;
        let port = site.port.context("No port assigned")?;

        // app_env: Python's version and uv environment rules on top of the runtime's.
        let mut env = app_env(site, runtime, &version);
        env.extend(crate::worktrees::checked_env(cfg, site, false)?);
        env.extend([
            ("PORT".to_string(), port.to_string()),
            // Best effort: most dev servers honour one of these and stay off the LAN.
            ("HOST".into(), "127.0.0.1".into()),
            ("HOSTNAME".into(), "127.0.0.1".into()),
            ("ASPNETCORE_URLS".into(), format!("http://127.0.0.1:{port}")),
            // Vite rejects unknown hosts; a leading dot allows every name under the tld.
            (
                "__VITE_ADDITIONAL_SERVER_ALLOWED_HOSTS".into(),
                format!(".{}", cfg.tld),
            ),
            // Django's ALLOWED_HOSTS reads it (create's settings.py).
            ("ANVIL_TLD".into(), cfg.tld.clone()),
        ]);
        // Nuxt's CLI answers 403 to a host it doesn't know on its loading and error
        // pages, and reads no allowed hosts but portless's: Anvil is that proxy here.
        if site.kind == "nuxt" {
            env.push(("PORTLESS_URL".into(), crate::site_url(cfg, site)));
        }
        // Laravel for Rust and Go listen where these say (127.0.0.1:8000 otherwise); the
        // process's variables win over .env.
        if is_laravel_native(&site.kind) {
            env.push(("SERVER_HOST".into(), "127.0.0.1".into()));
            env.push(("SERVER_PORT".into(), port.to_string()));
        }
        // A package script (`npm run dev:server`) needs Node.js beside the app's language.
        if runtime != "node"
            && runs_package_script(&command)
            && let Some(v) = runtime_version("node", &site.path)
        {
            with_runtime(&mut env, "node", &v);
        }
        self.spawn(&site.name, &site.path, &command, env, false)?;
        if builds(&site.kind) {
            write_page(&self.home, &site.name, &Page::Building, false);
            // After the page: an open page reloads into "building", not the last one.
            if !is_laravel_native(&site.kind) {
                write_started(&self.home, &site.name);
            }
            let build = Build {
                rust: runtime == "rust",
                watcher: is_laravel_native(&site.kind),
                read: 0,
                page: Page::Building,
                since: unix_now(),
            };
            self.builds.insert(site.name.clone(), build);
        }
        Ok(())
    }

    /// One of an app's other processes (queue, Vite…), see `processes`; `cfg` as in `start`.
    pub fn start_process(
        &mut self,
        site: &Site,
        p: &crate::processes::Process,
        cfg: &crate::Config,
    ) -> Result<()> {
        let key = crate::processes::key(&site.name, &p.id);
        if self.running(&key) {
            return Ok(());
        }
        // Done by the caller beforehand, so this is quick; without its binary Octane would
        // offer to download one into the project.
        crate::octane::prepare(site, p)?;
        self.spawn(
            &key,
            &site.path,
            &p.command,
            process_env(site, p, cfg)?,
            false,
        )?;
        self.processes.insert(key);
        Ok(())
    }

    /// Run `command` in `dir` as its own process group, output to `log_file(key)`, with
    /// colors as in a terminal. The log starts empty, as a new terminal does. With `tty`
    /// (one-off runs) its output is a terminal on Unix (`platform::Pty`), so progress
    /// redraws; long-running processes keep pipes.
    fn spawn(
        &mut self,
        key: &str,
        dir: &Path,
        command: &str,
        env: Vec<(String, String)>,
        tty: bool,
    ) -> Result<()> {
        // Its old shell, if a killed Anvil left one, ends first (by its pid file, else by
        // its tag): nothing writes the log meanwhile, and its port is free again.
        kill_orphans(&pid_in(&self.home, key), true);
        let tag = format!("anvil:{}:{key}", self.home.display());
        crate::kill_tagged_orphans(|t| t == &tag["anvil:".len()..]);
        crate::state_dirs_in(&self.home)?;
        // Emptied apart: Windows can't shorten a file opened only to append to.
        fs::File::create(log_in(&self.home, key))?;
        let log = fs::OpenOptions::new()
            .append(true)
            .open(log_in(&self.home, key))?;
        let command = crate::processes::with_ansi(command);
        // The trailing argument is $0: it tags the shell with Anvil's home so a
        // crashed Anvil's leftovers can be recognised and cleaned up (above).
        // The app's "Shared dependencies" came with its env (`shared_env`).
        let shared = env.iter().any(|(k, _)| k == SHARED_VAR);
        let command = with_js_install(dir, &command, shared, &self.home.join("run"));
        if command.contains("pnpm") {
            runtimes::pnpm_ready(&env)?;
        }
        // `<site>`, `<site>@<process>` or `<site>#<script>`.
        let site = key.split(['@', '#']).next().unwrap_or(key);
        let (columns, lines) = self.sizes.get(site).copied().unwrap_or(TERM_SIZE);
        let mut cmd = crate::platform::shell(&command, Some(&tag));
        cmd.current_dir(dir)
            .envs(crate::processes::COLOR_ENV)
            .env("COLUMNS", columns.to_string())
            .env("LINES", lines.to_string())
            .envs(env)
            .stdin(Stdio::null());
        let pty = crate::platform::Pty::attach(&mut cmd, tty, columns, lines)?;
        if pty.is_none() {
            cmd.stdout(log.try_clone()?)
                .stderr(log.try_clone()?)
                .own_group();
        }
        let child = cmd
            .spawn()
            .with_context(|| format!("failed to start {key}"))?;
        drop(cmd); // its copies of the terminal
        if let Some(pty) = pty {
            pty.copy_to(log, child.id());
        }
        let at = crate::started(child.id()).unwrap_or_default();
        fs::write(
            pid_in(&self.home, key),
            format!("{}\n{} {at}", crate::owner_line(), child.id()).trim_end(),
        )?;
        self.exits.remove(key);
        self.dirs.insert(key.to_string(), dir.to_path_buf());
        self.children.insert(key.to_string(), child);
        self.started.insert(key.to_string(), unix_now());
        Ok(())
    }

    /// When a running child was started, in Unix seconds.
    pub fn started(&self, key: &str) -> Option<u64> {
        self.started.get(key).copied()
    }

    /// Process-group leader of a running app.
    pub fn pid(&mut self, name: &str) -> Option<u32> {
        self.running(name).then(|| self.children[name].id())
    }

    pub fn stop(&mut self, name: &str) {
        if let Some(s) = self.take(name) {
            s.wait(GRACE);
        }
    }

    /// Forget `name` and hand back its process to stop with `Stopping::wait` once the
    /// lock on `Apps` is released: a shutdown can take 5 s.
    pub fn take(&mut self, name: &str) -> Option<Stopping> {
        self.take_showing(name, &Page::NotRunning)
    }

    /// `take` for a start that follows (Rebuild on save): meanwhile a Rust or Go app's
    /// address says it builds, and asks again.
    pub fn take_to_restart(&mut self, name: &str) -> Option<Stopping> {
        self.take_showing(name, &Page::Building)
    }

    /// The start after `take_to_restart` was called off (a Stop or Quit meanwhile) or
    /// failed: the address says not running, unless the app was started again since. Only
    /// an app with a page (Rust or Go) gets one.
    pub fn restart_called_off(&self, name: &str) {
        if !self.builds.contains_key(name) && page_in(&self.home, name).exists() {
            write_page(&self.home, name, &Page::NotRunning, false);
        }
    }

    fn take_showing(&mut self, name: &str, page: &Page) -> Option<Stopping> {
        if self.builds.remove(name).is_some() {
            write_page(&self.home, name, page, false);
        }
        self.processes.remove(name);
        self.once.remove(name);
        self.exits.remove(name);
        let dir = self.dirs.remove(name);
        self.started.remove(name);
        let child = self.children.remove(name)?;
        Some(Stopping {
            child,
            pid_files: vec![pid_in(&self.home, name)],
            dir,
        })
    }

    /// Running children with the folder they were started in.
    pub fn running_dirs(&self) -> Vec<(String, PathBuf)> {
        let dir = |k: &String| self.dirs.get(k).map(|d| (k.clone(), d.clone()));
        self.children.keys().filter_map(dir).collect()
    }

    /// `take` everything (app, processes, one-off scripts, crash records) of a site that is
    /// not in `sites` any more, a worktree whose folder is gone.
    pub fn take_vanished(&mut self, sites: &[Site]) -> Vec<Stopping> {
        let gone = |k: &&String| {
            let site = k.split(['@', '#']).next().unwrap_or(k);
            !sites.iter().any(|s| s.name == site)
        };
        let keys: Vec<String> = self
            .children
            .keys()
            .chain(self.exits.keys())
            .filter(gone)
            .cloned()
            .collect();
        keys.iter().filter_map(|k| self.take(k)).collect()
    }

    /// `take` every app and process, to stop together with `stop_all`.
    pub fn take_all(&mut self) -> Vec<Stopping> {
        // A Rust or Go app whose build failed has no process, but its page says so.
        let names: BTreeSet<String> = self
            .children
            .keys()
            .chain(self.builds.keys())
            .cloned()
            .collect();
        names.iter().filter_map(|n| self.take(n)).collect()
    }

    /// Running apps (not their other processes).
    pub fn names(&mut self) -> Vec<String> {
        let names: Vec<String> = self
            .children
            .keys()
            .filter(|k| !self.processes.contains(*k))
            .cloned()
            .collect();
        names.into_iter().filter(|n| self.running(n)).collect()
    }
}

impl Drop for Apps {
    fn drop(&mut self) {
        crate::stop_all(self.take_all(), GRACE);
    }
}

/// A process's environment: Anvil's PATH, plus `PORT` for a server row (`$PORT` in its
/// command), and Vite's allowed hosts as for the app itself (`start`).
pub(crate) fn process_env(
    site: &Site,
    p: &crate::processes::Process,
    cfg: &crate::Config,
) -> Result<Vec<(String, String)>> {
    let mut env = crate::processes::env(cfg, site, false)?;
    env.extend(p.port.map(|port| ("PORT".to_string(), port.to_string())));
    // Octane finds its server's binary on PATH; behind HTTPS it makes https:// URLs.
    if p.id == crate::octane::ID
        && let Some(server) = crate::octane::server(&site.path)
    {
        if let Some((_, path)) = env.iter_mut().find(|(k, _)| k == "PATH") {
            *path = crate::prepend_path(&crate::octane::dir(server), path);
        }
        if site.secure {
            env.push(("OCTANE_HTTPS".into(), "true".into()));
        }
        match server {
            crate::octane::Server::FrankenPhp => {
                crate::octane::frankenphp_env(cfg, site, &mut env)?
            }
            crate::octane::Server::Swoole => crate::octane::swoole_env(cfg, site, &mut env)?,
            crate::octane::Server::RoadRunner => {}
        }
    }
    env.push((
        "__VITE_ADDITIONAL_SERVER_ALLOWED_HOSTS".into(),
        format!(".{}", cfg.tld),
    ));
    Ok(env)
}

/// Anvil's pnpm downloaded for `command` before `Apps` is locked: a download under that
/// lock holds up every poll, and Quit, for its whole length. `spawn`'s check then finds it.
pub fn pnpm_first(site: &Site, command: &str, cfg: &Config) -> Result<()> {
    let installs = runs_package_script(command)
        && site.path.join("package.json").exists()
        && js_manager(&site.path) == "pnpm";
    if command.contains("pnpm") || installs {
        runtimes::pnpm_ready(&crate::processes::env(cfg, site, false)?)?;
    }
    Ok(())
}

/// `id`'s toolchain added to `env`: its variables, and its bin folder first on `env`'s PATH.
pub(crate) fn with_runtime(env: &mut Vec<(String, String)>, id: &str, version: &str) {
    for (k, v) in runtimes::env(id, version) {
        if k != "PATH" {
            env.push((k, v));
            continue;
        }
        // runtimes::env's PATH is the toolchain's bin folder, then Anvil's own PATH.
        let Some(bin) = std::env::split_paths(&v).next() else {
            continue;
        };
        match env.iter_mut().find(|(k, _)| k == "PATH") {
            Some((_, path)) => *path = crate::prepend_path(&bin, path),
            None => env.push((k, v)),
        }
    }
}

/// The runtime's environment for one app. Python leaves the version to the
/// project (`.python-version`, `requires-python`) unless it is pinned in Anvil,
/// and keeps uv's environment out of the project, so an existing `.venv` stays.
fn app_env(site: &Site, runtime: &str, version: &str) -> Vec<(String, String)> {
    let mut env = runtimes::env(runtime, version);
    if runtime == "python" {
        if !site.runtime_pinned {
            env.retain(|(k, _)| k != "UV_PYTHON");
        }
        let venvs = home().join("cache").join("uv-venvs").join(&site.name);
        env.push(("UV_PROJECT_ENVIRONMENT".into(), venvs.display().to_string()));
    }
    env
}

/// Validate a custom start command before it is saved.
pub fn check_command(command: &str) -> Result<()> {
    if command.trim().is_empty() || command.contains('\0') {
        bail!("The start command can't be empty");
    }
    Ok(())
}

/// The other Composer command in an app's Packages list: run together, the two write
/// over each other in `vendor`.
fn other_composer(id: &str) -> Option<&'static str> {
    match id {
        "pkg-composer-install" => Some("pkg-composer-update"),
        "pkg-composer-update" => Some("pkg-composer-install"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_panicking_rust_app_crashes_with_its_panic_not_the_backtrace_note() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.log");
        let out = "listening\nthread 'main' (7461862) panicked at p.rs:2:76:\nboom 1\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n";
        fs::write(&f, out).unwrap();
        let said = "panicked at p.rs:2:76 boom 1";
        assert_eq!(last_line_of(&f, true).as_deref(), Some(said));
        let traced = out.replace("note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace", "stack backtrace:\n   0: p::main\n             at ./p.rs:2:76\nnote: Some details are omitted, run with `RUST_BACKTRACE=full` for a verbose backtrace.");
        fs::write(&f, traced).unwrap();
        assert_eq!(last_line_of(&f, true).as_deref(), Some(said));
        // Not a Rust app's: the last line, as before.
        assert!(last_line_of(&f, false).unwrap().starts_with("note: Some"));
        // The panic was caught and the app went on, then ended for another reason: that line.
        fs::write(&f, format!("{out}error: process didn't exit successfully: `target/debug/p` (exit status: 1)\nlistening again\n")).unwrap();
        assert_eq!(last_line_of(&f, true).as_deref(), Some("listening again"));
        // cargo's own closing line after a panic is still the panic's.
        fs::write(&f, format!("{out}error: process didn't exit successfully: `target/debug/p` (exit status: 101)\n")).unwrap();
        assert_eq!(last_line_of(&f, true).as_deref(), Some(said));
        // assert_eq!'s extra lines belong to it.
        fs::write(&f, "thread 'main' panicked at t.rs:4:17:\nassertion `left == right` failed\n  left: 2\n right: 3\nnote: run with `RUST_BACKTRACE=1`\n").unwrap();
        assert_eq!(
            last_line_of(&f, true).as_deref(),
            Some("panicked at t.rs:4:17 assertion `left == right` failed")
        );
    }

    // Real output (2026-12-08): cargo 1.99 with Anvil's colors, go 1.26 `go run .`,
    // nodemon 3.1.11 running `cargo run` with laravel-rust's flags, air 1.67.4 with
    // laravel-go's .air.toml (`main_only`: it prints only `… has changed`).
    const CARGO_FAILED: &str = "\x1b[1m\x1b[92m   Compiling\x1b[0m tiny v0.1.0 (/private/tmp/bs/tiny)\n\x1b[1m\x1b[91merror[E0425]\x1b[0m\x1b[1m: cannot find value `y` in this scope\x1b[0m\n \x1b[1m\x1b[94m--> \x1b[0msrc/main.rs:6:5\n  \x1b[1m\x1b[94m|\x1b[0m\n\x1b[1m\x1b[94m6\x1b[0m \x1b[1m\x1b[94m|\x1b[0m     y;\n  \x1b[1m\x1b[94m|\x1b[0m     \x1b[1m\x1b[91m^\x1b[0m\n  \x1b[1m\x1b[94m|\x1b[0m\n\x1b[1m\x1b[96mhelp\x1b[0m: a local variable with a similar name exists\n  \x1b[1m\x1b[94m|\x1b[0m\n\x1b[1m\x1b[94m6\x1b[0m \x1b[91m- \x1b[0m    \x1b[91my\x1b[0m;\n\x1b[1m\x1b[94m6\x1b[0m \x1b[92m+ \x1b[0m    \x1b[92ml\x1b[0m;\n  \x1b[1m\x1b[94m|\x1b[0m\n\n\x1b[1mFor more information about this error, try `rustc --explain E0425`.\x1b[0m\n\x1b[1m\x1b[91merror\x1b[0m: could not compile `tiny` (bin \"tiny\") due to 1 previous error\n";
    const NODEMON_OK: &str = "\x1b[33m[nodemon] 3.1.11\x1b[39m\n\x1b[33m[nodemon] to restart at any time, enter `rs`\x1b[39m\n\x1b[33m[nodemon] watching path(s): src/**/* Cargo.toml Cargo.lock .env\x1b[39m\n\x1b[33m[nodemon] watching extensions: rs,sql,toml,lock,env\x1b[39m\n\x1b[32m[nodemon] starting `cargo run`\x1b[39m\n\x1b[1m\x1b[92m   Compiling\x1b[0m tiny v0.1.0 (/private/tmp/bs/tiny)\n\x1b[1m\x1b[92m    Finished\x1b[0m `dev` profile [unoptimized + debuginfo] target(s) in 0.13s\n\x1b[1m\x1b[92m     Running\x1b[0m `/tmp/bs/target/debug/tiny`\ntiny v1 listening on 18999\nGET / HTTP/1.1\n";
    const NODEMON_AGAIN: &str = "\x1b[32m[nodemon] restarting due to changes...\x1b[39m\n\x1b[32m[nodemon] starting `cargo run`\x1b[39m\n";
    const NODEMON_CRASHED: &str =
        "\x1b[31m[nodemon] app crashed - waiting for file changes before starting...\x1b[39m\n";
    const AIR_OK: &str = "[warning] build.bin is deprecated; set build.entrypoint instead\ngotiny v1 listening on 18998\n";
    const AIR_FAILED: &str = "main.go has changed\n# gotiny\n./main.go:12:2: undefined: y\ngotiny v1 listening on 18998\n";

    #[test]
    fn a_failed_build_is_told_from_the_real_output_tail() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.log");
        let error = |out: &str, rust: bool| {
            fs::write(&f, out).unwrap();
            build_error(&f, rust)
        };
        let rust = || {
            Some((
                "error[E0425]: cannot find value `y` in this scope".to_string(),
                Some("src/main.rs:6:5".to_string()),
            ))
        };
        // `cargo run` and `go run .` that ended.
        assert_eq!(error(CARGO_FAILED, true), rust());
        assert_eq!(
            error("# gotiny\n./main.go:7:2: undefined: y\n", false),
            Some(("./main.go:7:2: undefined: y".into(), None))
        );
        // A build that worked, then a panic, isn't a failed build.
        let panic = "   Compiling x v0.1.0 (/p)\n    Finished `dev` profile\n     Running `target/debug/x`\nthread 'main' panicked at src/main.rs:2:5:\nboom\n";
        assert_eq!(error(panic, true), None);
        assert_eq!(
            error(
                "listening\npanic: boom\n\ngoroutine 1 [running]:\nmain.main()\n\t/p/main.go:9 +0x1c\nexit status 2\n",
                false
            ),
            None
        );

        // nodemon: the latest build failed, and the app waits for a change…
        let failed = format!("{NODEMON_OK}{NODEMON_AGAIN}{CARGO_FAILED}{NODEMON_CRASHED}");
        assert_eq!(error(&failed, true), rust());
        // …until the next one starts.
        assert_eq!(error(&format!("{failed}{NODEMON_AGAIN}"), true), None);
        assert_eq!(error(NODEMON_OK, true), None);

        // air: the failed build's error, even with the previous binary running again…
        assert_eq!(
            error(&format!("{AIR_OK}{AIR_FAILED}"), false),
            Some(("./main.go:12:2: undefined: y".into(), None))
        );
        // …or none (the first build), until the next change builds.
        let first = "[warning] build.bin is deprecated; set build.entrypoint instead\n# gotiny\n./main.go:12:2: undefined: y\n/bin/sh: /tmp/bs/gotiny/storage/framework/air/main: No such file or directory\n";
        assert!(error(first, false).is_some());
        assert_eq!(error(&format!("{first}main.go has changed\n"), false), None);
        assert_eq!(
            error(
                &format!("{AIR_OK}{AIR_FAILED}main.go has changed\ngotiny v2 listening on 18998\n"),
                false
            ),
            None
        );
    }

    #[test]
    fn the_build_page_says_what_it_is_escaped_and_polls() {
        let building = page_html("a<b>", &Page::Building, false);
        assert!(building.contains("<title>a&lt;b&gt; is building</title>"));
        assert!(building.contains("<p>This page loads by itself when the build is done.</p>"));
        assert!(
            building.contains("fetch(\"/__anvil/up\"") && building.ends_with(",1000)</script>")
        );
        assert!(!building.contains("a<b>"));

        let failed = page_html(
            "tracker",
            &Page::Failed(
                "error[E0308]: expected `Vec<u8>`, found `&str` </pre><script>".into(),
                Some("src/main.rs:4:5".into()),
            ),
            false,
        );
        assert!(failed.contains("<h2>tracker failed to build</h2><pre><b>error[E0308]</b>: expected `Vec&lt;u8&gt;`, found `&amp;str` &lt;/pre&gt;&lt;script&gt;\n --&gt; src/main.rs:4:5</pre><p>The full output is in Anvil › tracker › Dev.</p>"));
        assert!(failed.ends_with(",2000)</script>"));
        assert_eq!(failed.matches("<script>").count(), 1);
        // Go's error is its line, nothing in red.
        let go = page_html(
            "api",
            &Page::Failed("./main.go:7:2: undefined: y".into(), None),
            false,
        );
        assert!(go.contains("<pre>./main.go:7:2: undefined: y</pre>"));
        // A Rust app on a Mac without Apple's command line tools: where to get them instead.
        let link = Page::Failed(
            "error: linking with `cc` failed: exit status: 1".into(),
            None,
        );
        let no_clt = page_html("rustapp", &link, true);
        assert!(no_clt.contains(
            "</pre><p>Rust apps build with Apple's command line tools: Anvil › Finish setup.</p>"
        ));
        assert!(!no_clt.contains("The full output"));
        // Dark as the mockups are.
        assert!(failed.contains("@media (prefers-color-scheme:dark){body{background:#1c1b1a"));
        // Each page knows itself by its text: another one there reloads it.
        let id = |p: &str| p.split(".includes(\"").nth(1).unwrap()[..8].to_string();
        assert_ne!(
            id(&building),
            id(&page_html("a<b>", &Page::Failed("x".into(), None), false))
        );
        assert_eq!(
            id(&building),
            id(&page_html("a<b>", &Page::Building, false))
        );
        // Not running is the page every other app gets.
        assert_eq!(
            page_html("api", &Page::NotRunning, false),
            crate::not_running_page("api")
        );
    }

    #[test]
    fn a_rust_apps_page_follows_its_build_start_and_stop() {
        let dir = project(&[("pages/x", "")]);
        let home = dir.join("home");
        let mut apps = Apps::in_home(home.clone());
        let page = || fs::read_to_string(page_in(&home, "shop")).unwrap_or_default();
        let build = |watcher| Build {
            rust: true,
            watcher,
            read: 0,
            page: Page::Building,
            since: 0,
        };
        // `cargo run` whose build fails ends: its first error, until it's stopped.
        fs::write(dir.join("out"), CARGO_FAILED).unwrap();
        apps.spawn("shop", &dir, "cat out; exit 101", vec![], false)
            .unwrap();
        apps.builds.insert("shop".into(), build(false));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!apps.running("shop"));
        assert!(page().contains("<h2>shop failed to build</h2><pre><b>error[E0425]</b>"));
        assert!(apps.failed_builds().is_empty(), "a crash already");
        let (error, since) = apps.failed_build("shop").unwrap();
        assert_eq!(
            error,
            "error[E0425]: cannot find value `y` in this scope (src/main.rs:6:5)"
        );
        assert!(since > 0);
        // Crashed, it's still watched: a save rebuilds it.
        assert_eq!(apps.plain_builds(), [("shop".into(), dir.clone(), "rust")]);
        // Stopping everything (Quit, the CLI's end) says not running, crashed apps too.
        assert!(apps.take_all().is_empty());
        assert!(page().contains("<h2>shop is not running</h2>"));
        assert!(apps.plain_builds().is_empty());

        // A save's restart: building between the stop and the start; called off, not
        // running, unless it was started again meanwhile.
        apps.spawn("shop", &dir, "exec sleep 30", vec![], false)
            .unwrap();
        apps.builds.insert("shop".into(), build(false));
        apps.take_to_restart("shop").unwrap().wait(GRACE);
        assert!(page().contains("<h2>shop is building</h2>"));
        apps.builds.insert("shop".into(), build(false));
        apps.restart_called_off("shop");
        assert!(page().contains("shop is building"));
        apps.builds.remove("shop");
        apps.restart_called_off("shop");
        assert!(page().contains("shop is not running"));
        // A failed start of an app without a page (not Rust or Go) makes none.
        apps.restart_called_off("api");
        assert!(!page_in(&home, "api").exists());

        // Under nodemon it lives on: failed, then building again on the next start.
        fs::write(
            dir.join("out"),
            format!("{NODEMON_OK}{NODEMON_AGAIN}{CARGO_FAILED}{NODEMON_CRASHED}"),
        )
        .unwrap();
        apps.spawn("shop", &dir, "cat out; exec sleep 30", vec![], false)
            .unwrap();
        apps.builds.insert("shop".into(), build(true));
        std::thread::sleep(Duration::from_millis(300));
        assert!(apps.running("shop"));
        assert_eq!(apps.failed_builds(), ["shop"]);
        assert!(apps.failed_build("shop").is_some());
        assert!(page().contains("shop failed to build"));
        // Its own watcher rebuilds it.
        assert!(apps.plain_builds().is_empty());
        use std::io::Write;
        fs::OpenOptions::new()
            .append(true)
            .open(log_in(&home, "shop"))
            .unwrap()
            .write_all(NODEMON_AGAIN.as_bytes())
            .unwrap();
        assert!(apps.running("shop"));
        assert!(apps.failed_builds().is_empty());
        assert!(page().contains("<h2>shop is building</h2>"));
        apps.stop("shop");
        assert!(page().contains("shop is not running"));

        // A killed Anvil's "building" goes at the next start.
        write_page(&home, "shop", &Page::Building, false);
        clear_stale_in(&home);
        assert!(page().contains("shop is not running"));
        // A page is made only where there is none.
        write_page(&home, "shop", &Page::Building, true);
        assert!(page().contains("shop is not running"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_cargo_build_says_the_error_not_the_summary() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.log");
        let cargo = "   Compiling x v0.1.0 (/p)\nerror[E0425]: cannot find value `y` in this scope\n --> src/main.rs:4:5\n  |\n4 |     y;\n  |     ^ not found in this scope\n\nFor more information about this error, try `rustc --explain E0425`.\nerror: could not compile `x` (bin \"x\") due to 1 previous error\n";
        fs::write(&f, cargo).unwrap();
        assert_eq!(
            last_line_of(&f, true).as_deref(),
            Some("error[E0425]: cannot find value `y` in this scope (src/main.rs:4:5)")
        );
        // Only the summary (the error scrolled out of the tail): that is the line.
        fs::write(
            &f,
            "error: could not compile `x` (bin \"x\") due to 1 previous error\n",
        )
        .unwrap();
        assert!(
            last_line_of(&f, true)
                .unwrap()
                .starts_with("error: could not compile")
        );
        // A Node log with an `error:` line of its own keeps the last line.
        fs::write(
            &f,
            "error: payment failed for order 12\nTypeError: x is undefined\n",
        )
        .unwrap();
        assert_eq!(
            last_line_of(&f, false).as_deref(),
            Some("TypeError: x is undefined")
        );
        assert_eq!(
            last_line_of(&f, true).as_deref(),
            Some("TypeError: x is undefined")
        );
        // Two builds: the second one's error, not the first's.
        let build = |e: &str, at: &str| {
            format!(
                "   Compiling x v0.1.0 (/p)\n{e}\n --> {at}\n  |\nerror: could not compile `x` (bin \"x\") due to 1 previous error\n"
            )
        };
        fs::write(
            &f,
            format!(
                "{}[nodemon] restarting due to changes...\n{}[nodemon] app crashed - waiting for file changes\n",
                build("error[E0425]: cannot find value `y` in this scope", "src/main.rs:4:5"),
                build("error[E0308]: mismatched types", "src/db.rs:9:1"),
            ),
        )
        .unwrap();
        assert_eq!(
            last_line_of(&f, true).as_deref(),
            Some("error[E0308]: mismatched types (src/db.rs:9:1)")
        );
        // A workspace's job warning after the summary doesn't hide the error.
        fs::write(
            &f,
            format!(
                "{}warning: build failed, waiting for other jobs to finish...\n",
                build("error[E0308]: mismatched types", "src/db.rs:9:1")
            ),
        )
        .unwrap();
        assert_eq!(
            last_line_of(&f, true).as_deref(),
            Some("error[E0308]: mismatched types (src/db.rs:9:1)")
        );
        // Go and the rest: the last line.
        fs::write(&f, "# x\n./main.go:4:2: undefined: y\n").unwrap();
        assert_eq!(
            last_line_of(&f, false).as_deref(),
            Some("./main.go:4:2: undefined: y")
        );
    }

    /// An app pinned to the developer's own Rust after it's gone: refused, saying so, rather
    /// than run with no cargo or another one.
    #[test]
    #[cfg(unix)]
    fn a_pin_to_your_own_rust_that_is_gone_says_so() {
        let _env = crate::lock(&crate::ENV_LOCK);
        let d = tempfile::tempdir().unwrap();
        let app = d.path().join("crate");
        fs::create_dir_all(app.join("src")).unwrap();
        fs::write(app.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        fs::write(app.join("src/main.rs"), "fn main() {}\n").unwrap();
        let (old_path, old_cargo) = (crate::env_path(), std::env::var_os("CARGO_HOME"));
        // No cargo anywhere: an empty CARGO_HOME, and PATH without the folders that have one.
        let path: Vec<&str> = old_path
            .split(':')
            .filter(|p| !Path::new(p).join("cargo").exists())
            .collect();
        // SAFETY: every test that sets ANVIL_HOME, PATH or CARGO_HOME holds ENV_LOCK.
        unsafe {
            std::env::set_var("ANVIL_HOME", d.path().join("anvil"));
            std::env::set_var("CARGO_HOME", d.path().join("cargo"));
            std::env::set_var("PATH", path.join(":"));
        }
        let mut cfg = crate::Config::default();
        cfg.links.insert("crate".into(), app.clone());
        let pin = crate::set_site_runtime(&mut cfg, "crate", Some(runtimes::SYSTEM.into()));
        cfg.sites.entry("crate".into()).or_default().runtime = Some(runtimes::SYSTEM.into());
        let site = crate::sites(&cfg)
            .into_iter()
            .find(|s| s.name == "crate")
            .unwrap();
        let rows = crate::processes::env(&cfg, &site, false).map(drop);
        let start = Apps::in_home(d.path().join("anvil")).start(&site, &cfg);
        unsafe {
            std::env::set_var("PATH", old_path);
            match old_cargo {
                Some(c) => std::env::set_var("CARGO_HOME", c),
                None => std::env::remove_var("CARGO_HOME"),
            }
        }
        let gone = "Your own Rust isn't found anymore — pick a version in Settings › Rust";
        assert_eq!(rows.unwrap_err().to_string(), gone);
        assert_eq!(start.unwrap_err().to_string(), gone);
        assert_eq!(
            pin.unwrap_err().to_string(),
            "Rust (your own) isn't installed"
        );
    }

    /// Each start of a plain Rust or Go app is written for its open pages (`r.js` asks
    /// `<app>.started`): a second start changes it. Laravel Rust and Go restart inside
    /// their own watcher, which Anvil doesn't see: none for them.
    #[test]
    fn a_rust_apps_every_start_is_written_for_its_open_pages() {
        let _env = crate::lock(&crate::ENV_LOCK);
        let dir = project(&[("started/x", "")]);
        let home = dir.join("home");
        // SAFETY: every test that sets ANVIL_HOME holds ENV_LOCK.
        unsafe { std::env::set_var("ANVIL_HOME", &home) };
        let mut apps = Apps::in_home(home.clone());
        let mut site = site_at(&dir);
        site.kind = "rust".into();
        site.runtime_version = Some("1.0.0".into());
        site.command = Some("sleep 30".into());
        site.port = Some(1);
        let cfg = crate::Config::default();
        let file = home.join("run/pages/shop.started");
        apps.start(&site, &cfg).unwrap();
        let first = fs::read_to_string(&file).unwrap();
        assert!(!first.is_empty());
        apps.stop("shop");
        apps.start(&site, &cfg).unwrap();
        assert_ne!(fs::read_to_string(&file).unwrap(), first);
        apps.stop("shop");
        site.name = "ferris".into();
        site.kind = "laravel-rust".into();
        apps.start(&site, &cfg).unwrap();
        assert!(home.join("run/pages/ferris.html").exists());
        assert!(!home.join("run/pages/ferris.started").exists());
        apps.stop("ferris");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn go_runs_on_the_newest_installed_toolchain_whatever_go_mod_says() {
        // Installed lists are newest first, so the newest that satisfies go.mod is the newest;
        // when none does, it is still the newest and Go's own "requires go >= ..." shows.
        let dir = tempfile::tempdir().unwrap();
        let installed = || vec!["1.27.2".to_string(), "1.26.0".to_string()];
        for want in ["go 1.26", "go 1.27.2", "go 1.27.3", "go 1.28"] {
            fs::write(dir.path().join("go.mod"), format!("module x\n\n{want}\n")).unwrap();
            let pick = runtime_version_in("go", dir.path(), installed());
            assert_eq!(pick.as_deref(), Some("1.27.2"), "{want}");
        }
    }

    #[test]
    fn go_and_rust_default_commands_pick_the_binary() {
        use super::default_command;
        use std::fs;
        let make = |files: &[(&str, &str)]| {
            let d = tempfile::tempdir().unwrap();
            for (f, c) in files {
                let p = d.path().join(f);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, c).unwrap();
            }
            d
        };
        let go = |files: &[(&str, &str)]| default_command("go", make(files).path()).unwrap();
        assert_eq!(go(&[("cmd/web/main.go", "")]), "go run ./cmd/web");
        assert_eq!(go(&[("main.go", "")]), "go run .");
        assert_eq!(go(&[("main.go", ""), ("cmd/web/main.go", "")]), "go run .");
        assert_eq!(
            go(&[("cmd/a/main.go", ""), ("cmd/b/main.go", "")]),
            "go run ."
        );
        let pkg = "[package]\nname = \"shop\"\n";
        let rust = |files: &[(&str, &str)]| default_command("rust", make(files).path()).unwrap();
        // Two binaries, one named after the package.
        assert_eq!(
            rust(&[
                ("Cargo.toml", pkg),
                ("src/main.rs", ""),
                ("src/bin/seed.rs", "")
            ]),
            "cargo run --bin shop"
        );
        let bins = "[[bin]]\nname = \"shop\"\npath = \"src/a.rs\"\n[[bin]]\nname = \"worker\"\npath = \"src/b.rs\"\n";
        assert_eq!(
            rust(&[("Cargo.toml", &format!("{pkg}{bins}"))]),
            "cargo run --bin shop"
        );
        let dr = format!("{pkg}default-run = \"seed\"\n");
        assert_eq!(
            rust(&[
                ("Cargo.toml", &dr),
                ("src/main.rs", ""),
                ("src/bin/seed.rs", "")
            ]),
            "cargo run"
        );
        assert_eq!(
            rust(&[("Cargo.toml", pkg), ("src/main.rs", "")]),
            "cargo run"
        );
        // src/main.rs renamed by a [[bin]]: one binary, `server`.
        let renamed = format!(
            "{pkg}edition = \"2021\"\n[[bin]]\nname = \"server\"\npath = \"src/main.rs\"\n"
        );
        assert_eq!(
            rust(&[
                ("Cargo.toml", &renamed),
                ("src/main.rs", ""),
                ("src/bin/seed.rs", "")
            ]),
            "cargo run"
        );
        // autobins off: src/main.rs and src/bin/* aren't binaries.
        let off = format!(
            "{pkg}edition = \"2021\"\nautobins = false\n[[bin]]\nname = \"worker\"\npath = \"src/w.rs\"\n"
        );
        assert_eq!(
            rust(&[
                ("Cargo.toml", &off),
                ("src/main.rs", ""),
                ("src/bin/seed.rs", "")
            ]),
            "cargo run"
        );
        // Several binaries, none named like the package: undecidable.
        assert_eq!(
            rust(&[
                ("Cargo.toml", pkg),
                ("src/bin/a.rs", ""),
                ("src/bin/b.rs", "")
            ]),
            "cargo run"
        );
    }

    #[test]
    fn last_line_is_the_last_printed_one_plain() {
        let dir = std::env::temp_dir().join(format!("anvil-last-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.log");
        fs::write(
            &f,
            "starting\n\x1b[31mError: connect ECONNREFUSED 127.0.0.1:5432\x1b[0m\n\n  \n",
        )
        .unwrap();
        assert_eq!(
            last_line_of(&f, false).as_deref(),
            Some("Error: connect ECONNREFUSED 127.0.0.1:5432")
        );
        fs::write(&f, "x".repeat(300)).unwrap();
        assert_eq!(last_line_of(&f, false).unwrap().chars().count(), 161);
        fs::write(&f, "").unwrap();
        assert_eq!(last_line_of(&f, false), None);
        assert_eq!(last_line_of(&dir.join("none.log"), false), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_composer_commands_exclude_each_other_only() {
        use super::other_composer;
        assert_eq!(
            other_composer("pkg-composer-install"),
            Some("pkg-composer-update")
        );
        assert_eq!(
            other_composer("pkg-composer-update"),
            Some("pkg-composer-install")
        );
        assert_eq!(other_composer("pkg-js-install"), None);
    }

    #[test]
    fn running_anywhere_counts_the_apps_processes() {
        let _env = crate::lock(&crate::ENV_LOCK);
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: every test that sets ANVIL_HOME holds ENV_LOCK.
        unsafe { std::env::set_var("ANVIL_HOME", dir.path()) };
        fs::create_dir_all(dir.path().join("run")).unwrap();
        let me = std::process::id();
        let pids = |key: &str| dir.path().join("run").join(format!("app-{key}.pids"));
        fs::write(pids("shop--x@vite"), format!("{me}\n{me} vite\n")).unwrap();
        assert!(running_anywhere("shop--x"));
        assert!(!running_anywhere("shop"));
        fs::write(pids("shop--x@vite"), "4194302\n4194302 vite\n").unwrap();
        assert!(!running_anywhere("shop--x"));
    }

    use super::*;

    #[test]
    fn vite_hot_goes_only_when_its_server_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let hot = dir.path().join("public/hot");
        fs::create_dir_all(hot.parent().unwrap()).unwrap();
        // A server that answers keeps it.
        let live = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = live.local_addr().unwrap().port();
        fs::write(&hot, format!("http://localhost:{port}")).unwrap();
        clear_vite_hot(dir.path());
        assert!(hot.exists());
        // Gone: removed. Port 1 (tcpmux) has no listener, and no parallel test takes it
        // the way one could take `port` once it is free.
        drop(live);
        fs::write(&hot, "http://[::1]:1").unwrap();
        clear_vite_hot(dir.path());
        assert!(!hot.exists());
        // Not this machine's: left alone.
        fs::write(&hot, "http://vite.example:5173").unwrap();
        clear_vite_hot(dir.path());
        assert!(hot.exists());
    }

    /// Every Start, process and script of an app, in the CLI and the app, makes a
    /// worktree's own database first (`worktrees::prepare_site`, outside the Apps lock).
    #[test]
    fn every_start_path_prepares_the_worktree_database_first() {
        let sources = [
            ("src/main.rs", include_str!("main.rs")),
            ("app/src/main.rs", include_str!("../app/src/main.rs")),
        ];
        let mut calls = 0;
        for (file, text) in sources {
            let lines: Vec<&str> = text.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                let is_call = [".start(", ".start_process(", ".run_once("]
                    .iter()
                    .any(|c| line.contains(c))
                    && (line.contains("apps") || lines[i.saturating_sub(1)].contains("app.apps"));
                if !is_call {
                    continue;
                }
                calls += 1;
                let before = lines[i.saturating_sub(3)..=i].join("\n");
                assert!(
                    before.contains("prepare"),
                    "{file}:{}: starts without prepare first: {line}",
                    i + 1
                );
            }
        }
        // start_app, command_run, package_run, start_process (process_run's and
        // process_settings' too), CLI start.
        assert_eq!(calls, 5, "a start path was added or the scan lost one");
    }

    #[test]
    fn node_is_the_project_file_then_nvmrc_then_the_newest() {
        let dir = std::env::temp_dir().join(format!("anvil-node-pick-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let pick = || runtime_version_in("node", &dir, vec!["24".into(), "22".into(), "20".into()]);
        assert_eq!(pick().as_deref(), Some("24"));
        fs::write(dir.join(".nvmrc"), "v20.11.0\n").unwrap();
        assert_eq!(pick().as_deref(), Some("20"));
        fs::write(dir.join(".anvil.toml"), "node = \"22\"\n").unwrap();
        assert_eq!(pick().as_deref(), Some("22"));
        // Not installed: what the folder says otherwise.
        fs::write(dir.join(".anvil.toml"), "node = \"18\"\n").unwrap();
        assert_eq!(pick().as_deref(), Some("20"));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A folder with `files`, a new one each call (tests run in parallel).
    fn project(files: &[(&str, &str)]) -> PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "anvil-detect-{}-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            files.first().map_or("empty", |f| f.0).replace('/', "_")
        ));
        let _ = fs::remove_dir_all(&dir);
        for (f, body) in files {
            let p = dir.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        }
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_project_is_not_a_folder_of_them() {
        let sites = tempfile::tempdir().unwrap();
        let d = sites.path();
        assert_eq!(project_kind(d), None);
        fs::write(d.join("index.html"), "").unwrap();
        assert_eq!(project_kind(d), Some("static"));
        fs::create_dir_all(d.join("shop")).unwrap();
        fs::write(d.join("shop/artisan"), "").unwrap();
        assert_eq!(
            project_kind(d),
            None,
            "the old ~/Sites: a page beside its sites"
        );
        fs::write(d.join("composer.json"), "{}").unwrap();
        assert_eq!(project_kind(d), Some("php"));
        let bare = tempfile::tempdir().unwrap();
        fs::create_dir_all(bare.path().join(".git")).unwrap();
        assert_eq!(project_kind(bare.path()), Some("folder"));
    }

    #[test]
    fn detects_kinds() {
        let cases: [(&[(&str, &str)], &str); 35] = [
            (
                &[("artisan", ""), ("package.json", "{\"vite\":1}")],
                "laravel",
            ),
            (
                &[("artisan", ""), ("composer.json", "{\"statamic/cms\":1}")],
                "statamic",
            ),
            (
                &[
                    ("bin/console", ""),
                    ("composer.json", "{\"symfony/framework-bundle\":1}"),
                ],
                "symfony",
            ),
            (&[("public/index.php", "")], "php"),
            (
                &[
                    ("index.php", ""),
                    ("wp-load.php", ""),
                    ("wp-includes/version.php", ""),
                ],
                "wordpress",
            ),
            // A wp-config.php alone (a backup of one, say) isn't WordPress.
            (&[("index.php", ""), ("wp-config.php", "")], "php"),
            (
                &[
                    (
                        "composer.json",
                        "{\"require\":{\"roots/wordpress\":\"^6\"}}",
                    ),
                    ("web/wp-config.php", ""),
                ],
                "wordpress",
            ),
            (&[("Cargo.toml", "")], "rust"),
            (&[("go.mod", "")], "go"),
            (
                &[(
                    "Cargo.toml",
                    "[dependencies]\nlaravel-rust = { version = \"0.2\", features = [\"redis\"] }\n",
                )],
                "laravel-rust",
            ),
            (
                &[(
                    "Cargo.toml",
                    "[dependencies.laravel-rust]\nversion = \"0.2\"\n",
                )],
                "laravel-rust",
            ),
            // The framework's own repositories are no Laravel apps.
            (
                &[("Cargo.toml", "[package]\nname = \"laravel-rust\"\n")],
                "rust",
            ),
            (
                &[(
                    "go.mod",
                    "module app\n\ngo 1.27\n\nrequire go.laravel.com v0.2.0\n",
                )],
                "laravel-go",
            ),
            (&[("go.mod", "module go.laravel.com\n\ngo 1.27\n")], "go"),
            (&[("Api.csproj", "")], "dotnet"),
            (
                &[("package.json", "{\"dependencies\":{\"next\":\"15\"}}")],
                "next",
            ),
            (
                &[("package.json", "{\"scripts\":{\"start\":\"node .\"}}")],
                "node",
            ),
            // Vite+ (`vp dev`) is Vite, so it is given --port.
            (
                &[(
                    "package.json",
                    "{\"devDependencies\":{\"vite-plus\":\"1\"}}",
                )],
                "vite",
            ),
            (&[("index.html", "")], "static"),
            (&[("docker-compose.yml", ""), ("README.md", "")], "compose"),
            (&[("docker-compose.yml", ""), ("index.html", "")], "static"),
            (
                &[("docker-compose.yml", ""), ("public/index.html", "")],
                "static",
            ),
            (&[("docker-compose.yml", ""), ("index.php", "")], "php"),
            (
                &[
                    ("artisan", ""),
                    ("composer.json", "{}"),
                    ("docker-compose.yml", ""),
                ],
                "laravel",
            ),
            // Django with a frontend is still Django.
            (
                &[
                    ("manage.py", "from django.core.management import x"),
                    ("package.json", "{\"vite\":1}"),
                ],
                "django",
            ),
            (&[("requirements.txt", "FastAPI==0.115\n")], "fastapi"),
            (&[("pyproject.toml", "dependencies = [\"flask\"]")], "flask"),
            (&[("manage.py", "print(1)")], "folder"),
            (
                &[("docker-compose.yml", ""), ("dekit.yaml", "tasks: {}")],
                "folder",
            ),
            (
                &[("compose.yaml", ""), ("mprocs.yaml", "procs: {}")],
                "folder",
            ),
            // Nothing to serve: a project folder, not a site.
            (&[("README.md", ""), ("Cargo.lock", "")], "folder"),
            (&[("about.htm", "")], "static"),
            (&[("public/landing.html", "")], "static"),
            // Next.js with an API that uses Flask stays Next.js; with an entry file it's Flask.
            (
                &[
                    ("package.json", "{\"next\":1}"),
                    ("requirements.txt", "flask"),
                ],
                "next",
            ),
            (
                &[
                    ("package.json", "{}"),
                    ("requirements.txt", "flask"),
                    ("app.py", ""),
                ],
                "flask",
            ),
        ];
        for (files, want) in cases {
            let dir = project(files);
            assert_eq!(detect(&dir), want, "{files:?}");
            fs::remove_dir_all(dir).unwrap();
        }
        // Python runs through uv with the project's dependencies, or just its framework.
        let dir = project(&[("requirements.txt", "fastapi"), ("app/main.py", "")]);
        let cmd = default_command("fastapi", &dir).unwrap();
        assert!(
            cmd.starts_with("uv run --no-project --with-requirements requirements.txt "),
            "{cmd}"
        );
        assert!(
            cmd.contains("uvicorn app.main:app --host 127.0.0.1 --port $PORT"),
            "{cmd}"
        );
        fs::remove_dir_all(dir).unwrap();
        // A tool-only pyproject.toml isn't a uv project: requirements.txt still counts.
        let dir = project(&[
            ("pyproject.toml", "[tool.ruff]\n"),
            ("requirements.txt", "flask"),
        ]);
        assert!(
            default_command("flask", &dir)
                .unwrap()
                .contains("--with-requirements")
        );
        fs::remove_dir_all(dir).unwrap();
        let cmd = default_command("django", Path::new("/nonexistent")).unwrap();
        assert!(
            cmd.starts_with(
                "uv run --no-project --with django python manage.py runserver 127.0.0.1:$PORT"
            ),
            "{cmd}"
        );
        assert!(
            default_command("vite", Path::new("/"))
                .unwrap()
                .contains("--port $PORT")
        );
        assert!(default_command("laravel", Path::new("/")).is_none());
        // Laravel Rust and Go: `laravel dev`'s server, else the plain build-and-run.
        let lr = tempfile::tempdir().unwrap();
        assert_eq!(
            default_command("laravel-rust", lr.path()).as_deref(),
            Some("cargo run")
        );
        assert_eq!(
            default_command("laravel-go", lr.path()).as_deref(),
            Some("go run .")
        );
        fs::write(
            lr.path().join("package.json"),
            r#"{"scripts":{"dev":"concurrently --kill-others --names server,queue,vite \"npm run dev:server\" \"npm run dev:queue\" \"npm run dev:vite\"","dev:server":"nodemon --exec \"cargo run\""}}"#,
        )
        .unwrap();
        assert_eq!(
            default_command("laravel-rust", lr.path()).as_deref(),
            Some("npm run dev:server")
        );
        assert!(
            default_command("next", Path::new("/"))
                .unwrap()
                .ends_with("npm run dev -- --hostname 127.0.0.1")
        );
    }

    #[test]
    fn package_scripts_install_node_modules_first() {
        for cmd in [
            "npm run dev",
            "pnpm dev",
            "yarn",
            "bun run build",
            "npx vite",
            "cd web && npm start",
            "php artisan serve & npm run dev",
        ] {
            assert!(runs_package_script(cmd), "{cmd}");
        }
        for cmd in [
            "php artisan queue:work",
            "npm install",
            "pnpm install",
            "cargo run",
            "echo npm",
        ] {
            assert!(!runs_package_script(cmd), "{cmd}");
        }
        let dir = project(&[("package.json", "{}")]);
        assert_eq!(js_manager(&dir), "npm");
        let cmd = with_js_install(&dir, "npm run dev", false, &dir);
        assert!(
            cmd.contains("'[ -d node_modules ] || npm install'"),
            "{cmd}"
        );
        assert!(cmd.ends_with(" && npm run dev"), "{cmd}");
        assert_eq!(with_js_install(&dir, "cargo run", false, &dir), "cargo run");
        for (lock, manager) in [
            ("pnpm-lock.yaml", "pnpm"),
            ("yarn.lock", "yarn"),
            ("bun.lockb", "bun"),
            ("bun.lock", "bun"),
        ] {
            fs::write(dir.join(lock), "").unwrap();
            assert_eq!(js_manager(&dir), manager);
            assert!(
                with_js_install(&dir, "npx vite", false, &dir)
                    .contains(&js_install(manager, false))
            );
            fs::remove_file(dir.join(lock)).unwrap();
        }
        // Without a package.json there is nothing to install.
        fs::remove_file(dir.join("package.json")).unwrap();
        assert_eq!(
            with_js_install(&dir, "npm run dev", false, &dir),
            "npm run dev"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn rows_starting_together_install_node_modules_once() {
        let dir = project(&[("package.json", "{}")]);
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        // An npm whose install is slow and counted; its `run` checks node_modules is whole.
        fs::write(
            bin.join("npm"),
            "#!/bin/sh\nif [ \"$1\" = install ]; then echo x >> installs; mkdir node_modules; sleep 0.5; touch node_modules/done; else [ -e node_modules/done ]; fi\n",
        )
        .unwrap();
        crate::platform::set_mode(&bin.join("npm"), 0o755).unwrap();
        let path = format!("{}:{}", bin.display(), crate::env_path());
        // The later two start while the first is installing, node_modules half made.
        let rows: Vec<_> = (0..3)
            .map(|i| {
                std::thread::sleep(Duration::from_millis(if i == 0 { 0 } else { 150 }));
                std::process::Command::new("sh")
                    .args(["-c", &with_js_install(&dir, "npm run dev", false, &dir)])
                    .current_dir(&dir)
                    .env("PATH", &path)
                    .spawn()
                    .unwrap()
            })
            .collect();
        for mut r in rows {
            assert!(
                r.wait().unwrap().success(),
                "each row found node_modules whole"
            );
        }
        assert_eq!(fs::read_to_string(dir.join("installs")).unwrap(), "x\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pnpm_installs_and_shared_dependencies() {
        let plain = "pnpm install --config.strict-dep-builds=false";
        assert_eq!(js_install("pnpm", false), plain);
        assert_eq!(
            js_install("pnpm", true),
            format!("{plain} --config.virtual-store-type=global")
        );
        // No Corepack for pnpm any more; the others don't share.
        assert!(!js_install("pnpm", true).contains("corepack"));
        assert!(js_install("yarn", true).contains("corepack yarn"));
        assert_eq!(js_install("npm", true), "npm install");
        assert_eq!(js_install("bun", true), "bun install");
        // On for a worktree, off for an app, the user's choice over both; never Next.js.
        assert!(shared_deps("vite", None, true));
        assert!(!shared_deps("vite", None, false));
        assert!(shared_deps("vite", Some(true), false));
        assert!(!shared_deps("vite", Some(false), true));
        assert!(!shared_deps("next", None, true));
        assert!(!shared_deps("next", Some(true), false));
        let mut site = site_at(Path::new("/tmp/x"));
        assert_eq!(shared_env(&site), None);
        site.shared_deps = Some(true);
        assert_eq!(
            shared_env(&site),
            Some((SHARED_VAR.into(), "global".into()))
        );
    }

    #[test]
    fn next_origin_covers_the_double_dash_rows() {
        // `**.test` is what allowedDevOrigins gets; Next's glob `**` spans labels.
        let dir = project(&[("next.config.mjs", "export default {\n};\n")]);
        allow_next_origin(&dir, "test").unwrap();
        assert!(next_allows(&dir, "test"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn next_config_gets_the_tld() {
        // create-next-app's TypeScript config.
        let dir = project(&[(
            "next.config.ts",
            "import type { NextConfig } from \"next\";\n\nconst nextConfig: NextConfig = {\n  /* config options here */\n};\n\nexport default nextConfig;\n",
        )]);
        assert!(!next_allows(&dir, "test"));
        assert!(next_allows(&dir, "localhost"));
        allow_next_origin(&dir, "test").unwrap();
        let text = fs::read_to_string(dir.join("next.config.ts")).unwrap();
        assert!(
            text.contains("= {\n  allowedDevOrigins: ['**.test'],\n  /* config"),
            "{text}"
        );
        assert!(next_allows(&dir, "test"));
        assert!(!next_allows(&dir, "anvil"));
        // Already set: Anvil doesn't merge into the user's list.
        assert!(allow_next_origin(&dir, "anvil").is_err());
        fs::remove_dir_all(dir).unwrap();

        // No config yet: one is written.
        let dir = project(&[("next-env.d.ts", "")]);
        allow_next_origin(&dir, "test").unwrap();
        assert!(next_allows(&dir, "test"));
        fs::remove_dir_all(dir).unwrap();

        // A config built by a function isn't edited.
        let dir = project(&[(
            "next.config.mjs",
            "export default withMDX({\n  reactStrictMode: true,\n});\n",
        )]);
        assert!(allow_next_origin(&dir, "test").is_err());
        assert!(
            !fs::read_to_string(dir.join("next.config.mjs"))
                .unwrap()
                .contains("allowed")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    fn site_at(dir: &Path) -> Site {
        Site {
            name: "shop".into(),
            host: String::new(),
            secure: false,
            path: dir.into(),
            root: dir.into(),
            root_custom: None,
            root_detected: ".".into(),
            php: None,
            php_pinned: false,
            ext: vec![],
            own_master: false,
            octane_ports: None,
            ini: Default::default(),
            linked: false,
            parked_in: None,
            modified: 0,
            kind: "node".into(),
            kind_detected: "node".into(),
            command: None,
            command_custom: false,
            port: None,
            autostart: false,
            runtime_version: None,
            runtime_pinned: false,
            browser: false,
            dumps: false,
            can_dump: false,
            packages_pinned: None,
            shared_deps: None,
            rebuild: false,
            worktree_of: None,
            branch: None,
            aliases: vec![],
        }
    }

    fn proc(name: &str, command: &str) -> crate::processes::Process {
        crate::processes::Process {
            id: crate::processes::process_id(name),
            name: name.into(),
            command: command.into(),
            source: ".anvil.toml",
            server: false,
            port: None,
            ..Default::default()
        }
    }

    #[test]
    fn remembers_processes_that_exit_on_their_own() {
        let dir = project(&[("crash/x", "")]);
        let mut apps = Apps::in_home(dir.join("home"));
        let site = site_at(&dir);
        let (boom, idle) = (proc("boom", "sh -c 'exit 3'"), proc("docs:dev", "sleep 30"));
        apps.start_process(&site, &idle, &crate::Config::default())
            .unwrap();
        apps.start_process(&site, &boom, &crate::Config::default())
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));

        let crashed = apps.crashed();
        assert_eq!(crashed.len(), 1);
        assert_eq!(crashed[0].0, "shop@boom");
        assert_eq!(crashed[0].1.code, Some(3));
        // The id, not the display name, makes the key and the log file.
        let list = apps.list();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].0.as_str(), list[0].2), ("shop@docs-dev", true));
        assert_eq!(Some(list[0].1), apps.pid("shop@docs-dev"));
        assert!(dir.join("home/log/app-shop@docs-dev.log").exists());

        // Starting it again clears the record; crashing again leaves exactly one.
        apps.start_process(&site, &boom, &crate::Config::default())
            .unwrap();
        assert!(!apps.exits.contains_key("shop@boom"));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(apps.crashed().len(), 1);

        // A stop is not a crash.
        apps.stop("shop@docs-dev");
        apps.stop("shop@boom");
        assert!(apps.crashed().is_empty());
        assert!(apps.list().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lists_every_process_of_a_site_detected_or_not() {
        let dir = project(&[("keys/x", "")]);
        let mut apps = Apps::in_home(dir.join("home"));
        let site = site_at(&dir);
        // Neither id is detected in `dir` (no package.json, no .anvil.toml).
        apps.start_process(&site, &proc("gone", "sleep 30"), &crate::Config::default())
            .unwrap();
        apps.start_process(&site, &proc("boom", "exit 2"), &crate::Config::default())
            .unwrap();
        let mut other = site_at(&dir);
        other.name = "shopping".into();
        apps.start_process(&other, &proc("w", "sleep 30"), &crate::Config::default())
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(apps.process_keys("shop"), ["shop@boom", "shop@gone"]);
        for k in apps.process_keys("shop") {
            apps.stop(&k);
        }
        assert!(apps.process_keys("shop").is_empty());
        assert!(apps.crashed().is_empty());
        assert_eq!(apps.process_keys("shopping"), ["shopping@w"]);
        apps.stop("shopping@w");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn started_is_set_on_spawn_and_cleared_on_stop() {
        let dir = project(&[("keys/x", "")]);
        let mut apps = Apps::in_home(dir.join("home"));
        let site = site_at(&dir);
        apps.start_process(&site, &proc("idle", "sleep 5"), &crate::Config::default())
            .unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let t = apps.started("shop@idle").unwrap();
        assert!(now - 2 <= t && t <= now);
        apps.stop("shop@idle");
        assert_eq!(apps.started("shop@idle"), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_start_begins_with_an_empty_colored_log() {
        let dir = project(&[("fresh/x", "")]);
        let mut apps = Apps::in_home(dir.join("home"));
        let site = site_at(&dir);
        let p = proc(
            "env",
            "echo \"$FORCE_COLOR $COLORTERM $TERM $CLICOLOR_FORCE\"; echo run",
        );
        let log = dir.join("home/log/app-shop@env.log");
        let wait_for = |want: &str| {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !fs::read_to_string(&log).unwrap_or_default().contains(want) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "no {want:?} in the log"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        apps.start_process(&site, &p, &crate::Config::default())
            .unwrap();
        wait_for("run");
        apps.stop("shop@env");
        apps.start_process(&site, &p, &crate::Config::default())
            .unwrap();
        wait_for("run");
        std::thread::sleep(Duration::from_millis(100));
        // Only the second run's output, with the color variables set.
        assert_eq!(
            fs::read_to_string(&log).unwrap(),
            "1 truecolor xterm-256color 1\nrun\n"
        );
        apps.stop("shop@env");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_new_anvil_empties_only_logs_of_what_no_longer_runs() {
        let dir = project(&[("stale/x", "")]);
        let home = dir.join("home");
        fs::create_dir_all(home.join("log")).unwrap();
        fs::create_dir_all(home.join("run")).unwrap();
        for key in ["shop", "shop@queue", "shop@vite", "shop#build"] {
            fs::write(log_in(&home, key), "old run\n").unwrap();
        }
        // vite still runs (this test process stands in for it); queue's pid file is stale.
        let me = std::process::id();
        fs::write(pid_in(&home, "shop@vite"), format!("{me}\n{me}")).unwrap();
        fs::write(pid_in(&home, "shop@queue"), "999999\n999999").unwrap();
        clear_stale_in(&home);
        let text = |key| fs::read_to_string(log_in(&home, key)).unwrap();
        assert_eq!(text("shop"), "");
        assert_eq!(text("shop@queue"), "");
        assert_eq!(text("shop@vite"), "old run\n");
        assert_eq!(text("shop#build"), "old run\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn startup_kills_only_the_orphans_anvil_started() {
        let dir = project(&[("orphans/x", "")]);
        let home = dir.join("home");
        fs::create_dir_all(home.join("run")).unwrap();
        // An owner that is gone: a child that already ended.
        let mut gone = crate::platform::command("true").spawn().unwrap();
        gone.wait().unwrap();
        let sleep = || {
            crate::platform::command("sleep")
                .arg("30")
                .own_group()
                .spawn()
                .unwrap()
        };
        let (mut orphan, mut stranger, mut tunnel) = (sleep(), sleep(), sleep());
        let at = crate::started(orphan.id()).unwrap();
        let file = |key, pid, at: &str| {
            fs::write(pid_in(&home, key), format!("{}\n{pid} {at}", gone.id())).unwrap()
        };
        file("shop", orphan.id(), &at);
        // Same pid file shape, but the pid now names a process started another time.
        file("shop@queue", stranger.id(), "Mon Jan  1 00:00:00 2001");
        // A shared app's cloudflared (`tunnel`).
        fs::write(
            home.join("run/tunnel-shop.pids"),
            format!(
                "{}\n{} {}",
                gone.id(),
                tunnel.id(),
                crate::started(tunnel.id()).unwrap()
            ),
        )
        .unwrap();
        orphans_in(&home);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while orphan.try_wait().unwrap().is_none() || tunnel.try_wait().unwrap().is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "the orphan still runs"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            stranger.try_wait().unwrap().is_none(),
            "a reused pid was killed"
        );
        assert!(!pid_in(&home, "shop").exists());
        let _ = stranger.kill();
        let _ = stranger.wait();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn startup_stops_whole_orphan_groups_before_dropping_their_pid_files() {
        use nix::sys::signal::{Signal, killpg};
        use nix::unistd::Pid;
        let dir = project(&[("groups/x", "")]);
        let home = dir.join("home");
        fs::create_dir_all(home.join("run")).unwrap();
        let mut gone = crate::platform::command("true").spawn().unwrap();
        gone.wait().unwrap();
        // A dev shell as `spawn` starts it: its own group, Anvil's tag as $0, a child in
        // its group. Reaped once it ends, as launchd reaps an orphan.
        let shell = |key: &str, script: &str| {
            let tag = format!("anvil:{}:{key}", home.display());
            let mut c = crate::platform::command("/bin/sh")
                .args(["-c", script, &tag])
                .own_group()
                .spawn()
                .unwrap();
            let pid = c.id();
            std::thread::spawn(move || c.wait());
            pid
        };
        let file = |key, pid: u32, at: &str| {
            fs::write(pid_in(&home, key), format!("{}\n{pid} {at}", gone.id())).unwrap()
        };
        // Its start time as `ps` wrote it for an Anvil started from a Turkish terminal; a
        // relaunch from Finder reads "Tue Oct 20 …" for the same process.
        let dev = shell("shop@dev", "sleep 60 & wait");
        let tr = crate::platform::command("ps")
            .args(["-p", &dev.to_string(), "-o", "lstart="])
            .env("LC_ALL", "tr_TR.UTF-8")
            .output()
            .unwrap();
        file("shop@dev", dev, String::from_utf8_lossy(&tr.stdout).trim());
        // Its leader ended; its child still holds the port.
        let start = shell("shop@start", "sleep 60 & sleep 0.3");
        file("shop@start", start, &crate::started(start).unwrap());
        while crate::alive(&start.to_string()) {
            std::thread::sleep(Duration::from_millis(20));
        }
        // Ignores SIGTERM: SIGKILL after GRACE.
        let queue = shell("shop@queue", "trap '' TERM; sleep 60 & wait");
        file("shop@queue", queue, &crate::started(queue).unwrap());
        std::thread::sleep(Duration::from_millis(100)); // the trap is set

        orphans_in(&home);
        std::thread::sleep(Duration::from_millis(100)); // SIGKILL lands
        let left: Vec<_> = [("dev", dev), ("start", start), ("queue", queue)]
            .into_iter()
            .filter(|(_, g)| killpg(Pid::from_raw(*g as i32), None).is_ok())
            .collect();
        for (_, g) in &left {
            let _ = killpg(Pid::from_raw(*g as i32), Signal::SIGKILL);
        }
        assert!(left.is_empty(), "still running: {left:?}");
        for key in ["shop@dev", "shop@start", "shop@queue"] {
            assert!(!pid_in(&home, key).exists(), "{key}'s pid file is left");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// A killed Anvil's dev shell whose pid file is gone (an older Anvil's sweep removed it
    /// without stopping anything): only its tag says whose it is. Adopted by launchd, which
    /// is what tells it from a live Anvil's child; Linux may reparent to a subreaper.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_tagged_orphan_without_a_pid_file_stops_before_its_key_starts_and_at_startup() {
        use nix::sys::signal::{Signal, killpg};
        use nix::unistd::Pid;
        let dir = project(&[("tagged/x", "")]);
        let home = dir.join("home");
        let tag = |h: &Path, key: &str| format!("anvil:{}:{key}", h.display());
        // Its own group, `sleep 60 & wait` as `spawn`'s shells wait, its parent gone.
        let orphan = |tag: &str| -> u32 {
            let o = crate::platform::command("/bin/sh")
                .args([
                    "-c",
                    "perl -e 'setpgrp(0,0); exec @ARGV' /bin/sh -c 'sleep 60 & wait' \"$1\" \
                     </dev/null >/dev/null 2>&1 & echo $!",
                    "sh",
                    tag,
                ])
                .output()
                .unwrap();
            let pid: u32 = String::from_utf8_lossy(&o.stdout).trim().parse().unwrap();
            let adopted = || {
                crate::platform::orphan_leaders()
                    .iter()
                    .any(|(p, c)| *p == pid && c.ends_with(tag))
            };
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !adopted() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(adopted(), "{pid} isn't an orphaned group leader");
            pid
        };
        let up = |g: u32| killpg(Pid::from_raw(g as i32), None).is_ok();
        let vite = orphan(&tag(&home, "shop@vite"));
        let queue = orphan(&tag(&home, "shop@queue"));
        let elsewhere = orphan(&tag(&dir.join("home-2"), "shop@vite"));
        // A live Anvil's (this test's) child with the same tag: not an orphan.
        let mut live = crate::platform::command("/bin/sh")
            .args(["-c", "sleep 60 & wait", &tag(&home, "shop@vite")])
            .own_group()
            .spawn()
            .unwrap();

        let mut apps = Apps::in_home(home.clone());
        apps.spawn("shop@vite", &dir, "true", vec![], false)
            .unwrap();
        let after_start = (up(vite), up(queue));
        orphans_in(&home);
        let after_sweep = up(queue);
        let (others, live_up) = (up(elsewhere), up(live.id()));
        for g in [vite, queue, elsewhere, live.id()] {
            let _ = killpg(Pid::from_raw(g as i32), Signal::SIGKILL);
        }
        let _ = live.wait();
        drop(apps);
        assert_eq!(
            after_start,
            (false, true),
            "start stops its own key's orphan only"
        );
        assert!(!after_sweep, "startup stops every orphan of this home");
        assert!(
            others && live_up,
            "another home's orphan and a live child are left alone"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn run_once_ends_without_a_crash() {
        let dir = project(&[("once/x", "")]);
        let mut apps = Apps::in_home(dir.join("home"));
        let site = site_at(&dir);
        // No package.json: npm fails (or is missing), which still must not count as a crash.
        let script = crate::processes::Script {
            name: "build:all".into(),
            id: "build-all".into(),
            text: String::new(),
            source: "package.json",
            run: "npm run build:all".into(),
        };
        apps.run_once(&site, &script, &crate::Config::default())
            .unwrap();
        assert!(apps.processes.contains("shop#build-all"));
        // The Processes window shows the script, not its id.
        assert_eq!(apps.once_name("shop#build-all"), Some("build:all"));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while apps.finished("shop#build-all").is_none() {
            assert!(std::time::Instant::now() < deadline, "npm never ended");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(apps.crashed().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    fn once(id: &str, run: &str) -> crate::processes::Script {
        crate::processes::Script {
            name: id.into(),
            id: id.into(),
            text: String::new(),
            source: "package.json",
            run: run.into(),
        }
    }

    /// A one-off run writes to a terminal of the pane's size (pnpm redraws), with no stdin
    /// and no controlling terminal (what asks fails instead of hanging), \n as \n.
    #[cfg(unix)]
    #[test]
    fn a_one_off_run_writes_to_a_terminal_without_stdin() {
        let dir = project(&[("tty/x", "")]);
        let mut apps = Apps::in_home(dir.join("home"));
        let site = site_at(&dir);
        apps.set_size(&site.name, 132, 40);
        let run = "test -t 1 && echo tty; test -t 2 && echo tty2 >&2; test -t 0 || echo nostdin; \
                   stty size <&1; (exec 3</dev/tty) 2>/dev/null || echo nocontrol; exit 3";
        apps.run_once(&site, &once("tty", run), &crate::Config::default())
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let exit = loop {
            if let Some(e) = apps.finished("shop#tty") {
                break e;
            }
            assert!(std::time::Instant::now() < deadline, "never ended");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(exit.code, Some(3));
        let want = "tty\ntty2\nnostdin\n40 132\nnocontrol\n";
        let log = || fs::read_to_string(log_in(&apps.home, "shop#tty")).unwrap();
        while log() != want && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(log(), want);
        // A long-running process keeps its pipes.
        apps.start_process(
            &site,
            &proc("p", "test -t 1 || echo pipe"),
            &crate::Config::default(),
        )
        .unwrap();
        while apps.running("shop@p") {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            fs::read_to_string(log_in(&apps.home, "shop@p")).unwrap(),
            "pipe\n"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    /// Its own session is its own group too: stopping it ends what it started.
    #[cfg(unix)]
    #[test]
    fn stopping_a_one_off_run_ends_its_whole_group() {
        let dir = project(&[("ttystop/x", "")]);
        let mut apps = Apps::in_home(dir.join("home"));
        let site = site_at(&dir);
        apps.run_once(
            &site,
            &once("slow", "sleep 60 & sleep 60 & wait"),
            &crate::Config::default(),
        )
        .unwrap();
        let pid = apps.pid("shop#slow").unwrap();
        let p = nix::unistd::Pid::from_raw(pid as i32);
        assert_eq!(nix::unistd::getsid(Some(p)).unwrap(), p);
        assert_eq!(nix::unistd::getpgid(Some(p)).unwrap(), p);
        // Its tag ($0) is there for a crashed Anvil's sweep.
        assert!(
            crate::platform::command_line(pid)
                .is_some_and(|c| c.trim_end().ends_with(":shop#slow")),
            "{:?}",
            crate::platform::command_line(pid)
        );
        std::thread::sleep(Duration::from_millis(100)); // the sleeps have started
        apps.stop("shop#slow");
        let up = crate::platform::group_alive(pid);
        if up {
            crate::platform::kill(pid, true);
        }
        assert!(!up, "the group outlived stop");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn processes_get_the_pane_size_or_a_default() {
        let dir = project(&[("size/x", "")]);
        let mut apps = Apps::in_home(dir.join("home"));
        let site = site_at(&dir);
        let size = |apps: &mut Apps, id: &str| {
            apps.start_process(
                &site,
                &proc(id, "echo $COLUMNS $LINES"),
                &crate::Config::default(),
            )
            .unwrap();
            let key = crate::processes::key(&site.name, id);
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while apps.running(&key) {
                assert!(std::time::Instant::now() < deadline, "echo never ended");
                std::thread::sleep(Duration::from_millis(20));
            }
            fs::read_to_string(log_in(&apps.home, &key)).unwrap()
        };
        // Autostart: nothing said yet.
        assert_eq!(size(&mut apps, "a"), "100 30\n");
        apps.set_size(&site.name, 132, 40);
        assert_eq!(size(&mut apps, "b"), "132 40\n");
        // Another app keeps the default; nonsense is kept in bounds.
        apps.set_size("other", 3, 0);
        assert_eq!(apps.sizes["other"], (20, 5));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn each_test_project_has_its_own_folder() {
        // Two tests asking for the same files run in parallel: one's clean-up mustn't race the other.
        assert_ne!(project(&[("x/y", "")]), project(&[("x/y", "")]));
    }

    #[test]
    fn processes_of_a_vanished_site_are_stopped() {
        let dir = project(&[("x/y", "")]);
        let mut apps = Apps::in_home(dir.join("home"));
        let (mut gone, mut kept) = (site_at(&dir), site_at(&dir));
        gone.name = "shop--x".into();
        kept.name = "shop".into();
        let cfg = crate::Config::default();
        for s in [&gone, &kept] {
            apps.start_process(s, &proc("w", "sleep 30"), &cfg).unwrap();
        }
        apps.start_process(&gone, &proc("boom", "exit 2"), &cfg)
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let stopping = apps.take_vanished(std::slice::from_ref(&kept));
        assert_eq!(stopping.len(), 2); // running, and crashed but not yet polled
        crate::stop_all(stopping, GRACE);
        assert!(apps.process_keys("shop--x").is_empty());
        assert_eq!(apps.process_keys("shop"), ["shop@w"]);
        apps.stop("shop@w");
    }

    #[test]
    fn a_running_child_whose_folder_is_gone_is_reported() {
        let dir = project(&[("x/y", "")]);
        let (a, b) = (dir.join("a"), dir.join("b"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let mut apps = Apps::in_home(dir.join("home"));
        let cfg = crate::Config::default();
        for (name, d) in [("shop--a", &a), ("shop--b", &b)] {
            let mut s = site_at(&dir);
            (s.name, s.path) = (name.into(), d.clone());
            apps.start_process(&s, &proc("w", "sleep 30"), &cfg)
                .unwrap();
        }
        assert!(gone_dirs(&apps.running_dirs()).is_empty());
        fs::remove_dir_all(&a).unwrap();
        assert_eq!(gone_dirs(&apps.running_dirs()), ["shop--a@w"]);
        crate::stop_all(apps.take_all(), GRACE);
        assert!(apps.running_dirs().is_empty());
    }
}
