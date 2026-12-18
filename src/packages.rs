//! What an app depends on: the packages its manifests ask for and the versions
//! its lock files pin, for Composer, Node, Cargo, Go and .NET projects.

use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

#[derive(Serialize, Clone, Default, Debug)]
pub struct Packages {
    /// Frameworks and notable tools with their locked versions, e.g. ("Laravel", "12.1.0").
    pub highlights: Vec<(String, String)>,
    /// The Packages tab's default badges as (key, label): the frameworks above by package
    /// name, then the platform facts by their label, e.g. ("laravel/framework", "Laravel").
    pub defaults: Vec<(String, String)>,
    pub ecosystems: Vec<Ecosystem>,
    /// The Install and Update the tab offers (`runs`) as (id, command).
    pub commands: Vec<(String, String)>,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Ecosystem {
    /// composer, npm, cargo, go or nuget; also picks the registry.
    pub id: &'static str,
    pub label: &'static str,
    /// The package manager and its version when known, e.g. "pnpm 9.15.0".
    pub manager: Option<String>,
    pub lock: Option<String>,
    /// Platform requirements, e.g. ("PHP", "^8.2") or ("Node", ">=20").
    pub facts: Vec<(String, String)>,
    /// Direct dependencies, dev ones included.
    pub packages: Vec<Package>,
    /// Every package in the lock file as (name, version).
    pub locked: Vec<(String, String)>,
    pub scripts: Vec<(String, String)>,
    /// Whether vendor/ (Composer) or node_modules (Node) is there; None for the others.
    pub installed: Option<bool>,
}

#[derive(Serialize, Clone, Default, Debug, PartialEq)]
pub struct Package {
    pub name: String,
    pub constraint: String,
    pub version: Option<String>,
    pub dev: bool,
    /// Release date from the lock file (Composer only).
    pub released: Option<String>,
}

const FILES: &[&str] = &[
    "composer.json",
    "composer.lock",
    "package.json",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "Cargo.toml",
    "Cargo.lock",
    "go.mod",
];

const FRAMEWORKS: &[(&str, &str)] = &[
    ("laravel/framework", "Laravel"),
    ("symfony/framework-bundle", "Symfony"),
    ("statamic/cms", "Statamic"),
    ("livewire/livewire", "Livewire"),
    ("filament/filament", "Filament"),
    ("inertiajs/inertia-laravel", "Inertia"),
    ("next", "Next.js"),
    ("nuxt", "Nuxt"),
    ("@sveltejs/kit", "SvelteKit"),
    ("astro", "Astro"),
    ("react", "React"),
    ("vue", "Vue"),
    ("svelte", "Svelte"),
    ("@inertiajs/react", "Inertia"),
    ("@inertiajs/vue3", "Inertia"),
    ("@inertiajs/svelte", "Inertia"),
    ("tailwindcss", "Tailwind"),
    ("vite", "Vite"),
    ("electron", "Electron"),
    ("tauri", "Tauri"),
    ("axum", "Axum"),
    ("actix-web", "Actix Web"),
    ("github.com/gin-gonic/gin", "Gin"),
    ("github.com/gofiber/fiber/v2", "Fiber"),
    ("github.com/labstack/echo/v4", "Echo"),
];

/// Everything found in `dir`. Ecosystems without a manifest are left out.
pub fn read(dir: &Path) -> Packages {
    let ecosystems: Vec<Ecosystem> = [composer(dir), node(dir), cargo(dir), go(dir), dotnet(dir)]
        .into_iter()
        .flatten()
        .collect();
    let mut highlights: Vec<(String, String)> = Vec::new();
    let mut defaults: Vec<(String, String)> = Vec::new();
    for (name, label) in FRAMEWORKS {
        if highlights.iter().any(|(l, _)| l == label) {
            continue;
        }
        let found = ecosystems
            .iter()
            .flat_map(|e| &e.packages)
            .find(|p| p.name == *name);
        if let Some(p) = found {
            let v = p.version.clone().unwrap_or_else(|| p.constraint.clone());
            highlights.push((label.to_string(), v));
            defaults.push((name.to_string(), label.to_string()));
        }
    }
    for (label, _) in ecosystems.iter().flat_map(|e| &e.facts) {
        defaults.push((label.clone(), label.clone()));
    }
    Packages {
        highlights,
        defaults,
        ecosystems,
        commands: runs(dir).into_iter().map(|s| (s.id, s.name)).collect(),
    }
}

/// Modification times of the files `read` looks at, to tell when it must look again.
type Stamp = Vec<Option<SystemTime>>;

static CACHE: Mutex<BTreeMap<PathBuf, (Stamp, Packages)>> = Mutex::new(BTreeMap::new());

/// `read`, kept until a manifest or lock file in `dir` changes.
pub fn cached(dir: &Path) -> Packages {
    let mut files: Vec<PathBuf> = FILES.iter().map(|f| dir.join(f)).collect();
    files.extend(csprojs(dir));
    // An Install makes these appear, so the installed flags follow.
    files.extend([dir.join("vendor/autoload.php"), dir.join("node_modules")]);
    let stamp: Vec<_> = files
        .iter()
        .map(|f| fs::metadata(f).and_then(|m| m.modified()).ok())
        .collect();
    if let Some((s, p)) = crate::lock(&CACHE).get(dir)
        && *s == stamp
    {
        return p.clone();
    }
    let p = read(dir);
    crate::lock(&CACHE).insert(dir.to_path_buf(), (stamp, p.clone()));
    p
}

fn json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn str_map(v: &Value) -> Vec<(String, String)> {
    v.as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/* ---------- Composer ---------- */

fn composer(dir: &Path) -> Option<Ecosystem> {
    let manifest = json(&dir.join("composer.json"))?;
    let mut e = Ecosystem {
        id: "composer",
        label: "Composer",
        installed: Some(dir.join("vendor/autoload.php").is_file()),
        ..Default::default()
    };
    let mut locked = HashMap::new();
    if let Some(lock) = json(&dir.join("composer.lock")) {
        e.lock = Some("composer.lock".into());
        for p in ["packages", "packages-dev"]
            .iter()
            .filter_map(|k| lock[k].as_array())
            .flatten()
        {
            let name = p["name"].as_str().unwrap_or_default().to_string();
            let version = p["version"].as_str().unwrap_or_default();
            let version = version.strip_prefix('v').unwrap_or(version).to_string();
            let time = p["time"].as_str().map(|t| t.chars().take(10).collect());
            e.locked.push((name.clone(), version.clone()));
            locked.insert(name, (version, time));
        }
    }
    for (key, dev) in [("require", false), ("require-dev", true)] {
        for (name, constraint) in str_map(&manifest[key]) {
            if name == "php" {
                e.facts.push(("PHP".into(), constraint));
                continue;
            }
            // Platform packages: extensions, libraries and Composer itself.
            if name.starts_with("ext-")
                || name.starts_with("lib-")
                || name.starts_with("composer-")
                || name.starts_with("php-")
            {
                continue;
            }
            let (version, released) = locked.get(&name).cloned().unzip();
            e.packages.push(Package {
                name,
                constraint,
                version,
                dev,
                released: released.flatten(),
            });
        }
    }
    if let Some(scripts) = manifest["scripts"].as_object() {
        for (name, cmd) in scripts {
            let cmd = match cmd {
                Value::Array(a) => a
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" && "),
                v => v.as_str().unwrap_or_default().to_string(),
            };
            e.scripts.push((name.clone(), cmd));
        }
    }
    Some(e)
}

/* ---------- Node ---------- */

/// What a lock file pins: versions by name (or by "name@range" for yarn) and
/// every package in it.
#[derive(Default, Debug)]
struct Lock {
    versions: HashMap<String, String>,
    all: Vec<(String, String)>,
}

fn node(dir: &Path) -> Option<Ecosystem> {
    let manifest = json(&dir.join("package.json"))?;
    let mut e = Ecosystem {
        id: "npm",
        label: "Node",
        installed: Some(dir.join("node_modules").is_dir()),
        ..Default::default()
    };
    // The newest lock wins when a project has more than one.
    let lock = [
        "pnpm-lock.yaml",
        "package-lock.json",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
    ]
    .into_iter()
    .filter_map(|f| Some((fs::metadata(dir.join(f)).ok()?.modified().ok()?, f)))
    .max()
    .map(|(_, f)| f);
    let parsed = match lock {
        Some(f @ "pnpm-lock.yaml") => fs::read_to_string(dir.join(f)).ok().map(|t| pnpm_lock(&t)),
        Some(f @ "yarn.lock") => fs::read_to_string(dir.join(f)).ok().map(|t| yarn_lock(&t)),
        Some(f @ "package-lock.json") => json(&dir.join(f)).map(|v| npm_lock(&v)),
        _ => None,
    }
    .unwrap_or_default();
    e.lock = lock.map(String::from);
    e.manager = match manifest["packageManager"].as_str() {
        // "pnpm@9.15.0+sha512.abc" -> "pnpm 9.15.0"
        Some(pm) => Some(pm.split('+').next().unwrap_or(pm).replacen('@', " ", 1)),
        None => lock.map(|f| {
            match f {
                "pnpm-lock.yaml" => "pnpm",
                "yarn.lock" => "yarn",
                "package-lock.json" => "npm",
                _ => "bun",
            }
            .to_string()
        }),
    };
    for (name, v) in str_map(&manifest["engines"]) {
        let label = if name == "node" { "Node".into() } else { name };
        e.facts.push((label, v));
    }
    for (key, dev) in [("dependencies", false), ("devDependencies", true)] {
        for (name, constraint) in str_map(&manifest[key]) {
            if ["workspace:", "link:", "file:"]
                .iter()
                .any(|p| constraint.starts_with(p))
            {
                continue;
            }
            let version = parsed
                .versions
                .get(&name)
                .or_else(|| parsed.versions.get(&format!("{name}@{constraint}")))
                .cloned();
            e.packages.push(Package {
                name,
                constraint,
                version,
                dev,
                released: None,
            });
        }
    }
    e.locked = parsed.all;
    e.scripts = str_map(&manifest["scripts"]);
    Some(e)
}

/// package-lock.json: v2 and v3 list every install path under `packages`,
/// v1 only has the nested `dependencies` tree (its top level is enough here).
fn npm_lock(v: &Value) -> Lock {
    let mut lock = Lock::default();
    if let Some(pkgs) = v["packages"].as_object() {
        for (path, p) in pkgs {
            let Some(i) = path.rfind("node_modules/") else {
                continue;
            };
            let name = &path[i + 13..];
            let version = p["version"].as_str().unwrap_or_default().to_string();
            if path.len() == name.len() + 13 {
                lock.versions.insert(name.to_string(), version.clone());
            }
            lock.all.push((name.to_string(), version));
        }
    } else if let Some(deps) = v["dependencies"].as_object() {
        for (name, p) in deps {
            let version = p["version"].as_str().unwrap_or_default().to_string();
            lock.versions.insert(name.clone(), version.clone());
            lock.all.push((name.clone(), version));
        }
    }
    lock
}

fn unquote(s: &str) -> &str {
    s.trim().trim_matches(|c| c == '\'' || c == '"')
}

/// "1.2.3(react@19.0.0)" (v6+) or "1.2.3_react@19.0.0" (v5) -> "1.2.3".
fn pnpm_version(v: &str) -> String {
    let v = unquote(v);
    let v = v.split('(').next().unwrap_or(v);
    if v.contains(':') {
        return v.to_string(); // link:../x, file:x
    }
    let v = v.rsplit_once('@').map_or(v, |(_, v)| v); // npm aliases: name@1.2.3
    v.split('_').next().unwrap_or(v).to_string()
}

/// "'@scope/name@1.2.3(peer)'" (v9), "/name@1.2.3" (v6) or "/name/1.2.3_peer" (v5).
fn pnpm_key(key: &str) -> Option<(String, String)> {
    let k = unquote(key.trim_end_matches(':'));
    let k = k.strip_prefix('/').unwrap_or(k);
    let k = k.split('(').next().unwrap_or(k);
    let (name, version) = match k.rsplit_once('/') {
        Some((n, v)) if v.starts_with(|c: char| c.is_ascii_digit()) => (n, v),
        _ => {
            let i = k.rfind('@').filter(|&i| i > 0)?;
            (&k[..i], &k[i + 1..])
        }
    };
    Some((name.to_string(), pnpm_version(version)))
}

/// Just enough of pnpm-lock.yaml: the root project's versions and the
/// `packages` keys. Without `importers` (single-project v5 and v6 locks) the
/// dependency sections sit at the top level.
fn pnpm_lock(text: &str) -> Lock {
    // pnpm 10+ can put its own install in a first YAML document; the project is the last.
    let doc = text.rsplit("\n---\n").next().unwrap_or(text);
    let has_importers = doc.lines().any(|l| l.trim_end() == "importers:");
    let mut lock = Lock::default();
    let mut top = "";
    let mut base: Option<usize> = (!has_importers).then_some(0);
    let mut section = false;
    let mut name = String::new();
    for line in doc.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t == "---" {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let (key, value) = match t.split_once(": ") {
            Some((k, v)) => (unquote(k), v.trim()),
            None => (unquote(t.trim_end_matches(':')), ""),
        };
        if indent == 0 {
            top = key;
        }
        if top == "packages" {
            if indent == 2
                && t.ends_with(':')
                && let Some(p) = pnpm_key(t)
            {
                lock.all.push(p);
            }
            continue;
        }
        if has_importers {
            if top != "importers" {
                continue;
            }
            if indent == 2 {
                base = (key == "." && value.is_empty()).then_some(4);
                continue;
            }
        }
        let Some(b) = base else { continue };
        if indent == b {
            section = matches!(
                key,
                "dependencies" | "devDependencies" | "optionalDependencies"
            );
        } else if section && indent == b + 2 {
            name = key.to_string();
            if !value.is_empty() {
                lock.versions.insert(name.clone(), pnpm_version(value));
            }
        } else if section && indent == b + 4 && key == "version" {
            lock.versions.insert(name.clone(), pnpm_version(value));
        }
    }
    lock
}

/// yarn.lock v1 (`version "1.2.3"`) and berry (`version: 1.2.3`), keyed by
/// each "name@range" a block lists.
fn yarn_lock(text: &str) -> Lock {
    let mut lock = Lock::default();
    let mut specs: Vec<String> = Vec::new();
    for line in text.lines() {
        if !line.starts_with([' ', '#']) && line.ends_with(':') {
            specs = line
                .trim_end_matches(':')
                .split(", ")
                .map(|s| unquote(s).replacen("@npm:", "@", 1))
                .collect();
        } else if let Some(v) = line
            .trim_start()
            .strip_prefix("version ")
            .or_else(|| line.trim_start().strip_prefix("version: "))
            && line.starts_with("  ")
            && !line.starts_with("    ")
        {
            let v = unquote(v).to_string();
            let Some(first) = specs.first() else { continue };
            if first == "__metadata" {
                continue;
            }
            let name = first
                .rfind('@')
                .filter(|&i| i > 0)
                .map_or(&first[..], |i| &first[..i]);
            lock.all.push((name.to_string(), v.clone()));
            for s in specs.drain(..) {
                lock.versions.insert(s, v.clone());
            }
        }
    }
    lock
}

/* ---------- Cargo ---------- */

fn cargo(dir: &Path) -> Option<Ecosystem> {
    let root: toml::Table = fs::read_to_string(dir.join("Cargo.toml"))
        .ok()?
        .parse()
        .ok()?;
    let mut e = Ecosystem {
        id: "cargo",
        label: "Cargo",
        manager: Some("cargo".into()),
        ..Default::default()
    };
    let ws = root.get("workspace").and_then(|w| w.as_table());
    let ws_deps = ws
        .and_then(|w| w.get("dependencies"))
        .and_then(|d| d.as_table());
    let pkg = root
        .get("package")
        .or_else(|| ws.and_then(|w| w.get("package")))
        .and_then(|p| p.as_table());
    for (key, label) in [("edition", "Edition"), ("rust-version", "Rust")] {
        if let Some(v) = pkg.and_then(|p| p.get(key)).and_then(|v| v.as_str()) {
            e.facts.push((label.into(), v.into()));
        }
    }
    let mut manifests = vec![root.clone()];
    let members = ws
        .and_then(|w| w.get("members"))
        .and_then(|m| m.as_array())
        .into_iter()
        .flatten()
        .filter_map(|m| m.as_str());
    for m in members {
        let dirs: Vec<PathBuf> = match m.strip_suffix("/*") {
            Some(parent) => fs::read_dir(dir.join(parent))
                .into_iter()
                .flatten()
                .flatten()
                .map(|d| d.path())
                .collect(),
            None => vec![dir.join(m)],
        };
        for d in dirs {
            if let Some(t) = fs::read_to_string(d.join("Cargo.toml"))
                .ok()
                .and_then(|s| s.parse::<toml::Table>().ok())
            {
                manifests.push(t);
            }
        }
    }
    let lock = fs::read_to_string(dir.join("Cargo.lock"))
        .map(|t| cargo_lock(&t))
        .unwrap_or_default();
    if !lock.is_empty() {
        e.lock = Some("Cargo.lock".into());
    }
    for m in &manifests {
        for (key, dev) in [
            ("dependencies", false),
            ("dev-dependencies", true),
            ("build-dependencies", true),
        ] {
            for (name, spec) in m.get(key).and_then(|d| d.as_table()).into_iter().flatten() {
                let Some((name, constraint)) = cargo_dep(name, spec, ws_deps) else {
                    continue;
                };
                if e.packages.iter().any(|p| p.name == name && p.dev == dev) {
                    continue;
                }
                let version = pick(&lock, &name, &constraint);
                e.packages.push(Package {
                    name,
                    constraint,
                    version,
                    dev,
                    released: None,
                });
            }
        }
    }
    e.locked = lock;
    Some(e)
}

/// (crate name, version requirement); None for path dependencies.
fn cargo_dep(name: &str, spec: &toml::Value, ws: Option<&toml::Table>) -> Option<(String, String)> {
    let Some(t) = spec.as_table() else {
        return Some((name.into(), spec.as_str()?.into()));
    };
    if t.get("workspace").and_then(|w| w.as_bool()) == Some(true) {
        return cargo_dep(name, ws?.get(name)?, None);
    }
    if t.contains_key("path") {
        return None;
    }
    let real = t.get("package").and_then(|p| p.as_str()).unwrap_or(name);
    let constraint = match t.get("version").and_then(|v| v.as_str()) {
        Some(v) => v,
        None if t.contains_key("git") => "git",
        None => "*",
    };
    Some((real.into(), constraint.into()))
}

fn cargo_lock(text: &str) -> Vec<(String, String)> {
    let mut all = Vec::new();
    let mut name = None;
    for line in text.lines() {
        if line == "[[package]]" {
            name = None;
        } else if let Some(n) = line.strip_prefix("name = ") {
            name = Some(unquote(n).to_string());
        } else if let Some(v) = line.strip_prefix("version = ")
            && let Some(n) = name.take()
        {
            all.push((n, unquote(v).to_string()));
        }
    }
    all
}

/// The locked version of `name`; with several, the first one whose major
/// version matches the requirement.
fn pick(lock: &[(String, String)], name: &str, constraint: &str) -> Option<String> {
    let mut found = lock.iter().filter(|(n, _)| n == name).map(|(_, v)| v);
    let first = found.next()?;
    let want = nums(constraint);
    let same = |v: &String| {
        let n = nums(v);
        n[0] == want[0] && (want[0] > 0 || n[1] == want[1])
    };
    if same(first) {
        return Some(first.clone());
    }
    Some(found.find(|v| same(v)).unwrap_or(first).clone())
}

/* ---------- Go ---------- */

fn go(dir: &Path) -> Option<Ecosystem> {
    let text = fs::read_to_string(dir.join("go.mod")).ok()?;
    let mut e = Ecosystem {
        id: "go",
        label: "Go",
        manager: Some("go".into()),
        lock: Some("go.mod".into()),
        ..Default::default()
    };
    let mut block = false;
    for line in text.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("go ") {
            e.facts.push(("Go".into(), v.trim().into()));
            continue;
        }
        let req = if block {
            if t == ")" {
                block = false;
                continue;
            }
            t
        } else if t == "require (" {
            block = true;
            continue;
        } else if let Some(r) = t.strip_prefix("require ") {
            r
        } else {
            continue;
        };
        let (spec, comment) = req.split_once("//").unwrap_or((req, ""));
        let mut parts = spec.split_whitespace();
        let (Some(name), Some(version)) = (parts.next(), parts.next()) else {
            continue;
        };
        e.locked.push((name.into(), version.into()));
        if comment.trim() != "indirect" {
            e.packages.push(Package {
                name: name.into(),
                constraint: version.into(),
                version: Some(version.into()),
                ..Default::default()
            });
        }
    }
    Some(e)
}

/* ---------- .NET ---------- */

fn csprojs(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|d| d.path())
        .filter(|p| p.extension().is_some_and(|x| x == "csproj"))
        .collect();
    found.sort();
    found
}

/// The value of `attr="…"` inside one XML tag.
fn attr<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let i = tag.find(&format!(" {attr}=\""))? + attr.len() + 3;
    tag[i..].split('"').next()
}

/// The text of the first `<name>…</name>`.
fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let i = xml.find(&format!("<{name}>"))? + name.len() + 2;
    xml[i..].split('<').next().map(str::trim)
}

fn csproj(xml: &str, e: &mut Ecosystem) {
    for key in ["TargetFramework", "TargetFrameworks"] {
        if let Some(v) = element(xml, key)
            && !e.facts.iter().any(|(_, f)| f == v)
        {
            e.facts.push(("Target".into(), v.into()));
        }
    }
    for (i, _) in xml.match_indices("<PackageReference") {
        let rest = &xml[i..];
        let tag = &rest[..rest.find('>').unwrap_or(rest.len())];
        let Some(name) = attr(tag, "Include") else {
            continue;
        };
        let version = attr(tag, "Version").or_else(|| {
            let body = &rest[..rest.find("</PackageReference>").unwrap_or(0)];
            element(body, "Version")
        });
        if e.packages.iter().any(|p| p.name == name) {
            continue;
        }
        e.packages.push(Package {
            name: name.into(),
            constraint: version.unwrap_or("*").into(),
            version: version.map(String::from),
            ..Default::default()
        });
    }
}

fn dotnet(dir: &Path) -> Option<Ecosystem> {
    let projects = csprojs(dir);
    if projects.is_empty() {
        return None;
    }
    let mut e = Ecosystem {
        id: "nuget",
        label: ".NET",
        manager: Some("dotnet".into()),
        ..Default::default()
    };
    for p in projects {
        if let Ok(xml) = fs::read_to_string(p) {
            csproj(&xml, &mut e);
        }
    }
    Some(e)
}

/* ---------- Updates ---------- */

#[derive(Serialize, Clone, Debug)]
pub struct Update {
    pub ecosystem: &'static str,
    pub name: String,
    pub latest: String,
    /// major, minor or patch
    pub level: &'static str,
}

/// The first three numbers in a version or constraint: "^v1.2" -> [1, 2, 0].
fn nums(v: &str) -> [u64; 3] {
    let start = v.find(|c: char| c.is_ascii_digit()).unwrap_or(v.len());
    let mut out = [0; 3];
    let core = v[start..]
        .split(['-', '+', ' ', ',', '|'])
        .next()
        .unwrap_or("");
    for (o, n) in out.iter_mut().zip(core.split('.')) {
        *o = n.parse().unwrap_or(0);
    }
    out
}

/// How far `latest` is ahead of `current`, if at all. Below 1.0 a minor bump counts as major.
pub(crate) fn level(current: &str, latest: &str) -> Option<&'static str> {
    let (c, l) = (nums(current), nums(latest));
    if l <= c {
        None
    } else if l[0] != c[0] || (c[0] == 0 && l[1] != c[1]) {
        Some("major")
    } else if l[1] != c[1] {
        Some("minor")
    } else {
        Some("patch")
    }
}

fn stable(v: &str) -> bool {
    !v.contains('-') && !v.starts_with("dev-") && !v.ends_with("-dev")
}

fn fetch(url: &str) -> Option<Value> {
    let args = [
        "-sfL",
        "--compressed",
        "--max-time",
        "15",
        "-A",
        "anvil (local dev environment)",
    ];
    serde_json::from_slice(&crate::curl(&args, url).ok()?).ok()
}

/// The newest stable version of one package, from its registry.
fn latest(ecosystem: &str, name: &str) -> Option<String> {
    let highest = |vs: Vec<&str>| {
        vs.into_iter()
            .filter(|v| stable(v))
            .max_by_key(|v| nums(v))
            .map(String::from)
    };
    match ecosystem {
        "composer" => {
            let v = fetch(&format!("https://repo.packagist.org/p2/{name}.json"))?;
            let list = v["packages"][name].as_array()?;
            highest(list.iter().filter_map(|p| p["version"].as_str()).collect())
                .map(|v| v.trim_start_matches('v').to_string())
        }
        "npm" => fetch(&format!("https://registry.npmjs.org/{name}/latest"))?["version"]
            .as_str()
            .map(String::from),
        "cargo" => fetch(&format!("https://crates.io/api/v1/crates/{name}"))?["crate"]
            ["max_stable_version"]
            .as_str()
            .map(String::from),
        "go" => {
            // The module proxy wants capitals escaped as "!" + lowercase.
            let path: String = name
                .chars()
                .flat_map(|c| match c.is_ascii_uppercase() {
                    true => vec!['!', c.to_ascii_lowercase()],
                    false => vec![c],
                })
                .collect();
            fetch(&format!("https://proxy.golang.org/{path}/@latest"))?["Version"]
                .as_str()
                .map(String::from)
        }
        "nuget" => {
            let id = name.to_lowercase();
            let v = fetch(&format!("https://api.nuget.org/v3-flatcontainer/{id}/index.json"))?;
            highest(v["versions"].as_array()?.iter().filter_map(Value::as_str).collect())
        }
        _ => None,
    }
}

/// Ask each registry for the newest version of every direct dependency, eight
/// at a time, and return the ones that are behind.
pub fn updates(p: &Packages) -> Vec<Update> {
    let jobs: Vec<(&'static str, &Package)> = p
        .ecosystems
        .iter()
        .flat_map(|e| e.packages.iter().map(move |p| (e.id, p)))
        // Aliases (npm:, catalog:) and git sources may not be the registry package of that name.
        .filter(|(_, p)| !p.constraint.contains(':') && p.constraint != "git")
        .collect();
    let next = AtomicUsize::new(0);
    let found = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..8.min(jobs.len()) {
            s.spawn(|| {
                while let Some((eco, pkg)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let Some(latest) = latest(eco, &pkg.name) else {
                        continue;
                    };
                    let current = pkg.version.as_deref().unwrap_or(&pkg.constraint);
                    if let Some(level) = level(current, &latest) {
                        crate::lock(&found).push(Update {
                            ecosystem: eco,
                            name: pkg.name.clone(),
                            latest,
                            level,
                        });
                    }
                }
            });
        }
    });
    found.into_inner().unwrap()
}

/* ---------- Security ---------- */

/// One known vulnerability in an installed package, from the package manager's audit.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Advisory {
    pub package: String,
    /// The installed version, from the audit or else the lock file.
    pub version: Option<String>,
    /// As the tool names it: info, low, moderate (medium for Composer), high or critical.
    pub severity: String,
    pub title: String,
    pub url: Option<String>,
    /// Where it is fixed when the tool says, e.g. ">=1.2.6" (a range) or "1.2.8".
    pub fixed: Option<String>,
    /// The CVE id when the tool gives one, e.g. "CVE-2021-44906".
    pub cve: Option<String>,
    /// The affected versions as the tool writes them, e.g. ">=1.0.0 <1.2.6".
    pub range: Option<String>,
}

fn advisory(package: &str, version: Option<&str>, a: &Value) -> Advisory {
    let s = |k: &str| a[k].as_str().filter(|v| !v.is_empty()).map(String::from);
    Advisory {
        package: package.into(),
        version: version.map(String::from),
        severity: s("severity").unwrap_or_else(|| "unknown".into()),
        title: s("title").or_else(|| s("Issue")).unwrap_or_default(),
        url: s("url").or_else(|| s("link")).or_else(|| s("URL")),
        // "<0.0.0" is the registry's "no fix".
        fixed: s("patched_versions").filter(|v| v != "<0.0.0"),
        cve: s("cve").or_else(|| a["cves"][0].as_str().map(String::from)),
        range: s("affectedVersions")
            .or_else(|| s("vulnerable_versions"))
            .or_else(|| s("range"))
            .or_else(|| s("Vulnerable Versions")),
    }
}

/// `composer audit --format=json`: advisories by package, a list (or an object
/// when Composer filtered some out) each.
fn composer_audit(v: &Value) -> Option<Vec<Advisory>> {
    let by_pkg = v.get("advisories")?;
    let mut out = Vec::new();
    for (name, list) in by_pkg.as_object().into_iter().flatten() {
        let items: Vec<&Value> = match list {
            Value::Array(a) => a.iter().collect(),
            Value::Object(o) => o.values().collect(),
            _ => continue,
        };
        out.extend(items.into_iter().map(|a| advisory(name, None, a)));
    }
    Some(out)
}

/// `npm audit --json` (report v2): per vulnerable package, `via` holds its own
/// advisories as objects and the packages it is vulnerable through as names.
fn npm_audit(v: &Value) -> Option<Vec<Advisory>> {
    let mut out = Vec::new();
    for (name, vuln) in v.get("vulnerabilities")?.as_object()? {
        // A fix that is a newer version of this package, not of a parent.
        let fix = &vuln["fixAvailable"];
        let fixed = (fix["name"].as_str() == Some(name))
            .then(|| fix["version"].as_str().map(String::from))
            .flatten();
        for via in vuln["via"].as_array().into_iter().flatten() {
            if via.is_object() {
                out.push(Advisory {
                    fixed: fixed.clone(),
                    ..advisory(name, None, via)
                });
            }
        }
    }
    Some(out)
}

/// npm's advisory objects as pnpm (`advisories` by id) and yarn classic print
/// them: one per installed version in `findings`.
fn npm_advisory(a: &Value, out: &mut Vec<Advisory>) {
    let name = a["module_name"].as_str().unwrap_or_default();
    let versions: Vec<&str> = a["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["version"].as_str())
        .collect();
    if versions.is_empty() {
        out.push(advisory(name, None, a));
    }
    for v in versions {
        out.push(advisory(name, Some(v), a));
    }
}

fn pnpm_audit(v: &Value) -> Option<Vec<Advisory>> {
    let mut out = Vec::new();
    for a in v.get("advisories")?.as_object()?.values() {
        npm_advisory(a, &mut out);
    }
    Some(out)
}

/// `yarn audit --json` (classic): one JSON object per line, an `auditAdvisory`
/// for each path to a vulnerable package.
fn yarn_classic_audit(text: &str) -> Option<Vec<Advisory>> {
    let mut out = Vec::new();
    let mut summary = false;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let v: Value = serde_json::from_str(line).ok()?;
        match v["type"].as_str() {
            Some("auditAdvisory") => npm_advisory(&v["data"]["advisory"], &mut out),
            Some("auditSummary") => summary = true,
            _ => {}
        }
    }
    (summary || !out.is_empty()).then_some(out)
}

/// `yarn npm audit --json` (berry): one `{"value": name, "children": {…}}` per
/// line, nothing at all when it finds nothing.
fn yarn_berry_audit(text: &str) -> Option<Vec<Advisory>> {
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let v: Value = serde_json::from_str(line).ok()?;
        let c = &v["children"];
        let name = v["value"].as_str()?;
        let severity = c["Severity"].as_str().map(str::to_lowercase);
        let versions: Vec<&str> = c["Tree Versions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let one = |version: Option<&str>| Advisory {
            severity: severity.clone().unwrap_or_else(|| "unknown".into()),
            ..advisory(name, version, c)
        };
        if versions.is_empty() {
            out.push(one(None));
        }
        out.extend(versions.into_iter().map(|v| one(Some(v))));
    }
    Some(out)
}

/// `bun audit --json`: advisories by package name, without installed or fixed versions.
fn bun_audit(v: &Value) -> Option<Vec<Advisory>> {
    let mut out = Vec::new();
    for (name, list) in v.as_object()? {
        for a in list.as_array().into_iter().flatten() {
            out.push(advisory(name, None, a));
        }
    }
    Some(out)
}

fn parse_audit(kind: &str, out: &str) -> Option<Vec<Advisory>> {
    let json = || serde_json::from_str::<Value>(out).ok();
    match kind {
        "composer" => composer_audit(&json()?),
        "npm" => npm_audit(&json()?),
        "pnpm" => pnpm_audit(&json()?),
        "yarn" => yarn_classic_audit(out),
        "yarn-berry" => yarn_berry_audit(out),
        "bun" => bun_audit(&json()?),
        _ => None,
    }
}

/// The audit for an ecosystem: (parser, program, arguments), the program
/// picked by the lock file.
fn audit_command(
    e: &Ecosystem,
    dir: &Path,
) -> anyhow::Result<(&'static str, &'static str, &'static [&'static str])> {
    Ok(match (e.id, e.lock.as_deref()) {
        // The lock file, so it works before `composer install`; abandoned packages aren't vulnerabilities.
        ("composer", Some(_)) => (
            "composer",
            "composer",
            &[
                "audit",
                "--locked",
                "--format=json",
                "--abandoned=ignore",
                "--no-interaction",
            ],
        ),
        ("npm", Some("package-lock.json")) => ("npm", "npm", &["audit", "--json"]),
        ("npm", Some("pnpm-lock.yaml")) => ("pnpm", "pnpm", &["audit", "--json"]),
        ("npm", Some("yarn.lock")) => {
            let berry = fs::read_to_string(dir.join("yarn.lock"))
                .is_ok_and(|t| t.lines().any(|l| l == "__metadata:"));
            if berry {
                let args = &["npm", "audit", "--all", "--recursive", "--json"];
                ("yarn-berry", "yarn", args)
            } else {
                ("yarn", "yarn", &["audit", "--json"])
            }
        }
        ("npm", Some(_)) => ("bun", "bun", &["audit", "--json"]),
        ("composer" | "npm", None) => {
            anyhow::bail!("No lock file to audit yet: install the packages first")
        }
        _ => anyhow::bail!("Anvil can't check {} packages for vulnerabilities", e.label),
    })
}

/* ---------- OSV (Cargo and Go) ---------- */

/// What OSV is asked about: (name, version, OSV ecosystem).
type OsvQuery = (String, String, &'static str);

/// The crates.io packages of a Cargo.lock; path, git and workspace members have no `registry+` source.
fn osv_cargo_queries(lock: &str) -> Vec<OsvQuery> {
    let t: toml::Table = lock.parse().unwrap_or_default();
    let str_of = |p: &toml::Value, k: &str| p.get(k).and_then(|v| v.as_str()).map(String::from);
    t.get("package")
        .and_then(|p| p.as_array())
        .into_iter()
        .flatten()
        .filter(|p| str_of(p, "source").is_some_and(|s| s.starts_with("registry+")))
        .filter_map(|p| Some((str_of(p, "name")?, str_of(p, "version")?, "crates.io")))
        .collect()
}

/// Every `require` of a go.mod, indirect ones too, except modules replaced by a local path.
fn osv_go_queries(text: &str) -> Vec<OsvQuery> {
    let (mut require, mut replace) = (Vec::new(), Vec::new());
    let mut block = "";
    for line in text.lines() {
        let t = line.split("//").next().unwrap_or("").trim();
        if block.is_empty() {
            match t.split_once(' ') {
                Some((k @ ("require" | "replace"), "(")) => block = k,
                Some(("require", r)) => require.push(r),
                Some(("replace", r)) => replace.push(r),
                _ => {}
            }
        } else if t == ")" {
            block = "";
        } else if block == "require" {
            require.push(t);
        } else {
            replace.push(t);
        }
    }
    let local: Vec<&str> = replace
        .iter()
        .filter_map(|r| r.split_once("=>"))
        .filter(|(_, to)| to.trim().starts_with(['.', '/']))
        .filter_map(|(from, _)| from.split_whitespace().next())
        .collect();
    require
        .iter()
        .filter_map(|r| {
            let mut w = r.split_whitespace();
            Some((w.next()?.to_string(), w.next()?.to_string(), "Go"))
        })
        .filter(|(n, _, _)| !local.contains(&n.as_str()))
        .collect()
}

/// The `querybatch` body for up to 1000 queries.
fn osv_body(queries: &[OsvQuery]) -> Value {
    let q = |(name, version, eco): &OsvQuery| serde_json::json!({"package": {"name": name, "ecosystem": eco}, "version": version});
    serde_json::json!({"queries": queries.iter().map(q).collect::<Vec<_>>()})
}

/// Every distinct vulnerability id of a `querybatch` answer.
fn osv_ids(batch: &Value) -> Vec<String> {
    let ids: std::collections::BTreeSet<&str> = batch["results"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|r| r["vulns"].as_array().into_iter().flatten())
        .filter_map(|v| v["id"].as_str())
        .collect();
    ids.into_iter().map(String::from).collect()
}

/// Where `version` is affected: the `introduced` and `fixed` events around it, as
/// (fixed, ">=a <b"); the first fixed event when none of the ranges holds it.
fn osv_fixed(vuln: &Value, name: &str, version: &str) -> (Option<String>, Option<String>) {
    let mut first = None;
    for r in vuln["affected"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["package"]["name"] == name)
        .flat_map(|a| a["ranges"].as_array().into_iter().flatten())
    {
        let mut from = "0";
        for ev in r["events"].as_array().into_iter().flatten() {
            if let Some(i) = ev["introduced"].as_str() {
                from = i;
            } else if let Some(f) = ev["fixed"].as_str() {
                let from = from.trim_end_matches("-0");
                let range = if nums(from) == [0; 3] {
                    format!("<{f}")
                } else {
                    format!(">={from} <{f}")
                };
                let hit = (Some(f.to_string()), Some(range));
                if nums(from) <= nums(version) && nums(version) < nums(f) {
                    return hit;
                }
                first = first.or(Some(hit));
            }
        }
    }
    first.unwrap_or((None, None))
}

/// The advisories for `queries` from OSV's answers: `batch` is `querybatch`'s, `vulns`
/// the `/v1/vulns/{id}` documents by id. An entry that is an alias of one already
/// listed for the package (GHSA of a RUSTSEC) is left out.
fn osv_advisories(
    queries: &[OsvQuery],
    batch: &Value,
    vulns: &HashMap<String, Value>,
) -> Vec<Advisory> {
    let mut out = Vec::new();
    let results = batch["results"].as_array().into_iter().flatten();
    for ((name, version, _), r) in queries.iter().zip(results) {
        let mut seen: Vec<&str> = Vec::new();
        for id in r["vulns"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v["id"].as_str())
        {
            let Some(v) = vulns.get(id).filter(|_| !seen.contains(&id)) else {
                continue;
            };
            let aliases: Vec<&str> = v["aliases"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| a.as_str())
                .collect();
            seen.push(id);
            seen.extend(&aliases);
            let s = |x: &Value| x.as_str().filter(|t| !t.is_empty()).map(String::from);
            let refs = v["references"].as_array().into_iter().flatten();
            let (fixed, range) = osv_fixed(v, name, version);
            out.push(Advisory {
                package: name.clone(),
                version: Some(version.clone()),
                severity: s(&v["database_specific"]["severity"])
                    .map_or_else(|| "unknown".into(), |t| t.to_lowercase()),
                title: s(&v["summary"])
                    .or_else(|| v["details"].as_str()?.lines().next().map(String::from))
                    .unwrap_or_else(|| id.into()),
                url: refs
                    .filter(|r| r["type"] == "ADVISORY")
                    .find_map(|r| s(&r["url"]))
                    .or_else(|| Some(format!("https://osv.dev/vulnerability/{id}"))),
                fixed,
                cve: aliases
                    .iter()
                    .find(|a| a.starts_with("CVE-"))
                    .map(|a| a.to_string()),
                range,
            });
        }
    }
    out
}

/// POST `body` as JSON to osv.dev; None when it can't be reached or sends garbage.
fn osv_post(url: &str, body: &Value) -> Option<Value> {
    let body = body.to_string();
    let args = [
        "-sfL",
        "--compressed",
        "--max-time",
        "30",
        "-A",
        "anvil (local dev environment)",
        "-H",
        "Content-Type: application/json",
        "-d",
        &body,
    ];
    serde_json::from_slice(&crate::curl(&args, url).ok()?).ok()
}

/// The audit of Cargo.lock or go.mod through osv.dev: names and versions leave the machine.
fn osv_audit(dir: &Path, eco: &str) -> anyhow::Result<Vec<Advisory>> {
    let (file, parse): (_, fn(&str) -> Vec<OsvQuery>) = match eco {
        "cargo" => ("Cargo.lock", osv_cargo_queries),
        _ => ("go.mod", osv_go_queries),
    };
    let Ok(text) = fs::read_to_string(dir.join(file)) else {
        anyhow::bail!("No lock file to audit yet: install the packages first");
    };
    let unreachable = || anyhow::anyhow!("Couldn't reach osv.dev");
    let queries = parse(&text);
    let mut batch = serde_json::json!({"results": []});
    for chunk in queries.chunks(1000) {
        let answer = osv_post("https://api.osv.dev/v1/querybatch", &osv_body(chunk))
            .ok_or_else(unreachable)?;
        let results = batch["results"].as_array_mut().unwrap();
        // One answer per query, in order; a short one would shift the rest.
        let got = answer["results"]
            .as_array()
            .filter(|r| r.len() == chunk.len());
        results.extend(got.ok_or_else(unreachable)?.iter().cloned());
    }
    let ids = osv_ids(&batch);
    let vulns = Mutex::new(HashMap::new());
    let failed = std::sync::atomic::AtomicBool::new(false);
    let next = AtomicUsize::new(0);
    std::thread::scope(|sc| {
        for _ in 0..8.min(ids.len()) {
            sc.spawn(|| {
                while let Some(id) = ids.get(next.fetch_add(1, Ordering::Relaxed)) {
                    match fetch(&format!("https://api.osv.dev/v1/vulns/{id}")) {
                        Some(v) => drop(vulns.lock().unwrap().insert(id.clone(), v)),
                        None => failed.store(true, Ordering::Relaxed),
                    }
                }
            });
        }
    });
    if failed.into_inner() {
        return Err(unreachable());
    }
    Ok(osv_advisories(
        &queries,
        &batch,
        &vulns.into_inner().unwrap(),
    ))
}

/// The most severe first, then by package.
fn severity_rank(s: &str) -> u8 {
    match s {
        "critical" => 0,
        "high" => 1,
        "moderate" | "medium" => 2,
        "low" => 3,
        _ => 4,
    }
}

/// Run the package manager's own audit for ecosystem `eco` in `dir`, with the
/// PHP and Node versions Anvil gives the app.
pub fn audit(dir: &Path, eco: &str, cfg: &crate::Config) -> anyhow::Result<Vec<Advisory>> {
    use anyhow::Context;
    let p = cached(dir);
    let e = p
        .ecosystems
        .iter()
        .find(|e| e.id == eco)
        .with_context(|| format!("No {eco} packages in {}", dir.display()))?;
    if matches!(eco, "cargo" | "go") {
        return osv_audit(dir, eco).map(sorted);
    }
    let (kind, tool, args) = audit_command(e, dir)?;
    let (program, pre, env) = match tool {
        "composer" | "npm" => crate::shims::resolve(tool, dir, cfg)?,
        // bun needs no Node; Anvil's package managers come first like for the apps.
        "bun" => (
            tool.into(),
            vec![],
            vec![("PATH".into(), crate::runtimes::with_pms(&crate::env_path()))],
        ),
        // pnpm and yarn run on the app's Node, whose PATH has Anvil's package managers.
        _ => (
            tool.into(),
            vec![],
            crate::shims::resolve("node", dir, cfg)?.2,
        ),
    };
    if tool == "pnpm" {
        crate::runtimes::pnpm_ready(&env)?;
    }
    // ponytail: no time limit, the tools time out on the network themselves.
    let out = crate::platform::command(&program)
        .args(pre)
        .args(args)
        .envs(env)
        .env("COREPACK_ENABLE_DOWNLOAD_PROMPT", "0")
        .env("NO_COLOR", "1")
        .env("FORCE_COLOR", "0")
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("couldn't run {tool}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed = parse_audit(kind, &stdout);
    let mut list = match parsed {
        // An empty answer is only believed from a run that succeeded.
        Some(l) if !l.is_empty() || out.status.success() => l,
        _ => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let npm_error = serde_json::from_str::<Value>(&stdout)
                .ok()
                .and_then(|v| v["error"]["summary"].as_str().map(String::from));
            let why = npm_error
                .or_else(|| {
                    // Yarn berry reports its errors on stdout.
                    stderr
                        .lines()
                        .chain(stdout.lines())
                        .map(str::trim)
                        // Composer's "In AuditCommand.php line 120:" header.
                        .find(|l| !l.is_empty() && !(l.starts_with("In ") && l.ends_with(':')))
                        .map(String::from)
                })
                .unwrap_or_else(|| format!("exited with {}", crate::platform::ended(out.status)));
            anyhow::bail!("{tool} audit failed: {why}");
        }
    };
    for a in list.iter_mut().filter(|a| a.version.is_none()) {
        a.version = e
            .packages
            .iter()
            .find(|p| p.name == a.package)
            .and_then(|p| p.version.clone())
            .or_else(|| {
                e.locked
                    .iter()
                    .find(|(n, _)| *n == a.package)
                    .map(|(_, v)| v.clone())
            });
    }
    Ok(sorted(list))
}

/// The most severe first; yarn classic repeats an advisory for each path to the package.
fn sorted(mut list: Vec<Advisory>) -> Vec<Advisory> {
    list.sort_by(|a, b| {
        (severity_rank(&a.severity), &a.package, &a.version, &a.title).cmp(&(
            severity_rank(&b.severity),
            &b.package,
            &b.version,
            &b.title,
        ))
    });
    list.dedup();
    list
}

/// The Packages tab's "Switch to pnpm" (`anvil app pnpm`) for an npm or yarn app, only
/// when the user says so. Returns the lock file that went.
pub fn switch_to_pnpm(cfg: &crate::Config, site: &crate::Site) -> anyhow::Result<&'static str> {
    let mut env = crate::processes::env(cfg, site, false)?;
    crate::runtimes::pnpm_ready(&env)?;
    // pnpm's colours stay out of the error; with no terminal it asks nothing.
    env.push(("NO_COLOR".into(), "1".into()));
    let set = cfg.sites.get(&site.name).and_then(|s| s.shared_deps);
    let shared = crate::apps::shared_deps(&site.kind, set, site.worktree_of.is_some());
    let install = crate::apps::js_install("pnpm", shared);
    switch_in(&site.path, &install, &mut |command| {
        let out = crate::platform::shell(command, None)
            .envs(env.iter().cloned())
            .current_dir(&site.path)
            .stdin(std::process::Stdio::null())
            .output()?;
        if out.status.success() {
            return Ok(());
        }
        // pnpm says what went wrong on stdout.
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let tail: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        anyhow::bail!(
            "{command} failed: {}",
            tail[tail.len().saturating_sub(3)..].join("\n")
        )
    })
}

/// `pnpm import` makes pnpm-lock.yaml from the old lock file, node_modules is set aside,
/// `install` fills a new one; the old lock file goes only once that worked. On a
/// failure the old node_modules comes back and the old lock file was never touched.
fn switch_in(
    dir: &Path,
    install: &str,
    run: &mut dyn FnMut(&str) -> anyhow::Result<()>,
) -> anyhow::Result<&'static str> {
    use anyhow::{Context, bail};
    if dir.join("pnpm-lock.yaml").exists() {
        bail!("This app already uses pnpm");
    }
    let lock = ["package-lock.json", "yarn.lock"]
        .into_iter()
        .find(|f| dir.join(f).is_file())
        .context("No package-lock.json or yarn.lock to switch from")?;
    // pnpm refuses a project whose packageManager names another (ERR_PNPM_OTHER_PM_EXPECTED).
    if let Some(pm) = json(&dir.join("package.json"))
        .and_then(|v| v["packageManager"].as_str().map(String::from))
        .filter(|pm| !pm.starts_with("pnpm@"))
    {
        bail!("package.json's packageManager asks for {pm}: change it to pnpm or remove it first");
    }
    let (pnpm_lock, workspace) = (dir.join("pnpm-lock.yaml"), dir.join("pnpm-workspace.yaml"));
    let had_workspace = workspace.exists();
    // Only what pnpm made goes; the old lock file and package.json stay as they were.
    let undo = || {
        let _ = fs::remove_file(&pnpm_lock);
        if !had_workspace {
            let _ = fs::remove_file(&workspace);
        }
    };
    if let Err(e) = run("pnpm import") {
        undo();
        return Err(e);
    }
    let (modules, aside) = (
        dir.join("node_modules"),
        dir.join("node_modules.before-pnpm"),
    );
    let _ = fs::remove_dir_all(&aside);
    let moved = modules.exists();
    if moved && let Err(e) = fs::rename(&modules, &aside) {
        undo();
        return Err(e).context("couldn't set node_modules aside");
    }
    if let Err(e) = run(install) {
        let _ = fs::remove_dir_all(&modules);
        if moved {
            let _ = fs::rename(&aside, &modules);
        }
        undo();
        bail!("Nothing changed, {lock} and node_modules are as they were. {e}");
    }
    let _ = fs::remove_dir_all(&aside);
    fs::remove_file(dir.join(lock))?;
    Ok(lock)
}

/* ---------- Install and Update ---------- */

/// The Packages tab's Install and Update of the app's Composer and JS packages, as
/// one-off runs (`Apps::run_once`) whose output the Dev tab shows; `run_command` fills
/// in `run`. yarn 2+ has no update within the ranges, so it gets Install only. A Laravel
/// app's `php artisan key:generate` and `migrate` are too, for the Overview's Set up (`setup`).
pub fn runs(dir: &Path) -> Vec<crate::processes::Script> {
    let mut out = vec![];
    let mut add = |id: &str, name: String| {
        out.push(crate::processes::Script {
            id: format!("pkg-{id}"),
            text: name.clone(),
            name,
            source: "Packages",
            run: String::new(),
        })
    };
    if dir.join("composer.json").is_file() {
        add("composer-install", "composer install".into());
        add("composer-update", "composer update".into());
    }
    if dir.join("package.json").is_file() {
        let m = crate::apps::js_manager(dir);
        add("js-install", format!("{m} install"));
        let berry = m == "yarn"
            && fs::read_to_string(dir.join("yarn.lock"))
                .is_ok_and(|t| t.lines().any(|l| l == "__metadata:"));
        match m {
            _ if berry => {}
            "yarn" => add("js-update", "yarn upgrade".into()),
            _ => add("js-update", format!("{m} update")),
        }
    }
    if dir.join("artisan").is_file() {
        add("key-generate", "php artisan key:generate".into());
        add("migrate", "php artisan migrate".into());
    }
    out
}

/// What a fresh clone of a Laravel app lacks before its first page works, in the order the
/// Overview's Set up runs it: `composer` (no vendor/autoload.php), `env` (no .env, an
/// .env.example to copy), `key` (no APP_KEY in the .env there is or `env` makes) and
/// `database` (that .env's SQLite database at its default place missing or never migrated),
/// none of the last three for a .env or .env.example linked away (`services::env_steps`). A
/// few stats and the .env read, for the shown app. Worktrees have their after-create commands.
pub fn setup(site: &crate::Site) -> Vec<&'static str> {
    if site.kind != "laravel" || site.worktree_of.is_some() {
        return vec![];
    }
    let dir = &site.path;
    let (copy, key, database) = crate::services::env_steps(dir);
    let composer =
        dir.join("composer.json").is_file() && !dir.join("vendor/autoload.php").is_file();
    [
        ("composer", composer),
        ("env", copy),
        ("key", key),
        ("database", database),
    ]
    .into_iter()
    .filter_map(|(step, needed)| needed.then_some(step))
    .collect()
}

/// What one of `runs` runs: Composer on the app's PHP (downloaded when missing), or the
/// app's package manager as a missing node_modules gets installed (`apps::js_install`,
/// shared store included), `update` in place of `install`. key:generate's .env gets the
/// `APP_KEY=` line it fills first (`services::app_key_line`), migrate its empty SQLite
/// database (`services::create_sqlite`), never `--force`d.
pub fn run_command(cfg: &crate::Config, site: &crate::Site, id: &str) -> anyhow::Result<String> {
    let dir = &site.path;
    // On the app's PHP: first on the PATH `processes::env` gives the run.
    if id == "pkg-key-generate" {
        crate::services::app_key_line(dir)?;
        return Ok("php artisan key:generate --ansi".into());
    }
    if id == "pkg-migrate" {
        crate::services::create_sqlite(dir)?;
        return Ok("php artisan migrate --no-interaction --ansi".into());
    }
    if let Some(action) = id.strip_prefix("pkg-composer-") {
        crate::create::composer()?;
        let (php, pre, _) = crate::shims::resolve_with("composer", dir, cfg, false)?;
        let q = crate::platform::shell_quote;
        return Ok(format!(
            "{} {} {action} --no-interaction --ansi",
            q(&php.display().to_string()),
            q(&pre[0])
        ));
    }
    let m = crate::apps::js_manager(dir);
    if m == "pnpm" {
        crate::runtimes::pnpm_ready(&crate::processes::env(cfg, site, false)?)?;
    }
    let install = crate::apps::js_install(m, site.shared_deps == Some(true));
    Ok(match id {
        "pkg-js-install" => install,
        "pkg-js-update" if m == "yarn" => install.replacen(" install", " upgrade", 1),
        "pkg-js-update" => install.replacen(" install", " update", 1),
        _ => anyhow::bail!("Anvil has no package command {id}"),
    })
}

/* ---------- Composer's global packages ---------- */

/// What Settings › PHP offers to install into Anvil's own Composer home besides what is
/// there already; their commands (`laravel`, `forge`) are shims.
/// laravel/installer isn't: the Laravel CLI replaces it (one installed stays listed).
pub const GLOBAL_OFFERED: [&str; 1] = ["laravel/forge-cli"];

/// A global package: its installed version (`None` for an offered one not installed), a
/// newer one from Packagist once asked (`global_updates`), and whether it is in the user's
/// own Composer rather than Anvil's.
#[derive(Serialize, Debug, PartialEq)]
pub struct Global {
    pub name: String,
    pub version: Option<String>,
    pub latest: Option<String>,
    pub yours: bool,
}

/// The user's own Composer home, where `composer global require` puts things: $COMPOSER_HOME,
/// else ~/.config/composer or ~/.composer (macOS, Linux), %APPDATA%\Composer (Windows).
pub fn your_composer_home() -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = match std::env::var_os("COMPOSER_HOME") {
        Some(h) => vec![h.into()],
        None if cfg!(windows) => std::env::var_os("APPDATA")
            .map(|a| PathBuf::from(a).join("Composer"))
            .into_iter()
            .collect(),
        None => {
            let home = crate::user_home();
            vec![home.join(".config/composer"), home.join(".composer")]
        }
    };
    let anvil = crate::home().join("composer");
    candidates
        .into_iter()
        .find(|h| *h != anvil && h.join("composer.json").is_file())
}

/// The user's own global packages (`yours`) first, then Anvil's — a package both have is
/// listed twice, so Anvil's copy can be removed — then the offered ones neither has.
pub fn globals(anvil_home: &Path, your_home: Option<&Path>) -> Vec<Global> {
    let mut out = your_home.map(|h| required(h, true)).unwrap_or_default();
    out.extend(required(anvil_home, false));
    for n in GLOBAL_OFFERED {
        if !out.iter().any(|g| g.name == n) {
            out.push(Global {
                name: n.into(),
                version: None,
                latest: None,
                yours: false,
            });
        }
    }
    out
}

/// The packages `composer_home`'s composer.json requires, with what is installed.
fn required(composer_home: &Path, yours: bool) -> Vec<Global> {
    let required: Vec<String> = json(&composer_home.join("composer.json"))
        .and_then(|v| {
            v["require"]
                .as_object()
                .map(|m| m.keys().cloned().collect())
        })
        .unwrap_or_default();
    let installed = json(&composer_home.join("vendor/composer/installed.json"));
    let version = |name: &str| {
        installed.as_ref()?["packages"]
            .as_array()?
            .iter()
            .find(|p| p["name"] == name)?["version"]
            .as_str()
            .map(|v| v.trim_start_matches('v').to_string())
    };
    required
        .iter()
        // php and ext-… are platform requirements, not packages.
        .filter(|n| n.contains('/'))
        .map(|n| Global {
            name: n.clone(),
            version: version(n),
            latest: None,
            yours,
        })
        .collect()
}

/// Anvil's own Composer, `~/.anvil/bin/composer.phar`: downloaded on first use.
fn composer_phar() -> PathBuf {
    crate::home().join("bin").join("composer.phar")
}

/// The version a Composer phar says it is, read from the file: PHP isn't run.
fn phar_version(phar: &Path) -> Option<String> {
    const KEY: &[u8] = b"const VERSION = '";
    let bytes = fs::read(phar).ok()?;
    let at = bytes.windows(KEY.len()).position(|w| w == KEY)? + KEY.len();
    let len = bytes[at..].iter().position(|&b| b == b'\'')?;
    String::from_utf8(bytes[at..at + len].to_vec())
        .ok()
        .filter(|v| !v.is_empty())
}

/// The newest Composer of `major` ("2") in getcomposer.org/versions: its own list's first
/// entry, so a 2.x install keeps its updates once a Composer 3 is `stable`.
fn newest_of_major(versions: &Value, major: &str) -> Option<String> {
    versions[major][0]["version"].as_str().map(String::from)
}

/// The newest release in the major of the installed `current`.
fn composer_latest(current: &str) -> anyhow::Result<String> {
    // As long as the Packagist checks it runs beside: a stall can't hold their buttons up.
    let args = ["-fsSL", "--connect-timeout", "15", "--max-time", "15"];
    let url = "https://getcomposer.org/versions";
    let v: Value = serde_json::from_slice(&crate::curl(&args, url)?)
        .map_err(|_| anyhow::anyhow!("{url} sent something unreadable"))?;
    let major = current.split('.').next().unwrap_or_default();
    newest_of_major(&v, major)
        .ok_or_else(|| anyhow::anyhow!("getcomposer.org lists no Composer {major}"))
}

/// Anvil's Composer as the first row of Settings › PHP's list; none until it is downloaded.
fn composer_row(phar: &Path) -> Option<Global> {
    Some(Global {
        name: "composer".into(),
        version: Some(phar_version(phar)?),
        latest: None,
        yours: false,
    })
}

/// `globals` with Anvil's Composer first, then the Laravel CLI (not a Composer package: it
/// makes Rust and Go apps too, and replaces laravel/installer).
pub fn listed(anvil_home: &Path, your_home: Option<&Path>) -> Vec<Global> {
    let mut list: Vec<Global> = composer_row(&composer_phar()).into_iter().collect();
    list.push(Global {
        name: crate::laravel_cli::NAME.into(),
        version: crate::laravel_cli::version(),
        latest: None,
        yours: false,
    });
    list.extend(globals(anvil_home, your_home));
    list
}

/// Whether Composer `latest` is worth offering over `current`: both plain x.y.z (no
/// snapshot hash, RC or branch) and `latest` newer within the same major.
// ponytail: a 2.2.x LTS line chosen with self-update can't be told from an old install, so it is offered 2.x too.
fn composer_newer(current: &str, latest: &str) -> bool {
    let plain = |v: &str| {
        v.split('.').count() == 3
            && v.split('.')
                .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    plain(current)
        && plain(latest)
        && current.split('.').next() == latest.split('.').next()
        && level(current, latest).is_some()
}

/// Put `new` in `phar`'s place: copied next to it, checked against `sum` there, then renamed
/// over it, so a failure, or another download overwriting `new` meanwhile, never puts an
/// unchecked file in place and leaves the old one whole.
fn replace_phar(new: &Path, phar: &Path, sum: &str) -> anyhow::Result<()> {
    let side = phar.with_extension("phar.new");
    let done = fs::copy(new, &side)
        .map_err(Into::into)
        .and_then(|_| crate::verify(&side, sum, "composer.phar"))
        .and_then(|_| Ok(crate::rename_soon(&side, phar)?));
    if done.is_err() {
        let _ = fs::remove_file(&side);
    }
    let _ = fs::remove_file(new);
    done
}

/// Update Anvil's Composer to `version`, the one the button offered (plain digits and
/// dots), checked against its published sum (a versioned folder has `.sha256sum`,
/// `<hash>  composer.phar`).
pub fn composer_update(version: &str) -> anyhow::Result<()> {
    // Two updates would share the download and the side file.
    static UPDATING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one_at_a_time = crate::lock(&UPDATING);
    let phar = composer_phar();
    let current =
        phar_version(&phar).ok_or_else(|| anyhow::anyhow!("Composer isn't downloaded"))?;
    if !composer_newer(&current, version) {
        anyhow::bail!("Composer {version} isn't a newer release than {current}");
    }
    let url = format!("https://getcomposer.org/download/{version}/composer.phar");
    let sum = crate::published_sum(&format!("{url}.sha256sum"), "composer.phar")?;
    replace_phar(&crate::download(&url, Some(&sum))?, &phar, &sum)
}

/// `listed` with the newer version of each installed one, from Packagist (Composer: getcomposer.org).
pub fn global_updates(anvil_home: &Path, your_home: Option<&Path>) -> Vec<Global> {
    let mut list = listed(anvil_home, your_home);
    std::thread::scope(|s| {
        for g in list.iter_mut().filter(|g| g.version.is_some()) {
            s.spawn(|| {
                let current = g.version.as_deref().unwrap_or_default();
                g.latest = if g.name == crate::laravel_cli::NAME {
                    crate::laravel_cli::latest()
                        .ok()
                        .filter(|l| level(current, l).is_some())
                } else if g.name == "composer" {
                    composer_latest(current)
                        .ok()
                        .filter(|l| composer_newer(current, l))
                } else {
                    latest("composer", &g.name).filter(|l| level(current, l).is_some())
                };
            });
        }
    });
    list
}

/// Install or update one of `globals` where it is — the user's own Composer home for theirs,
/// else Anvil's: `composer global require`, so it moves to the newest release Packagist
/// has, as the list says.
pub fn global_require(cfg: &crate::Config, name: &str, yours: bool) -> anyhow::Result<()> {
    if name == crate::laravel_cli::NAME {
        return crate::laravel_cli::install().map(drop);
    }
    global_run(
        cfg,
        name,
        yours,
        &["require", name, "--with-all-dependencies"],
    )
}

/// Remove one of Anvil's own global packages (never the user's): `composer global remove`.
pub fn global_remove(cfg: &crate::Config, name: &str) -> anyhow::Result<()> {
    if name == crate::laravel_cli::NAME {
        return crate::laravel_cli::remove();
    }
    global_run(cfg, name, false, &["remove", name])
}

/// `composer global <args>` in the home of `name`'s row: the user's own for theirs, else
/// Anvil's; refused for a name the list doesn't have.
fn global_run(cfg: &crate::Config, name: &str, yours: bool, args: &[&str]) -> anyhow::Result<()> {
    let anvil_home = crate::home().join("composer");
    let your_home = your_composer_home();
    if !globals(&anvil_home, your_home.as_deref())
        .iter()
        .any(|g| g.name == name && g.yours == yours)
    {
        anyhow::bail!("{name} isn't one of the global Composer packages");
    }
    let composer_home = match (yours, your_home) {
        (true, Some(h)) => h,
        _ => anvil_home,
    };
    let (php, pre, env) = crate::shims::resolve_with("composer", &crate::home(), cfg, true)?;
    let out = crate::platform::command(&php)
        .args(pre)
        .arg("global")
        .args(args)
        .args(["--no-interaction", "--no-ansi"])
        .envs(env)
        .env("COMPOSER_HOME", &composer_home)
        .stdin(std::process::Stdio::null())
        .output()?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        anyhow::bail!(
            "composer global {} failed: {}",
            args.join(" "),
            tail[tail.len().saturating_sub(3)..].join("\n")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pnpm_v9_with_importers_and_two_documents() {
        let text = "---
lockfileVersion: '9.0'

importers:

  .:
    packageManagerDependencies:
      pnpm:
        specifier: 11.0.0
        version: 11.0.0

packages:

  '@pnpm/exe@11.0.0':
    resolution: {integrity: x}

---
lockfileVersion: '9.0'

settings:
  autoInstallPeers: true

catalogs:
  default:
    vite:
      specifier: 1.1.0
      version: 1.1.0

importers:

  .:
    dependencies:
      '@inertiajs/react':
        specifier: ^2.0.0
        version: 2.3.26(react-dom@19.2.7(react@19.2.7))(react@19.2.7)
      ui:
        specifier: workspace:*
        version: link:../ui
    devDependencies:
      vite:
        specifier: ^7.0.0
        version: 7.3.5(jiti@2.7.0)

  apps/web:
    dependencies:
      react:
        specifier: ^19.0.0
        version: 19.2.7

packages:

  '@inertiajs/react@2.3.26':
    resolution: {integrity: x}

  vite@7.3.5:
    resolution: {integrity: x}

snapshots:

  vite@7.3.5(jiti@2.7.0):
    dependencies:
      jiti: 2.7.0
";
        let lock = pnpm_lock(text);
        assert_eq!(lock.versions["@inertiajs/react"], "2.3.26");
        assert_eq!(lock.versions["vite"], "7.3.5");
        assert_eq!(lock.versions["ui"], "link:../ui");
        assert!(!lock.versions.contains_key("react"));
        assert!(!lock.versions.contains_key("pnpm"));
        assert_eq!(
            lock.all,
            [
                ("@inertiajs/react".into(), "2.3.26".into()),
                ("vite".into(), "7.3.5".into())
            ]
        );
    }

    #[test]
    fn pnpm_v6_and_v5_without_importers() {
        let v6 = "lockfileVersion: '6.0'

dependencies:
  vue:
    specifier: ^3.2.0
    version: 3.3.4

devDependencies:
  '@vitejs/plugin-vue':
    specifier: ^4.0.0
    version: 4.2.3(vite@4.4.9)(vue@3.3.4)

packages:

  /@vitejs/plugin-vue@4.2.3(vite@4.4.9)(vue@3.3.4):
    resolution: {integrity: x}

  /vue@3.3.4:
    resolution: {integrity: x}
";
        let lock = pnpm_lock(v6);
        assert_eq!(lock.versions["vue"], "3.3.4");
        assert_eq!(lock.versions["@vitejs/plugin-vue"], "4.2.3");
        assert_eq!(lock.all[0], ("@vitejs/plugin-vue".into(), "4.2.3".into()));

        let v5 = "lockfileVersion: 5.4

specifiers:
  react: ^18.2.0
  react-dom: ^18.2.0

dependencies:
  react: 18.2.0
  react-dom: 18.2.0_react@18.2.0

packages:

  /react-dom/18.2.0_react@18.2.0:
    resolution: {integrity: x}

  /@babel/core/7.22.0:
    resolution: {integrity: x}
";
        let lock = pnpm_lock(v5);
        assert_eq!(lock.versions["react"], "18.2.0");
        assert_eq!(lock.versions["react-dom"], "18.2.0");
        assert!(!lock.versions.contains_key("specifiers"));
        assert_eq!(
            lock.all,
            [
                ("react-dom".into(), "18.2.0".into()),
                ("@babel/core".into(), "7.22.0".into())
            ]
        );
    }

    #[test]
    fn package_lock_v3_and_v1() {
        let v3: Value = serde_json::from_str(
            r#"{"lockfileVersion":3,"packages":{
                "":{"name":"x","dependencies":{"react":"^18.2.0"}},
                "node_modules/react":{"version":"18.2.0"},
                "node_modules/@babel/core":{"version":"7.22.0","dev":true},
                "node_modules/foo/node_modules/react":{"version":"17.0.2"}}}"#,
        )
        .unwrap();
        let lock = npm_lock(&v3);
        assert_eq!(lock.versions["react"], "18.2.0");
        assert_eq!(lock.versions["@babel/core"], "7.22.0");
        assert_eq!(lock.all.len(), 3);

        let v1: Value = serde_json::from_str(
            r#"{"lockfileVersion":1,"dependencies":{"lodash":{"version":"4.17.21"}}}"#,
        )
        .unwrap();
        assert_eq!(npm_lock(&v1).versions["lodash"], "4.17.21");
    }

    #[test]
    fn yarn_v1_and_berry() {
        let v1 = r#"# yarn lockfile v1


"@babel/parser@^7.18.4", "@babel/parser@^7.20.0":
  version "7.23.6"
  resolved "https://registry.npmjs.org/@babel/parser/-/parser-7.23.6.tgz"
  dependencies:
    foo "^1.0.0"

lodash@^4.17.21:
  version "4.17.21"
"#;
        let lock = yarn_lock(v1);
        assert_eq!(lock.versions["@babel/parser@^7.20.0"], "7.23.6");
        assert_eq!(lock.versions["lodash@^4.17.21"], "4.17.21");
        assert_eq!(lock.all[0], ("@babel/parser".into(), "7.23.6".into()));

        let berry = r#"__metadata:
  version: 8

"react@npm:^18.2.0":
  version: 18.2.0
  resolution: "react@npm:18.2.0"
"#;
        let lock = yarn_lock(berry);
        assert_eq!(lock.versions["react@^18.2.0"], "18.2.0");
        assert_eq!(lock.all, [("react".into(), "18.2.0".into())]);
    }

    #[test]
    fn cargo_lock_and_pick() {
        let text = r#"version = 4

[[package]]
name = "toml"
version = "0.8.23"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "toml"
version = "1.1.8"
dependencies = [
 "serde",
]
"#;
        let lock = cargo_lock(text);
        assert_eq!(lock.len(), 2);
        assert_eq!(pick(&lock, "toml", "1.1").as_deref(), Some("1.1.8"));
        assert_eq!(pick(&lock, "toml", "0.8").as_deref(), Some("0.8.23"));
        assert_eq!(pick(&lock, "serde", "1"), None);
    }

    #[test]
    fn cargo_dependency_forms() {
        let t: toml::Table = r#"
[workspace.dependencies]
serde = { version = "1.0", features = ["derive"] }
[dependencies]
anyhow = "1"
serde = { workspace = true }
local = { path = "../local" }
gitdep = { git = "https://example.com/x" }
renamed = { package = "real-name", version = "0.3" }
"#
        .parse()
        .unwrap();
        let ws = t["workspace"]["dependencies"].as_table();
        let deps = t["dependencies"].as_table().unwrap();
        let got: Vec<_> = deps
            .iter()
            .filter_map(|(n, s)| cargo_dep(n, s, ws))
            .collect();
        let want = [
            ("anyhow", "1"),
            ("gitdep", "git"),
            ("real-name", "0.3"),
            ("serde", "1.0"),
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!(got, want);
    }

    #[test]
    fn go_mod() {
        let dir = std::env::temp_dir().join(format!("anvil-pkg-go-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("go.mod"),
            "module example.com/x\n\ngo 1.22\n\nrequire github.com/google/uuid v1.6.0\n\nrequire (\n\tgithub.com/gin-gonic/gin v1.9.1\n\tgolang.org/x/net v0.20.0 // indirect\n)\n",
        )
        .unwrap();
        let e = go(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(e.facts, [("Go".into(), "1.22".into())]);
        let names: Vec<_> = e.packages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            ["github.com/google/uuid", "github.com/gin-gonic/gin"]
        );
        assert_eq!(e.locked.len(), 3);
    }

    #[test]
    fn csproj_references() {
        let xml = r#"<Project Sdk="Microsoft.NET.Sdk.Web">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
  </PropertyGroup>
  <ItemGroup>
    <PackageReference Include="DotNetEnv" Version="3.1.1" />
    <PackageReference Include="Serilog">
      <Version>4.0.0</Version>
    </PackageReference>
  </ItemGroup>
</Project>"#;
        let mut e = Ecosystem::default();
        csproj(xml, &mut e);
        assert_eq!(e.facts, [("Target".into(), "net10.0".into())]);
        assert_eq!(e.packages[0].name, "DotNetEnv");
        assert_eq!(e.packages[0].version.as_deref(), Some("3.1.1"));
        assert_eq!(e.packages[1].version.as_deref(), Some("4.0.0"));
    }

    #[test]
    fn versions_compare() {
        assert_eq!(nums("^v1.2"), [1, 2, 0]);
        assert_eq!(nums(">=8.2 <9"), [8, 2, 0]);
        assert_eq!(level("12.1.0", "13.0.0"), Some("major"));
        assert_eq!(level("0.8.1", "0.9.0"), Some("major"));
        assert_eq!(level("1.2.3", "1.4.0"), Some("minor"));
        assert_eq!(level("1.2.3", "1.2.4"), Some("patch"));
        assert_eq!(level("1.2.3", "1.2.3"), None);
        assert!(!stable("2.0.0-beta.1"));
    }

    /// A Laravel app with Composer and pnpm, trimmed from a real project.
    #[test]
    fn reads_fixture_project() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/laravel-pnpm");
        let p = read(&dir);
        let ids: Vec<_> = p.ecosystems.iter().map(|e| e.id).collect();
        assert_eq!(ids, ["composer", "npm"]);
        let composer = &p.ecosystems[0];
        assert_eq!(composer.facts, [("PHP".into(), "^8.2".into())]);
        let fw = composer
            .packages
            .iter()
            .find(|x| x.name == "laravel/framework")
            .unwrap();
        assert_eq!(fw.version.as_deref(), Some("12.20.0"));
        assert_eq!(fw.released.as_deref(), Some("2025-07-08"));
        assert!(
            composer
                .packages
                .iter()
                .any(|x| x.dev && x.name == "pestphp/pest")
        );
        assert_eq!(composer.locked.len(), 3);
        assert_eq!(composer.scripts[0].0, "dev");

        let node = &p.ecosystems[1];
        assert_eq!(node.manager.as_deref(), Some("pnpm 10.12.1"));
        assert_eq!(node.lock.as_deref(), Some("pnpm-lock.yaml"));
        let vite = node.packages.iter().find(|x| x.name == "vite").unwrap();
        assert!(vite.dev);
        assert_eq!(vite.version.as_deref(), Some("7.0.4"));
        assert_eq!(node.locked.len(), 4);
        assert_eq!(
            p.highlights,
            [
                ("Laravel".into(), "12.20.0".into()),
                ("Inertia".into(), "2.0.3".into()),
                ("React".into(), "19.1.0".into()),
                ("Tailwind".into(), "4.1.11".into()),
                ("Vite".into(), "7.0.4".into()),
            ]
        );
        // The badges: the same frameworks by package, then the platform facts.
        let keys: Vec<_> = p.defaults.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "laravel/framework",
                "inertiajs/inertia-laravel",
                "react",
                "tailwindcss",
                "vite",
                "PHP"
            ]
        );
        assert_eq!(p.defaults[0].1, "Laravel");
        assert_eq!(p.defaults[5].1, "PHP");
    }

    /// Real outputs (trimmed) of each tool on a throwaway project pinning
    /// lodash 4.17.15, minimist 1.2.0 or guzzlehttp/guzzle 7.4.0.
    fn audit_sample(kind: &str, file: &str) -> Vec<Advisory> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/audit")
            .join(file);
        parse_audit(kind, &fs::read_to_string(path).unwrap()).unwrap()
    }

    fn brief(list: &[Advisory]) -> Vec<(&str, Option<&str>, &str, Option<&str>)> {
        list.iter()
            .map(|a| {
                (
                    a.package.as_str(),
                    a.version.as_deref(),
                    a.severity.as_str(),
                    a.fixed.as_deref(),
                )
            })
            .collect()
    }

    #[test]
    fn composer_audit_json() {
        let list = audit_sample("composer", "composer.json");
        assert_eq!(
            brief(&list),
            [
                ("guzzlehttp/guzzle", None, "high", None),
                ("guzzlehttp/guzzle", None, "medium", None)
            ]
        );
        assert_eq!(
            list[0].title,
            "Guzzle: Noncanonical host can bypass host-based checks"
        );
        assert_eq!(
            list[0].url.as_deref(),
            Some("https://github.com/advisories/GHSA-v5mv-p594-2x33")
        );
        assert_eq!(list[0].cve.as_deref(), Some("CVE-2026-69246"));
        assert_eq!(list[0].range.as_deref(), Some(">=8.0.0,<8.0.1|<7.15.2"));
        // Filtered output keeps its numeric keys, so the list becomes an object.
        let v: Value = serde_json::from_str(
            r#"{"advisories":{"a/b":{"1":{"title":"T","link":"L","severity":null}}}}"#,
        )
        .unwrap();
        assert_eq!(
            composer_audit(&v).unwrap()[0],
            Advisory {
                package: "a/b".into(),
                version: None,
                severity: "unknown".into(),
                title: "T".into(),
                url: Some("L".into()),
                fixed: None,
                cve: None,
                range: None
            }
        );
        assert!(parse_audit("composer", "Composer could not find a composer.json").is_none());
    }

    #[test]
    fn npm_audit_json() {
        let list = audit_sample("npm", "npm.json");
        assert_eq!(
            brief(&list),
            [
                ("lodash", None, "high", Some("4.18.1")),
                ("lodash", None, "high", Some("4.18.1")),
                ("minimist", None, "moderate", Some("1.2.8")),
                ("minimist", None, "critical", Some("1.2.8"))
            ]
        );
        assert_eq!(list[0].title, "Command Injection in lodash");
        assert_eq!(list[0].range.as_deref(), Some("<4.17.21"));
        assert_eq!(
            list[0].url.as_deref(),
            Some("https://github.com/advisories/GHSA-35jh-r3h4-6jhm")
        );
        // A fix through a parent package isn't this package's fixed version.
        let v: Value = serde_json::from_str(
            r#"{"vulnerabilities":{"a":{"via":["b",{"title":"T","severity":"low","url":"U"}],
                "fixAvailable":{"name":"parent","version":"2.0.0"}},"b":{"via":[],"fixAvailable":true}}}"#,
        )
        .unwrap();
        assert_eq!(brief(&npm_audit(&v).unwrap()), [("a", None, "low", None)]);
        assert!(parse_audit("npm", "").is_none());
    }

    #[test]
    fn pnpm_audit_json() {
        let list = audit_sample("pnpm", "pnpm.json");
        assert_eq!(
            brief(&list),
            [
                ("minimist", Some("1.2.0"), "critical", Some(">=1.2.6")),
                ("lodash", Some("4.17.15"), "high", Some(">=4.17.21"))
            ]
        );
        assert_eq!(list[1].title, "Command Injection in lodash");
    }

    #[test]
    fn yarn_audits() {
        let classic = audit_sample("yarn", "yarn-classic.ndjson");
        assert_eq!(
            brief(&classic),
            [
                ("minimist", Some("1.2.0"), "moderate", Some(">=1.2.3")),
                ("minimist", Some("1.2.0"), "critical", Some(">=1.2.6"))
            ]
        );
        assert_eq!(
            classic[0].url.as_deref(),
            Some("https://github.com/advisories/GHSA-vh95-rmgr-6w4m")
        );
        assert_eq!(classic[0].cve.as_deref(), Some("CVE-2020-7598"));
        assert_eq!(classic[0].range.as_deref(), Some(">=1.0.0 <1.2.3"));
        // Nothing found: only the summary line.
        let clean = r#"{"type":"auditSummary","data":{"vulnerabilities":{"info":0}}}"#;
        assert_eq!(parse_audit("yarn", clean), Some(vec![]));
        assert_eq!(parse_audit("yarn", ""), None);

        let berry = audit_sample("yarn-berry", "yarn-berry.ndjson");
        assert_eq!(
            brief(&berry),
            [
                ("lodash", Some("4.17.15"), "high", None),
                ("minimist", Some("1.2.0"), "critical", None)
            ]
        );
        assert_eq!(berry[0].title, "Command Injection in lodash");
        assert_eq!(berry[0].range.as_deref(), Some("<4.17.21"));
        assert_eq!(
            berry[1].url.as_deref(),
            Some("https://github.com/advisories/GHSA-xvch-5gv4-984h")
        );
        // Berry prints nothing when it finds nothing.
        assert_eq!(parse_audit("yarn-berry", ""), Some(vec![]));
        assert_eq!(parse_audit("yarn-berry", "Usage Error: x"), None);
    }

    #[test]
    fn bun_audit_json() {
        let list = audit_sample("bun", "bun.json");
        assert_eq!(
            brief(&list),
            [
                ("lodash", None, "high", None),
                ("minimist", None, "critical", None),
                ("minimist", None, "moderate", None)
            ]
        );
        assert_eq!(list[0].title, "Command Injection in lodash");
        assert_eq!(parse_audit("bun", "{}"), Some(vec![]));
    }

    #[test]
    fn audit_follows_the_lock_file() {
        let dir = std::env::temp_dir().join(format!("anvil-pkg-audit-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let eco = |lock: Option<&str>| Ecosystem {
            id: "npm",
            label: "Node",
            lock: lock.map(String::from),
            ..Default::default()
        };
        let kind = |lock| {
            audit_command(&eco(lock), &dir)
                .map(|c| c.0)
                .map_err(|e| e.to_string())
        };
        assert_eq!(kind(Some("package-lock.json")), Ok("npm"));
        assert_eq!(kind(Some("pnpm-lock.yaml")), Ok("pnpm"));
        assert_eq!(kind(Some("bun.lock")), Ok("bun"));
        fs::write(
            dir.join("yarn.lock"),
            "# yarn lockfile v1\n\nms@^2:\n  version \"2.1.3\"\n",
        )
        .unwrap();
        assert_eq!(kind(Some("yarn.lock")), Ok("yarn"));
        fs::write(dir.join("yarn.lock"), "__metadata:\n  version: 8\n").unwrap();
        assert_eq!(kind(Some("yarn.lock")), Ok("yarn-berry"));
        assert!(kind(None).unwrap_err().contains("No lock file"));
        let cargo = Ecosystem {
            id: "cargo",
            label: "Cargo",
            ..Default::default()
        };
        assert!(audit_command(&cargo, &dir).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn installed_follows_vendor_and_node_modules() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        fs::write(d.join("composer.json"), "{}").unwrap();
        fs::write(d.join("package.json"), "{}").unwrap();
        fs::write(d.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        let flags = |p: Packages| {
            p.ecosystems
                .iter()
                .map(|e| (e.id, e.installed))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            flags(cached(d)),
            [
                ("composer", Some(false)),
                ("npm", Some(false)),
                ("cargo", None)
            ]
        );
        fs::create_dir_all(d.join("vendor")).unwrap();
        fs::write(d.join("vendor/autoload.php"), "<?php").unwrap();
        fs::create_dir(d.join("node_modules")).unwrap();
        assert_eq!(
            flags(cached(d)),
            [
                ("composer", Some(true)),
                ("npm", Some(true)),
                ("cargo", None)
            ]
        );
    }

    #[test]
    fn cache_reuses_until_a_file_changes() {
        let dir = std::env::temp_dir().join(format!("anvil-pkg-cache-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("package.json"), r#"{"dependencies":{"a":"1"}}"#).unwrap();
        assert_eq!(cached(&dir).ecosystems[0].packages.len(), 1);
        // A newer mtime than the first write, even on coarse clocks.
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(
            dir.join("package.json"),
            r#"{"dependencies":{"a":"1","b":"2"}}"#,
        )
        .unwrap();
        assert_eq!(cached(&dir).ecosystems[0].packages.len(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn switch_to_pnpm_replaces_the_lock_only_after_an_install() {
        let dir = std::env::temp_dir().join(format!("anvil-pkg-switch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("node_modules/old")).unwrap();
        fs::write(dir.join("package.json"), "{}").unwrap();
        fs::write(dir.join("package-lock.json"), "old lock").unwrap();
        let mut ran = vec![];
        // pnpm import writes its lock; the install fills node_modules, then fails.
        let fake = |fail: bool| {
            let dir = dir.clone();
            move |c: &str| -> anyhow::Result<()> {
                if c == "pnpm import" {
                    fs::write(dir.join("pnpm-lock.yaml"), "new lock")?;
                    fs::write(dir.join("pnpm-workspace.yaml"), "")?;
                    return Ok(());
                }
                fs::create_dir_all(dir.join("node_modules/new"))?;
                if fail {
                    anyhow::bail!("pnpm install failed: ERR_PNPM_X")
                }
                Ok(())
            }
        };
        let mut run = |c: &str| {
            ran.push(c.to_string());
            fake(true)(c)
        };
        let e = switch_in(&dir, "pnpm install", &mut run).unwrap_err();
        assert!(e.to_string().contains("ERR_PNPM_X"), "{e}");
        assert_eq!(ran, ["pnpm import", "pnpm install"]);
        // As it was: the old lock and node_modules, nothing of pnpm's.
        assert_eq!(
            fs::read_to_string(dir.join("package-lock.json")).unwrap(),
            "old lock"
        );
        assert!(dir.join("node_modules/old").is_dir());
        assert!(!dir.join("node_modules/new").exists());
        assert!(!dir.join("pnpm-lock.yaml").exists());
        assert!(!dir.join("pnpm-workspace.yaml").exists());
        assert!(!dir.join("node_modules.before-pnpm").exists());

        assert_eq!(
            switch_in(&dir, "pnpm install", &mut fake(false)).unwrap(),
            "package-lock.json"
        );
        assert!(!dir.join("package-lock.json").exists());
        assert!(dir.join("pnpm-lock.yaml").is_file());
        assert!(dir.join("node_modules/new").is_dir() && !dir.join("node_modules/old").exists());
        assert!(!dir.join("node_modules.before-pnpm").exists());
        // Once is enough; another manager's pin is refused before anything runs.
        assert!(switch_in(&dir, "pnpm install", &mut fake(false)).is_err());
        fs::remove_file(dir.join("pnpm-lock.yaml")).unwrap();
        fs::write(dir.join("yarn.lock"), "").unwrap();
        fs::write(
            dir.join("package.json"),
            r#"{"packageManager":"yarn@4.5.0"}"#,
        )
        .unwrap();
        let mut none = |_: &str| -> anyhow::Result<()> { panic!("ran") };
        let e = switch_in(&dir, "pnpm install", &mut none).unwrap_err();
        assert!(e.to_string().contains("yarn@4.5.0"), "{e}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn install_and_update_per_manager_none_for_yarn_berry_update() {
        let dir = std::env::temp_dir().join(format!("anvil-pkg-runs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let names = || runs(&dir).into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert!(names().is_empty());
        fs::write(dir.join("composer.json"), "{}").unwrap();
        fs::write(dir.join("package.json"), "{}").unwrap();
        fs::write(dir.join("pnpm-lock.yaml"), "").unwrap();
        assert_eq!(
            names(),
            [
                "composer install",
                "composer update",
                "pnpm install",
                "pnpm update"
            ]
        );
        fs::remove_file(dir.join("pnpm-lock.yaml")).unwrap();
        fs::write(dir.join("yarn.lock"), "# yarn lockfile v1\n").unwrap();
        assert_eq!(names()[3], "yarn upgrade");
        fs::write(dir.join("yarn.lock"), "__metadata:\n  version: 8\n").unwrap();
        assert_eq!(names().len(), 3);
        // The JS ones run as a missing node_modules is installed, update for install.
        let site = crate::tests::site("shop", &dir.display().to_string(), None);
        fs::remove_file(dir.join("yarn.lock")).unwrap();
        fs::write(dir.join("bun.lock"), "").unwrap();
        let cfg = crate::Config::default();
        assert_eq!(
            run_command(&cfg, &site, "pkg-js-update").unwrap(),
            "bun update"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_fresh_laravel_clone_is_set_up_with_only_the_steps_it_lacks() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut site = crate::tests::site("blog", &dir.display().to_string(), Some("8.4"));
        site.kind = "laravel".into();
        // No composer.json, .env or .env.example: nothing to do.
        assert!(setup(&site).is_empty());
        // Everything missing.
        fs::write(dir.join("composer.json"), "{}").unwrap();
        fs::write(dir.join(".env.example"), "APP_NAME=blog\nAPP_KEY=\n").unwrap();
        assert_eq!(setup(&site), ["composer", "env", "key"]);
        fs::create_dir(dir.join("vendor")).unwrap();
        fs::write(dir.join("vendor/autoload.php"), "<?php").unwrap();
        assert_eq!(setup(&site), ["env", "key"]);
        // A .env without APP_KEY, with an empty one, with one set.
        fs::write(dir.join(".env"), "APP_NAME=blog\n# APP_KEY=base64:old\n").unwrap();
        assert_eq!(setup(&site), ["key"]);
        fs::write(dir.join(".env"), "APP_KEY=\"\"\n").unwrap();
        assert_eq!(setup(&site), ["key"]);
        fs::write(dir.join(".env"), "APP_KEY= # key:generate sets it\n").unwrap();
        assert_eq!(setup(&site), ["key"]);
        fs::write(dir.join(".env"), "APP_KEY=base64:abc=\n").unwrap();
        assert!(setup(&site).is_empty());
        // Only vendor/ missing.
        fs::remove_file(dir.join("vendor/autoload.php")).unwrap();
        assert_eq!(setup(&site), ["composer"]);
        // No .env.example and no .env: no copy, and no key without a .env to put it in.
        fs::remove_file(dir.join(".env")).unwrap();
        fs::remove_file(dir.join(".env.example")).unwrap();
        assert_eq!(setup(&site), ["composer"]);
        // A worktree has its after-create commands; another kind isn't Laravel.
        site.worktree_of = Some("main".into());
        assert!(setup(&site).is_empty());
        site.worktree_of = None;
        site.kind = "symfony".into();
        assert!(setup(&site).is_empty());
        // key:generate and migrate run once like Install, on the app's PHP.
        assert!(!runs(dir).iter().any(|s| s.id == "pkg-key-generate"));
        fs::write(dir.join("artisan"), "<?php").unwrap();
        let ran: Vec<_> = runs(dir)
            .iter()
            .rev()
            .take(2)
            .map(|s| (s.id.clone(), s.label().to_string()))
            .collect();
        assert_eq!(
            ran,
            [
                ("pkg-migrate".into(), "php artisan migrate".into()),
                ("pkg-key-generate".into(), "php artisan key:generate".into())
            ]
        );
        // key:generate's .env gets the APP_KEY= line it fills first.
        fs::write(dir.join(".env"), "APP_NAME=blog\n").unwrap();
        let cfg = crate::Config::default();
        assert_eq!(
            run_command(&cfg, &site, "pkg-key-generate").unwrap(),
            "php artisan key:generate --ansi"
        );
        assert_eq!(
            fs::read_to_string(dir.join(".env")).unwrap(),
            "APP_NAME=blog\nAPP_KEY=\n"
        );
        // migrate's SQLite database is made first (it won't, without asking), never forced.
        assert!(run_command(&cfg, &site, "pkg-migrate").is_err());
        fs::create_dir(dir.join("database")).unwrap();
        assert_eq!(
            run_command(&cfg, &site, "pkg-migrate").unwrap(),
            "php artisan migrate --no-interaction --ansi"
        );
        assert_eq!(fs::read(dir.join("database/database.sqlite")).unwrap(), b"");
    }

    #[test]
    fn set_up_migrates_a_laravel_app_whose_sqlite_database_is_missing_or_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut site = crate::tests::site("blog", &dir.display().to_string(), Some("8.4"));
        site.kind = "laravel".into();
        let db = dir.join("database/database.sqlite");
        fs::create_dir(dir.join("database")).unwrap();
        // Laravel 11+'s .env.example, before it is copied: every step.
        let example =
            "APP_KEY=\nDB_CONNECTION=sqlite\n# DB_HOST=127.0.0.1\n# DB_DATABASE=laravel\n";
        fs::write(dir.join(".env.example"), example).unwrap();
        assert_eq!(setup(&site), ["env", "key", "database"]);
        fs::write(dir.join(".env"), "APP_KEY=base64:abc=\n").unwrap();
        for (env, database) in [
            ("DB_CONNECTION=sqlite\n", true),
            ("DB_CONNECTION=\"sqlite\" # local\n", true),
            // DB_DATABASE set, even empty: not the default file (empty opens the app folder).
            ("DB_CONNECTION=sqlite\nDB_DATABASE=\n", false),
            ("DB_CONNECTION=sqlite\nDB_DATABASE=\"\" # default\n", false),
            ("DB_CONNECTION=mysql\n", false),
            ("# DB_CONNECTION=sqlite\n", false),
            // A DB_URL is the database Laravel uses; an empty one isn't.
            (
                "DB_CONNECTION=sqlite\nDB_URL=sqlite:////abs/app.sqlite\n",
                false,
            ),
            ("DB_CONNECTION=sqlite\nDB_URL=\n", true),
            (
                "DB_CONNECTION=sqlite\nDB_DATABASE=/tmp/blog.sqlite\n",
                false,
            ),
            // The last line of a key is the one Laravel reads.
            ("DB_CONNECTION=sqlite\nDB_CONNECTION=mysql\n", false),
            ("DB_CONNECTION=mysql\nDB_CONNECTION=sqlite\n", true),
        ] {
            fs::write(dir.join(".env"), format!("APP_KEY=base64:abc=\n{env}")).unwrap();
            assert_eq!(setup(&site) == ["database"], database, "{env}");
        }
        // Touched but never migrated: still to do; migrated: done.
        fs::write(&db, "").unwrap();
        assert_eq!(setup(&site), ["database"]);
        fs::write(&db, "SQLite format 3\0").unwrap();
        assert!(setup(&site).is_empty());
        // No database folder: Set up couldn't make it there.
        fs::remove_dir_all(dir.join("database")).unwrap();
        assert!(setup(&site).is_empty());
    }

    #[test]
    fn your_global_package_comes_first_and_anvils_copy_after() {
        let root = std::env::temp_dir().join(format!("anvil-pkg-yours-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (h, v) in [("anvil", "2.0.4"), ("yours", "2.0.1")] {
            fs::create_dir_all(root.join(h).join("vendor/composer")).unwrap();
            fs::write(
                root.join(h).join("composer.json"),
                r#"{"require":{"laravel/forge-cli":"^2.0"}}"#,
            )
            .unwrap();
            fs::write(
                root.join(h).join("vendor/composer/installed.json"),
                format!(r#"{{"packages":[{{"name":"laravel/forge-cli","version":"v{v}"}}]}}"#),
            )
            .unwrap();
        }
        let got: Vec<(String, Option<String>, bool)> =
            globals(&root.join("anvil"), Some(&root.join("yours")))
                .into_iter()
                .map(|g| (g.name, g.version, g.yours))
                .collect();
        assert_eq!(
            got,
            [
                ("laravel/forge-cli".into(), Some("2.0.1".into()), true),
                ("laravel/forge-cli".into(), Some("2.0.4".into()), false),
            ]
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn globals_are_the_required_packages_then_the_offered_ones() {
        let dir = std::env::temp_dir().join(format!("anvil-pkg-globals-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // laravel/installer isn't offered (the Laravel CLI replaces it), but one installed is listed.
        assert_eq!(globals(&dir, None).len(), 1);
        fs::create_dir_all(dir.join("vendor/composer")).unwrap();
        fs::write(
            dir.join("composer.json"),
            r#"{"require":{"php":">=8.2","laravel/installer":"^5.11","psy/psysh":"^0.12"}}"#,
        )
        .unwrap();
        fs::write(
            dir.join("vendor/composer/installed.json"),
            r#"{"packages":[{"name":"laravel/installer","version":"v5.11.2"},{"name":"psy/psysh","version":"v0.12.4"}]}"#,
        )
        .unwrap();
        let got: Vec<(String, Option<String>)> = globals(&dir, None)
            .into_iter()
            .map(|g| (g.name, g.version))
            .collect();
        let v = |s: &str| Some(s.to_string());
        assert_eq!(
            got,
            [
                ("laravel/installer".into(), v("5.11.2")),
                ("psy/psysh".into(), v("0.12.4")),
                ("laravel/forge-cli".into(), None),
            ]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    fn osv_fixture(name: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/osv")
            .join(name);
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn osv_queries_of_cargo_and_go() {
        let lock = r#"
[[package]]
name = "anvil"
version = "0.1.0"

[[package]]
name = "time"
version = "0.1.43"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "forked"
version = "1.0.0"
source = "git+https://github.com/x/forked#abc"
"#;
        let q = |n: &str, v: &str, e| (n.to_string(), v.to_string(), e);
        assert_eq!(
            osv_cargo_queries(lock),
            vec![q("time", "0.1.43", "crates.io")]
        );
        let gomod = "module x\n\ngo 1.22\n\nrequire (\n\tgolang.org/x/text v0.3.0\n\tgithub.com/a/b v2.0.0+incompatible // indirect\n\tgithub.com/local/c v1.0.0\n)\n\nrequire github.com/d/e v1.2.3\n\nreplace github.com/local/c => ../c\n\nreplace (\n\tgithub.com/d/e v1.2.3 => github.com/fork/e v1.2.4\n)\n";
        assert_eq!(
            osv_go_queries(gomod),
            vec![
                q("golang.org/x/text", "v0.3.0", "Go"),
                q("github.com/a/b", "v2.0.0+incompatible", "Go"),
                q("github.com/d/e", "v1.2.3", "Go"),
            ]
        );
    }

    #[test]
    fn osv_answers_become_advisories() {
        let queries = vec![
            ("time".to_string(), "0.1.43".to_string(), "crates.io"),
            ("golang.org/x/text".to_string(), "v0.3.0".to_string(), "Go"),
            ("clean".to_string(), "1.0.0".to_string(), "Go"),
        ];
        let body = osv_body(&queries);
        assert_eq!(body["queries"][1]["package"]["ecosystem"], "Go");
        assert_eq!(body["queries"][1]["version"], "v0.3.0");
        let batch: Value = serde_json::from_str(&osv_fixture("querybatch.json")).unwrap();
        // GO-2022-1059 is an alias of the GHSA entry, so it is asked for too.
        assert_eq!(
            osv_ids(&batch),
            ["GHSA-69ch-w2m2-3vjp", "GO-2022-1059", "RUSTSEC-2020-0071"]
        );
        let vulns: HashMap<String, Value> = ["RUSTSEC-2020-0071", "GHSA-69ch-w2m2-3vjp"]
            .iter()
            .map(|id| {
                let text = osv_fixture(&format!("{id}.json"));
                (id.to_string(), serde_json::from_str(&text).unwrap())
            })
            .collect();
        let list = sorted(osv_advisories(&queries, &batch, &vulns));
        assert_eq!(
            list,
            vec![
                Advisory {
                    package: "golang.org/x/text".into(),
                    version: Some("v0.3.0".into()),
                    severity: "high".into(),
                    title: "golang.org/x/text/language Denial of service via crafted Accept-Language header".into(),
                    url: Some("https://nvd.nist.gov/vuln/detail/CVE-2022-32149".into()),
                    fixed: Some("0.3.8".into()),
                    cve: Some("CVE-2022-32149".into()),
                    range: Some("<0.3.8".into()),
                },
                Advisory {
                    package: "time".into(),
                    version: Some("0.1.43".into()),
                    severity: "unknown".into(),
                    title: "Potential segfault in the time crate".into(),
                    url: Some("https://rustsec.org/advisories/RUSTSEC-2020-0071.html".into()),
                    fixed: Some("0.2.0".into()),
                    cve: Some("CVE-2020-26235".into()),
                    range: Some("<0.2.0".into()),
                },
            ]
        );
    }

    /// Asks osv.dev for real: `cargo test live_osv -- --ignored`.
    #[test]
    #[ignore]
    fn live_osv_knows_time_0_1_43() {
        let dir = std::env::temp_dir().join(format!("anvil-osv-live-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let lock = "[[package]]\nname = \"time\"\nversion = \"0.1.43\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
        fs::write(dir.join("Cargo.lock"), lock).unwrap();
        let list = osv_audit(&dir, "cargo").unwrap();
        println!("{list:#?}");
        assert!(
            list.iter().any(|a| a.fixed.as_deref() == Some("0.2.23")
                && a.cve.as_deref() == Some("CVE-2020-26235"))
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn composer_phar_version_is_read_from_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let phar = dir.path().join("composer.phar");
        fs::write(
            &phar,
            b"\x00\xffbinary class Composer { const VERSION = '2.10.3'; const BRANCH = 'x'; }",
        )
        .unwrap();
        assert_eq!(phar_version(&phar).as_deref(), Some("2.10.3"));
        assert_eq!(
            composer_row(&phar).unwrap().version.as_deref(),
            Some("2.10.3")
        );
        fs::write(&phar, b"no version in here").unwrap();
        assert_eq!(phar_version(&phar), None);
        fs::remove_file(&phar).unwrap();
        assert_eq!(phar_version(&phar), None);
        assert_eq!(composer_row(&phar), None);
    }

    #[test]
    fn composer_latest_is_the_first_of_the_installed_majors_list_and_offered_only_when_newer() {
        // Composer 3 is stable: a 2.x install still gets its own major's newest.
        let v: Value = serde_json::from_str(
            r#"{"stable":[{"path":"/download/3.0.1/composer.phar","version":"3.0.1"}],
                "2":[{"path":"/download/2.11.3/composer.phar","version":"2.11.3"},
                {"path":"/download/2.2.33/composer.phar","version":"2.2.33","lts":true}],
                "1":[{"version":"1.10.28"}],"preview":[]}"#,
        )
        .unwrap();
        let latest = newest_of_major(&v, "2").unwrap();
        assert_eq!(latest, "2.11.3");
        assert_eq!(newest_of_major(&v, "1").as_deref(), Some("1.10.28"));
        assert_eq!(newest_of_major(&v, "4"), None);
        assert!(!composer_newer("2.10.3", "+2.11.3"));
        assert!(!composer_newer("2.10.3", "2.+11.3"));
        assert!(level("2.10.3", &latest).is_some());
        assert!(level("2.11.3", &latest).is_none());
        assert!(level("2.12.0", &latest).is_none());
        // Offered only for plain x.y.z within the same major.
        assert!(composer_newer("2.10.3", "2.11.3"));
        assert!(!composer_newer("2.11.3", "2.11.3"));
        assert!(!composer_newer("1.10.27", "2.11.3"));
        assert!(!composer_newer("2.12.0-RC1", "2.12.0"));
        assert!(!composer_newer("a1b2c3d4e5", "2.11.3"));
        assert!(!composer_newer("2.2.0", "2.11.3-rc1"));
        assert_eq!(newest_of_major(&serde_json::json!({"2": []}), "2"), None);
    }

    #[test]
    fn replacing_the_phar_swaps_it_whole_and_leaves_no_side_file() {
        let dir = tempfile::tempdir().unwrap();
        let (phar, new) = (dir.path().join("composer.phar"), dir.path().join("dl.phar"));
        fs::write(&phar, "old").unwrap();
        fs::write(&new, "new").unwrap();
        let sum = "11507a0e2f5e69d5dfa40a62a1bd7b6ee57e6bcd85c67c9b8431b36fff21c437";
        // Not what was published (another download overwrote it): refused, old one stays.
        assert!(replace_phar(&new, &phar, &"0".repeat(64)).is_err());
        assert_eq!(fs::read_to_string(&phar).unwrap(), "old");
        assert!(!phar.with_extension("phar.new").exists());
        fs::write(&new, "new").unwrap();
        replace_phar(&new, &phar, sum).unwrap();
        assert_eq!(fs::read_to_string(&phar).unwrap(), "new");
        assert!(!new.exists() && !phar.with_extension("phar.new").exists());
        // A download that vanished: the old one stays.
        assert!(replace_phar(&new, &phar, sum).is_err());
        assert_eq!(fs::read_to_string(&phar).unwrap(), "new");
        assert!(!phar.with_extension("phar.new").exists());
    }
}
