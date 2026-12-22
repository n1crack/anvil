//! Language toolchains for apps that run their own server: Node.js, Go, Rust,
//! .NET and Python. Each lives inside `~/.anvil` and is only put on PATH for the
//! apps Anvil runs, so system installs are never touched. Rust and Go are the
//! developer's own when they have one (`SYSTEM`), run as their terminal runs them.
//!
//! Python comes through uv, which installs Python versions and runs projects
//! with their dependencies, all inside Anvil's folder.

use crate::{download, fetch_text, fetch_tgz, home, platform, published_sum, replace_dir, run};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const RUNTIMES: [&str; 5] = ["node", "go", "rust", "dotnet", "python"];

/// The version id of the developer's own Rust or Go, as nvm and pyenv name theirs.
pub const SYSTEM: &str = "system";

/// uv, pinned with the SHA-256 its release publishes per platform.
const UV_VERSION: &str = "0.13.1";
const UV_SHA256: [(&str, &str); 4] = [
    (
        "aarch64-apple-darwin",
        "cfe454573412ff7380d15fc7dae5997ab53ffce72fce0a78e91ddbc84001acd2",
    ),
    (
        "x86_64-apple-darwin",
        "bb7b805bdcf3d0bc8c74ceb94569e6b3e8aa35bd492acdbb9d46bf46d9d4ff6b",
    ),
    (
        "aarch64-unknown-linux-gnu",
        "9041c73c99fdc5892cf128140beb354eca9231d502068cc36e6cb53a8e59ad14",
    ),
    (
        "x86_64-unknown-linux-gnu",
        "eadd9d27c134ab5ac1ffd4473b97a741407f3ea238288f03121fc4deddf90220",
    ),
];

/// llvm-mingw, the C compiler and linker Anvil's Rust builds with on Windows (its
/// `*-pc-windows-gnullvm` toolchain), so nothing from Visual Studio is needed. Pinned with
/// the SHA-256 GitHub lists for each release file.
const LLVM_MINGW: &str = "20261202";
const LLVM_MINGW_SHA256: [(&str, &str); 2] = [
    (
        "x86_64",
        "89853ceeae5863c9e69b13576d0da910b586aff5b250a3a4c2951cd71b497158",
    ),
    (
        "aarch64",
        "cd0f47fbc4ce22b9b584fc57e0b9a0107fca4230c462c26302415834fa880d0a",
    ),
];

/// llvm-mingw's Windows build for `arch` and its pinned checksum.
fn llvm_mingw_zip(arch: &str) -> Option<(String, &'static str)> {
    let (_, sum) = LLVM_MINGW_SHA256.iter().find(|(a, _)| *a == arch)?;
    let url = format!(
        "https://github.com/mstorsjo/llvm-mingw/releases/download/{LLVM_MINGW}/llvm-mingw-{LLVM_MINGW}-ucrt-{arch}.zip"
    );
    Some((url, sum))
}

fn llvm_mingw() -> PathBuf {
    root("rust").join("llvm-mingw")
}

#[derive(Serialize)]
pub struct RuntimeInfo {
    pub id: &'static str,
    pub name: &'static str,
    /// Versions installed in Anvil, newest first.
    pub installed: Vec<String>,
    /// Versions offered for install, newest first.
    pub available: Vec<String>,
    /// Installed versions apps are pinned to, with those apps (`crate::pinned_to`).
    pub pinned_by: std::collections::BTreeMap<String, Vec<String>>,
    /// Offered versions this Mac is too old for, with why.
    pub unsupported: std::collections::BTreeMap<String, String>,
    /// The developer's own Rust or Go, listed first in `installed` as `SYSTEM`.
    pub own: Option<Own>,
    /// Installed channels as the release they are now: Rust's "stable" → "1.92.0".
    pub resolved: std::collections::BTreeMap<String, String>,
}

/// The developer's own Rust or Go.
#[derive(Serialize)]
pub struct Own {
    /// `cargo --version`'s or `go env GOVERSION`'s, e.g. "1.91.0".
    pub version: Option<String>,
    /// The folder of its `cargo` or `go`.
    pub dir: String,
}

pub fn name(id: &str) -> &'static str {
    match id {
        "node" => "Node.js",
        "go" => "Go",
        "rust" => "Rust",
        "python" => "Python",
        _ => ".NET",
    }
}

pub(crate) fn root(id: &str) -> PathBuf {
    home().join("runtimes").join(id)
}

fn check(id: &str) -> Result<()> {
    if !RUNTIMES.contains(&id) {
        bail!("Unknown runtime {id}");
    }
    Ok(())
}

/// Sort version strings numerically, newest first ("22" > "9", "1.27.2" > "1.9").
fn newest_first(v: &mut [String]) {
    let key = |s: &String| -> Vec<u64> {
        s.split(|c: char| !c.is_ascii_digit())
            .filter_map(|p| p.parse().ok())
            .collect()
    };
    v.sort_by_key(|s| std::cmp::Reverse(key(s)));
}

fn subdirs(dir: &PathBuf) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir() && !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    newest_first(&mut v);
    v
}

/// The versions apps can run on: the developer's own Rust or Go first (`SYSTEM`), then
/// Anvil's, newest first.
pub fn installed(id: &str) -> Vec<String> {
    let anvils = match id {
        // rustup manages toolchains itself; one Anvil install serves every project.
        "rust" if cargo_bin().join(platform::exe("cargo")).exists() => vec!["stable".into()],
        "rust" => vec![],
        // All .NET SDKs share one folder and `dotnet` picks per project (global.json).
        "dotnet" => subdirs(&root("dotnet").join("sdk"))
            .into_iter()
            .map(|v| v.split('.').take(2).collect::<Vec<_>>().join("."))
            .fold(Vec::new(), |mut acc, v| {
                if !acc.contains(&v) {
                    acc.push(v);
                }
                acc
            }),
        // uv's folders: cpython-3.13.16-macos-aarch64-none (and a cpython-3.13-… link).
        "python" => subdirs(&root("python"))
            .into_iter()
            .filter_map(|d| {
                let v = d.strip_prefix("cpython-")?.split('-').next()?;
                Some(v.split('.').take(2).collect::<Vec<_>>().join("."))
            })
            .fold(Vec::new(), |mut acc, v| {
                if !acc.contains(&v) {
                    acc.push(v);
                }
                acc
            }),
        _ => subdirs(&root(id)),
    };
    let own = own_bin(id).map(|_| SYSTEM.to_string());
    own.into_iter().chain(anvils).collect()
}

/// The developer's own `cargo` or `go`, as their terminal finds it, never Anvil's; and the
/// folder an app's PATH gets first for it. Only a folder that holds just that toolchain
/// (a cargo home's bin, a Go's GOROOT/bin): a shared one, as Homebrew's /opt/homebrew/bin,
/// is on the PATH apps get already, after Anvil's folders; first, its node and php would
/// hide Anvil's.
pub fn own_bin(id: &str) -> Option<(PathBuf, Option<PathBuf>)> {
    let var = |k| std::env::var_os(k).map(PathBuf::from);
    let (cargo_home, rustup_home) = (var("CARGO_HOME"), var("RUSTUP_HOME"));
    own_bin_in(
        id,
        &crate::user_home(),
        cargo_home.as_deref(),
        rustup_home.as_deref(),
        &crate::env_path(),
    )
}

/// `own_bin` in `user`'s home with `cargo_home`, `rustup_home` and `path`. In the app, PATH
/// is the login shell's: it is merged into the app's own at start (app/src/main.rs `main`).
fn own_bin_in(
    id: &str,
    user: &Path,
    cargo_home: Option<&Path>,
    rustup_home: Option<&Path>,
    path: &str,
) -> Option<(PathBuf, Option<PathBuf>)> {
    let anvil = home();
    // Never Anvil's: an app Anvil runs has Anvil's toolchain first on its PATH and may have
    // Anvil's CARGO_HOME and RUSTUP_HOME; the shims are Anvil's.
    let anvils = |p: &Path| p.starts_with(&anvil);
    let path = path
        .split(platform::PATH_SEP)
        .filter(|d| !anvils(Path::new(d)))
        .collect::<Vec<_>>()
        .join(&platform::PATH_SEP.to_string());
    let exe = |p: PathBuf| {
        (!anvils(&p) && fs::metadata(&p).is_ok_and(|m| platform::is_executable(&p, &m)))
            .then_some(p)
    };
    match id {
        // rustup's place, then another cargo (Homebrew's).
        "rust" => {
            let home = |set: Option<&Path>, dir| {
                set.filter(|h| !anvils(h))
                    .map_or_else(|| user.join(dir), Path::to_path_buf)
            };
            let bin = home(cargo_home, ".cargo").join("bin");
            // rustup's cargo runs nothing without a toolchain, and outside a project with
            // rust-toolchain.toml nothing without a default one (`rustup default`).
            let rustup = home(rustup_home, ".rustup");
            let runs = |c: &PathBuf| {
                if !c.with_file_name(platform::exe("rustup")).exists() {
                    return true;
                }
                let settings = fs::read_to_string(rustup.join("settings.toml")).ok();
                let settings = settings.and_then(|t| toml::from_str::<toml::Table>(&t).ok());
                settings.is_some_and(|t| t.get("default_toolchain").is_some_and(|v| v.is_str()))
                    && fs::read_dir(rustup.join("toolchains")).is_ok_and(|mut d| d.next().is_some())
            };
            exe(bin.join(platform::exe("cargo")))
                .filter(runs)
                .map(|c| (c, Some(bin)))
                .or_else(|| which("cargo", &path).filter(runs).map(|c| (c, None)))
        }
        // go.dev's installer, Homebrew on Apple silicon and on Intel.
        "go" => {
            let go = which("go", &path).or_else(|| {
                [
                    "/usr/local/go/bin/go",
                    "/opt/homebrew/bin/go",
                    "/usr/local/bin/go",
                ]
                .into_iter()
                .find_map(|p| exe(p.into()))
            })?;
            // A Go release's GOROOT/bin holds go and gofmt alone; Homebrew's go links into one.
            let real = platform::canonicalize(&go).unwrap_or_else(|_| go.clone());
            let bin = real.parent().filter(|b| {
                b.parent()
                    .is_some_and(|root| root.join("pkg").join("tool").is_dir())
            });
            (!anvils(&real)).then(|| (go, bin.map(Path::to_path_buf)))
        }
        _ => None,
    }
}

/// An app pinned to the developer's own Rust or Go after it's gone: refused, saying so,
/// rather than run with another one or none.
pub fn check_own(id: &str, version: &str) -> Result<()> {
    if version == SYSTEM && own_bin(id).is_none() {
        bail!(
            "Your own {0} isn't found anymore — pick a version in Settings › {0}",
            name(id)
        );
    }
    Ok(())
}

/// The developer's own Rust or Go with its version, asked once per program unless `fresh`
/// (Settings asks again: after `rustup update` the same cargo says another). Only Settings,
/// the Overview, the CLI and MCP show it. The question never downloads a toolchain
/// (rustup's auto-install, Go's toolchain switch).
pub fn own(id: &str, fresh: bool) -> Option<Own> {
    let (bin, _) = own_bin(id)?;
    let dir = bin.parent()?.display().to_string();
    let version = version_of(id, &bin, Vec::new(), fresh);
    Some(Own { version, dir })
}

/// What a `cargo` or `go` says it is ("1.91.0"), asked once per program unless `fresh`.
fn version_of(id: &str, bin: &Path, env: Vec<(String, String)>, fresh: bool) -> Option<String> {
    static SEEN: std::sync::Mutex<std::collections::BTreeMap<PathBuf, Option<String>>> =
        std::sync::Mutex::new(std::collections::BTreeMap::new());
    // Homebrew's go resolves into its Cellar folder, which an upgrade changes.
    let key = platform::canonicalize(bin).unwrap_or_else(|_| bin.to_path_buf());
    let seen = (!fresh)
        .then(|| crate::lock(&SEEN).get(&key).cloned())
        .flatten();
    seen.unwrap_or_else(|| {
        let mut cmd = platform::command(bin);
        cmd.envs(env);
        if id == "rust" {
            cmd.arg("--version").env("RUSTUP_AUTO_INSTALL", "0");
        } else {
            cmd.args(["env", "GOVERSION"]).env("GOTOOLCHAIN", "local");
        }
        // "cargo 1.91.0 (ea2d97820 2025-10-10)", "go1.26.0"
        let out = crate::output_within(
            cmd.current_dir(std::env::temp_dir()),
            std::time::Duration::from_secs(5),
        );
        let v = out
            .as_deref()
            .and_then(|o| o.split_whitespace().nth(usize::from(id == "rust")))
            .map(|w| w.trim_start_matches("go").to_string())
            .filter(|v| v.starts_with(|c: char| c.is_ascii_digit()));
        crate::lock(&SEEN).insert(key, v.clone());
        v
    })
}

/// A version as people read it: "Go 1.27.2", "Rust (your own, 1.91.0)".
pub fn label(id: &str, version: &str) -> String {
    if version != SYSTEM {
        return format!("{} {version}", name(id));
    }
    let v = own(id, false).and_then(|o| o.version);
    format!(
        "{} (your own{})",
        name(id),
        v.map(|v| format!(", {v}")).unwrap_or_default()
    )
}

/// What can be installed. Node majors and Go releases come from the official indexes.
pub fn available(id: &str) -> Result<Vec<String>> {
    Ok(match id {
        "node" => {
            let list: Vec<serde_json::Value> =
                crate::fetch_json("https://nodejs.org/dist/index.json")?;
            let mut majors: Vec<String> = Vec::new();
            for v in list.iter().filter_map(|v| v["version"].as_str()) {
                let major = v.trim_start_matches('v').split('.').next().unwrap_or("");
                if major.parse::<u32>().is_ok_and(|m| m >= 18) && !majors.iter().any(|m| m == major)
                {
                    majors.push(major.into());
                }
            }
            majors
        }
        "go" => {
            let list: Vec<serde_json::Value> = crate::fetch_json("https://go.dev/dl/?mode=json")?;
            list.iter()
                .filter_map(|v| v["version"].as_str())
                .map(|v| v.trim_start_matches("go").to_string())
                .collect()
        }
        "rust" => vec!["stable".into()],
        "python" => ["3.14", "3.13", "3.12", "3.11"].map(String::from).to_vec(),
        _ => vec!["10.0".into(), "9.0".into(), "8.0".into()],
    })
}

/// The newest Node.js major with a long-term support release that runs on this Mac,
/// from the official index.
pub fn node_lts() -> Result<String> {
    let list: Vec<serde_json::Value> = crate::fetch_json("https://nodejs.org/dist/index.json")?;
    newest_lts(&list).context("nodejs.org lists no LTS release")
}

/// The index is newest first; `lts` is false or the line's name.
fn newest_lts(list: &[serde_json::Value]) -> Option<String> {
    list.iter()
        .filter(|v| v["lts"].is_string())
        .filter_map(|v| v["version"].as_str())
        .filter_map(|v| v.trim_start_matches('v').split('.').next())
        .find(|m| {
            m.parse::<u32>().is_ok()
                && crate::platform::needs_newer_macos("Node.js", "node", m).is_none()
        })
        .map(String::from)
}

fn uv() -> PathBuf {
    root("uv").join("uv")
}

/// uv itself, downloaded once and checked against its pinned checksum.
fn ensure_uv(mac: bool, arm: bool) -> Result<()> {
    // A newer pinned uv replaces an older one.
    let marker = root("uv").join("VERSION");
    if uv().exists() && fs::read_to_string(&marker).is_ok_and(|v| v.trim() == UV_VERSION) {
        return Ok(());
    }
    let target = match (mac, arm) {
        (true, true) => "aarch64-apple-darwin",
        (true, false) => "x86_64-apple-darwin",
        (false, true) => "aarch64-unknown-linux-gnu",
        (false, false) => "x86_64-unknown-linux-gnu",
    };
    let sum = UV_SHA256
        .iter()
        .find(|(t, _)| *t == target)
        .map(|(_, s)| *s)
        .with_context(|| format!("No pinned checksum for uv on {target}"))?;
    replace_dir(&root("uv"), |d| {
        fetch_tgz(
            &format!(
                "https://github.com/astral-sh/uv/releases/download/{UV_VERSION}/uv-{target}.tar.gz"
            ),
            d,
            true,
            Some(sum),
        )?;
        Ok(fs::write(d.join("VERSION"), UV_VERSION)?)
    })
}

/// Where a Node.js version's programs are: `bin`, or on Windows the folder itself
/// (node.exe, npm.cmd).
pub fn node_bin(version: &str) -> PathBuf {
    let dir = root("node").join(version);
    if cfg!(windows) { dir } else { dir.join("bin") }
}

fn cargo_bin() -> PathBuf {
    root("rust").join("cargo").join("bin")
}

/// Install `version` (a Node major like "22", a Go release like "1.27.2",
/// "stable" for Rust, a .NET channel like "10.0").
pub fn install(id: &str, version: &str) -> Result<()> {
    check(id)?;
    // `SYSTEM` is the developer's own: never installed over.
    if version.is_empty()
        || version.contains(['/', '\\'])
        || version.starts_with('.')
        || version == SYSTEM
    {
        bail!("Invalid version {version}");
    }
    let (_, caddy_plat) = platform()?;
    let mac = caddy_plat.starts_with("mac");
    let arm = caddy_plat.ends_with("arm64");
    let windows = cfg!(windows);
    // ponytail: uv needs a pinned Windows checksum.
    if windows && id == "python" {
        bail!("{} isn't available on Windows yet", name(id));
    }
    // Windows downloads are zips, which Windows' tar unpacks too (`fetch_tgz`).
    let archive = if windows { "zip" } else { "tar.gz" };
    if let Some(why) = crate::platform::needs_newer_macos(name(id), id, version) {
        bail!(why);
    }
    match id {
        "node" => {
            let list: Vec<serde_json::Value> =
                crate::fetch_json("https://nodejs.org/dist/index.json")?;
            let full = list
                .iter()
                .filter_map(|v| v["version"].as_str())
                .find(|v| v.trim_start_matches('v').split('.').next() == Some(version))
                .with_context(|| format!("No Node.js {version} release"))?;
            let os = if windows {
                "win"
            } else if mac {
                "darwin"
            } else {
                "linux"
            };
            let arch = if arm { "arm64" } else { "x64" };
            let base = format!("https://nodejs.org/dist/{full}/");
            let file = format!("node-{full}-{os}-{arch}.{archive}");
            let sum = published_sum(&format!("{base}SHASUMS256.txt"), &file)?;
            replace_dir(&root("node").join(version), |d| {
                fetch_tgz(&format!("{base}{file}"), d, true, Some(&sum))
            })
        }
        "go" => {
            let os = if windows {
                "windows"
            } else if mac {
                "darwin"
            } else {
                "linux"
            };
            let arch = if arm { "arm64" } else { "amd64" };
            let file = format!("go{version}.{os}-{arch}.{archive}");
            let list: Vec<serde_json::Value> =
                serde_json::from_str(&fetch_text("https://go.dev/dl/?mode=json&include=all")?)?;
            let sum = list
                .iter()
                .filter_map(|r| r["files"].as_array())
                .flatten()
                .find(|f| f["filename"] == file.as_str())
                .and_then(|f| f["sha256"].as_str())
                .with_context(|| format!("go.dev lists no checksum for {file}"))?
                .to_string();
            replace_dir(&root("go").join(version), |d| {
                fetch_tgz(&format!("https://go.dev/dl/{file}"), d, true, Some(&sum))
            })
        }
        // uv downloads Python (python-build-standalone) and checks it against
        // the checksums built into uv.
        "python" => {
            // 3.13 style only: anything else would reach uv as a flag or another interpreter.
            let mut parts = version.split('.');
            let ok = matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), None)
                if !a.is_empty() && !b.is_empty() && a.chars().chain(b.chars()).all(|c| c.is_ascii_digit()));
            if !ok {
                bail!("Python versions look like 3.13");
            }
            ensure_uv(mac, arm)?;
            run(crate::platform::command(uv())
                .args(["python", "install", version])
                .envs(env("python", version)))
        }
        // rustup's own installer for Windows, with the gnullvm toolchain as the host: it links
        // with llvm-mingw, installed first beside it, where the msvc one needs Visual Studio.
        "rust" if windows => {
            let arch = if arm { "aarch64" } else { "x86_64" };
            let (zip, sum) = llvm_mingw_zip(arch)
                .with_context(|| format!("No pinned checksum for llvm-mingw on {arch}"))?;
            replace_dir(&llvm_mingw(), |d| fetch_tgz(&zip, d, true, Some(sum)))?;
            let url = format!(
                "https://static.rust-lang.org/rustup/dist/{arch}-pc-windows-msvc/rustup-init.exe"
            );
            let sum = published_sum(&format!("{url}.sha256"), "rustup-init.exe")?;
            let init = download(&url, Some(&sum))?;
            let host = format!("{arch}-pc-windows-gnullvm");
            let ran = run(crate::platform::command(&init)
                .args(["-y", "--no-modify-path", "--profile", "minimal"])
                .args(["--default-toolchain", version, "--default-host", &host])
                .envs(env("rust", version)));
            // Windows holds a program for a moment after it exits (about 200 ms in a test VM).
            for _ in 0..20 {
                if fs::remove_file(&init).is_ok() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            ran
        }
        "rust" => {
            let target = match (mac, arm) {
                (true, true) => "aarch64-apple-darwin",
                (true, false) => "x86_64-apple-darwin",
                (false, true) => "aarch64-unknown-linux-gnu",
                (false, false) => "x86_64-unknown-linux-gnu",
            };
            let url = format!("https://static.rust-lang.org/rustup/dist/{target}/rustup-init");
            let sum = published_sum(&format!("{url}.sha256"), "rustup-init")?;
            let init = download(&url, Some(&sum))?;
            run(crate::platform::command("chmod").arg("+x").arg(&init))?;
            run(crate::platform::command(&init)
                .args(["-y", "--no-modify-path", "--profile", "minimal"])
                .args(["--default-toolchain", version])
                .envs(env("rust", version)))?;
            let _ = fs::remove_file(init);
            Ok(())
        }
        _ => {
            // The SDK archive from Microsoft's release list, which carries its SHA-512.
            // (dotnet-install.sh has no published checksum and would run as a script.)
            let meta: serde_json::Value = serde_json::from_str(&fetch_text(&format!(
                "https://builds.dotnet.microsoft.com/dotnet/release-metadata/{version}/releases.json"
            ))?)
            .with_context(|| format!("No .NET {version} release list"))?;
            let latest = meta["latest-sdk"]
                .as_str()
                .with_context(|| format!("No .NET {version} SDK"))?;
            let rid = match (mac, arm) {
                _ if windows && arm => "win-arm64",
                _ if windows => "win-x64",
                (true, true) => "osx-arm64",
                (true, false) => "osx-x64",
                (false, true) => "linux-arm64",
                (false, false) => "linux-x64",
            };
            let name = format!("dotnet-sdk-{rid}.{archive}");
            let file = sdk_file(&meta, latest, &name)
                .with_context(|| format!("No {name} for .NET SDK {latest}"))?;
            // Unpack aside, then move in what isn't there yet: an interrupted
            // install leaves no half SDK, and other channels' files stay as they are.
            let tmp = home().join("build").join("dotnet-sdk");
            let _ = fs::remove_dir_all(&tmp);
            let mut channels = installed("dotnet");
            channels.push(version.to_string());
            newest_first(&mut channels);
            let ok = fetch_tgz(&file.0, &tmp, false, Some(&file.1))
                .and_then(|_| merge_new(&tmp, &root("dotnet"), channels[0] == version));
            let _ = fs::remove_dir_all(&tmp);
            ok
        }
    }
}

/// Move what `src` has and `dst` lacks into `dst`, folder by folder; files
/// at the top (the `dotnet` host, licences) are replaced only by the newest
/// channel. `sdk` goes last, so a found SDK always has its runtime.
fn merge_new(src: &Path, dst: &Path, newest: bool) -> Result<()> {
    fs::create_dir_all(dst)?;
    let mut entries: Vec<_> = fs::read_dir(src)?.flatten().map(|e| e.path()).collect();
    entries.sort_by_key(|p| p.file_name().is_some_and(|n| n == "sdk"));
    for from in entries {
        let to = dst.join(from.file_name().context("no file name")?);
        let dir = from.is_dir();
        if to.symlink_metadata().is_err() || (newest && !dir) {
            fs::rename(&from, &to)?;
        } else if dir && to.is_dir() {
            merge_new(&from, &to, false)?;
        }
    }
    Ok(())
}

/// URL and SHA-512 of `name` for SDK `version` in a .NET releases.json. Only
/// Microsoft's download host is accepted.
fn sdk_file(meta: &serde_json::Value, version: &str, name: &str) -> Option<(String, String)> {
    let releases = meta["releases"].as_array()?;
    let sdk = releases
        .iter()
        .flat_map(|r| {
            r["sdks"]
                .as_array()
                .cloned()
                .unwrap_or_else(|| vec![r["sdk"].clone()])
        })
        .find(|s| s["version"] == version)?;
    let file = sdk["files"]
        .as_array()?
        .iter()
        .find(|f| f["name"] == name)?;
    let url = file["url"].as_str()?;
    let hash = file["hash"].as_str()?;
    (url.starts_with("https://builds.dotnet.microsoft.com/") && hash.len() == 128)
        .then(|| (url.to_string(), hash.to_string()))
}

pub fn uninstall(id: &str, version: &str) -> Result<()> {
    check(id)?;
    // Only a version that is actually installed: the name becomes a path to delete.
    if version == SYSTEM {
        bail!("Your own {} isn't Anvil's to remove", name(id));
    }
    if !installed(id).iter().any(|v| v == version) {
        bail!("{} {version} is not installed", name(id));
    }
    match id {
        "rust" => fs::remove_dir_all(root("rust")),
        "python" => {
            return run(crate::platform::command(uv())
                .args(["python", "uninstall", version])
                .envs(env("python", version)));
        }
        "dotnet" => {
            // SDK folders are full versions (10.0.402); remove those of this channel.
            let sdk = root("dotnet").join("sdk");
            for v in subdirs(&sdk) {
                if v.starts_with(&format!("{version}.")) {
                    fs::remove_dir_all(sdk.join(v))?;
                }
            }
            Ok(())
        }
        _ => fs::remove_dir_all(root(id).join(version)),
    }
    .with_context(|| format!("{} {version} is not installed", name(id)))
}

/// Only a panic prints its backtrace, without a restart with a changed command:
/// `RUST_LIB_BACKTRACE=0` keeps anyhow's and eyre's errors from capturing one each. What
/// Anvil itself has set stands (the CLI, or the app started from a terminal; the app
/// started from Finder doesn't have the shell's variables). An app's own `.env` value
/// doesn't override this: dotenv leaves a variable that is set alone.
fn backtrace(id: &str) -> Vec<(String, String)> {
    let unset = |k| std::env::var_os(k).is_none();
    if id != "rust" || !unset("RUST_BACKTRACE") {
        return vec![];
    }
    let mut e = vec![("RUST_BACKTRACE".to_string(), "1".to_string())];
    if unset("RUST_LIB_BACKTRACE") {
        e.push(("RUST_LIB_BACKTRACE".into(), "0".into()));
    }
    e
}

/// Environment that puts one runtime version first on PATH and keeps its
/// caches inside Anvil.
pub fn env(id: &str, version: &str) -> Vec<(String, String)> {
    // The developer's own Rust or Go runs as in their terminal: none of Anvil's folders, so
    // rust-toolchain.toml, ~/.cargo/config.toml and go.mod's toolchain line work as there;
    // its folder first on PATH only when it holds just that toolchain (`own_bin`).
    if version == SYSTEM {
        let first = own_bin(id).and_then(|(_, first)| first);
        let mut e: Vec<_> = first
            .map(|d| ("PATH".into(), crate::prepend_path(&d, &crate::env_path())))
            .into_iter()
            .collect();
        e.extend(backtrace(id));
        return e;
    }
    let path = crate::env_path();
    let d = |p: PathBuf| p.display().to_string();
    let mut e: Vec<(String, String)> = Vec::new();
    let cache = home().join("cache");
    let bin = match id {
        "node" => {
            e.push(("npm_config_cache".into(), d(cache.join("npm"))));
            // Native modules: node-gyp keeps Node headers in ~/Library/Caches/node-gyp otherwise.
            // npm 11 warns about npm_config_devdir ("Unknown env config"); node-gyp also
            // reads its options from npm_package_config_node_gyp_*, which npm leaves alone.
            e.push((
                "npm_package_config_node_gyp_devdir".into(),
                d(cache.join("node-gyp")),
            ));
            // giget (Nuxt's templates) and yarn use ~/.cache, pnpm ~/.local/state,
            // unless the user points them elsewhere; their choice stands.
            for (var, dir) in [("XDG_CACHE_HOME", "xdg"), ("XDG_STATE_HOME", "xdg-state")] {
                if std::env::var_os(var).is_none() {
                    e.push((var.into(), d(cache.join(dir))));
                }
            }
            e.push(("COREPACK_HOME".into(), d(cache.join("corepack"))));
            // Their telemetry keeps consent and ids in the user's home folder.
            e.push(("NEXT_TELEMETRY_DISABLED".into(), "1".into()));
            e.push(("NUXT_TELEMETRY_DISABLED".into(), "1".into()));
            // Windows: Node trusts its own list, not Windows' Root store, which holds
            // Anvil's certificate authority: it reads that store with NODE_USE_SYSTEM_CA
            // (Node 22.15, 23.8 and later), and Anvil's CA alone, before those, from
            // NODE_EXTRA_CA_CERTS. The user's own settings stand.
            if cfg!(windows) {
                if std::env::var_os("NODE_USE_SYSTEM_CA").is_none() {
                    e.push(("NODE_USE_SYSTEM_CA".into(), "1".into()));
                }
                let ca = crate::root_cert();
                if std::env::var_os("NODE_EXTRA_CA_CERTS").is_none() && ca.exists() {
                    e.push(("NODE_EXTRA_CA_CERTS".into(), d(ca)));
                }
            }
            node_bin(version)
        }
        "go" => {
            let goroot = root("go").join(version);
            e.push(("GOROOT".into(), d(goroot.clone())));
            e.push(("GOPATH".into(), d(cache.join("go"))));
            e.push(("GOCACHE".into(), d(cache.join("go-build"))));
            // No GOTOOLCHAIN: Go's own default (or the user's `go env -w`), so a go.mod that
            // needs a newer Go gets it downloaded into GOPATH instead of failing to build.
            goroot.join("bin")
        }
        "python" => {
            // Every uv folder in Anvil's; only Pythons uv installed, never the system's.
            for (k, v) in [
                ("UV_PYTHON_INSTALL_DIR", root("python")),
                ("UV_CACHE_DIR", cache.join("uv")),
                ("UV_PYTHON_CACHE_DIR", cache.join("uv-python")),
                ("UV_TOOL_DIR", cache.join("uv-tools")),
                ("UV_TOOL_BIN_DIR", cache.join("uv-tools").join("bin")),
                ("UV_PYTHON_BIN_DIR", cache.join("uv-python-bin")),
            ] {
                e.push((k.into(), d(v)));
            }
            e.push(("UV_MANAGED_PYTHON".into(), "1".into()));
            // Languages are installed only when asked for (Settings, under Languages),
            // never by uv on its own because a project wants another version.
            e.push(("UV_PYTHON_DOWNLOADS".into(), "manual".into()));
            e.push(("UV_PYTHON_INSTALL_BIN".into(), "0".into()));
            e.push(("UV_PYTHON".into(), version.into()));
            root("uv")
        }
        "rust" => {
            e.push(("RUSTUP_HOME".into(), d(root("rust").join("rustup"))));
            e.push(("CARGO_HOME".into(), d(root("rust").join("cargo"))));
            e.extend(backtrace(id));
            cargo_bin()
        }
        _ => {
            e.push(("DOTNET_ROOT".into(), d(root("dotnet"))));
            e.push(("DOTNET_CLI_TELEMETRY_OPTOUT".into(), "1".into()));
            e.push(("DOTNET_NOLOGO".into(), "1".into()));
            // The CLI otherwise writes first-run files to ~/.dotnet and packages to ~/.nuget.
            e.push(("DOTNET_CLI_HOME".into(), d(cache.join("dotnet"))));
            e.push(("NUGET_PACKAGES".into(), d(cache.join("nuget"))));
            root("dotnet")
        }
    };
    // Node apps also find the package managers installed from Settings; Rust on Windows
    // finds llvm-mingw's clang, which links and builds C for crates like ring.
    let path = match id {
        "node" => with_pms(&path),
        "rust" if cfg!(windows) => crate::prepend_path(&llvm_mingw().join("bin"), &path),
        _ => path,
    };
    e.push(("PATH".into(), crate::prepend_path(&bin, &path)));
    e
}

/// `info` of each of `RUNTIMES`, their version lists (`available`, from the network)
/// fetched side by side: one after another they took as long as all of them together.
pub fn infos(with_available: bool) -> Vec<RuntimeInfo> {
    std::thread::scope(|s| {
        let each: Vec<_> = RUNTIMES
            .map(|id| s.spawn(move || info(id, with_available)))
            .into_iter()
            .collect();
        each.into_iter()
            .map(|h| h.join().expect("runtime info"))
            .collect()
    })
}

pub fn info(id: &'static str, with_available: bool) -> RuntimeInfo {
    let available = if with_available {
        available(id).unwrap_or_default()
    } else {
        vec![]
    };
    let unsupported = available
        .iter()
        .filter_map(|v| {
            Some((
                v.clone(),
                crate::platform::needs_newer_macos(name(id), id, v)?,
            ))
        })
        .collect();
    let installed = installed(id);
    let cargo = cargo_bin().join(platform::exe("cargo"));
    let resolved = installed
        .iter()
        .filter(|v| id == "rust" && *v == "stable")
        .filter_map(|v| Some((v.clone(), version_of(id, &cargo, env(id, v), true)?)))
        .collect();
    RuntimeInfo {
        id,
        name: name(id),
        installed,
        available,
        pinned_by: Default::default(),
        unsupported,
        own: own(id, true),
        resolved,
    }
}

/// Where Anvil puts the package managers it installs: pnpm and yarn as npm
/// globals (`<pm>/bin`), bun as its standalone binary (`<bun>/bin`).
fn pm_dirs() -> [PathBuf; 2] {
    [pm_bin(&root("pm")), root("bun").join("bin")]
}

/// Where `npm install -g --prefix <pm>` puts its commands: `bin` on Unix, the prefix
/// itself on Windows.
fn pm_bin(pm: &Path) -> PathBuf {
    if cfg!(windows) {
        pm.to_path_buf()
    } else {
        pm.join("bin")
    }
}

/// `path` with Anvil's package managers in front, and Anvil's pnpm last: a pnpm of the
/// user's comes first, their choice stands.
pub fn with_pms(path: &str) -> String {
    let [pm, bun] = pm_dirs();
    let path = crate::prepend_path(&pm, &crate::prepend_path(&bun, path));
    format!("{path}{}{}", platform::PATH_SEP, pnpm_dir().display())
}

/// pnpm, pinned: its standalone build, a native program that needs no Node.js (Corepack
/// isn't bundled with Node.js 25 and later). A newer pin replaces the older (`ensure_pnpm`).
pub const PNPM: &str = "12.14.0";
/// GitHub's SHA-256 of each release asset, confirmed by hashing the downloads.
const PNPM_ASSETS: [(&str, &str, &str); 5] = [
    (
        "macos-aarch64",
        "pnpm-darwin-arm64.tar.gz",
        "50f48e0e17508952790a3fbf58fcf14f3b82efa5f594ca04ad904e29aaf854b0",
    ),
    (
        "macos-x86_64",
        "pnpm-darwin-x64.tar.gz",
        "2c412e07382049b4edb04fa6da78f3d4ef7810b75853c80544dcfb7c0ed79880",
    ),
    (
        "linux-aarch64",
        "pnpm-linux-arm64.tar.gz",
        "cfc780b9e690549e6633e1045fb1fb6ef84e390711e2099e6ccbae91c32456ea",
    ),
    (
        "linux-x86_64",
        "pnpm-linux-x64.tar.gz",
        "3910c3852136bed5bc1511b9137a45fd4357ed6b3970d9d08893641e9005867e",
    ),
    (
        "windows-x86_64",
        "pnpm-win32-x64.zip",
        "6f0f38e917c8ce76ef31db528c357e2bfa354a1bcb16464e3cdec39e6530d784",
    ),
];

fn pnpm_dir() -> PathBuf {
    root("pnpm").join(PNPM)
}

/// The release asset and its digest for `os`-`arch` (Rust's names).
fn pnpm_asset(os: &str, arch: &str) -> Result<(&'static str, &'static str)> {
    let target = format!("{os}-{arch}");
    PNPM_ASSETS
        .iter()
        .find(|(t, _, _)| *t == target)
        .map(|(_, file, sum)| (*file, *sum))
        .with_context(|| format!("Anvil has no pnpm for {target}: install pnpm yourself"))
}

/// Download the pinned pnpm once, checked against its digest, and drop older pins.
/// The archive is the program and its `dist` folder (node-gyp), kept side by side.
pub fn ensure_pnpm() -> Result<PathBuf> {
    let dir = pnpm_dir();
    let bin = dir.join(platform::exe("pnpm"));
    if !bin.exists() {
        let (file, sum) = pnpm_asset(std::env::consts::OS, std::env::consts::ARCH)?;
        let url = format!("https://github.com/pnpm/pnpm/releases/download/v{PNPM}/{file}");
        replace_dir(&dir, |d| fetch_tgz(&url, d, false, Some(sum)))?;
    }
    for old in subdirs(&root("pnpm")).into_iter().filter(|v| v != PNPM) {
        let _ = fs::remove_dir_all(root("pnpm").join(old));
    }
    Ok(bin)
}

/// Anvil's pnpm downloaded when nothing on `env`'s PATH is a pnpm, so a command run with
/// it finds one. Only for commands that use pnpm.
pub fn pnpm_ready(env: &[(String, String)]) -> Result<()> {
    let path = env
        .iter()
        .rev()
        .find(|(k, _)| k == "PATH")
        .map_or_else(crate::env_path, |(_, v)| v.clone());
    // The shim isn't a pnpm: it runs the one this finds.
    if which("pnpm", &without_shims(&path)).is_none() {
        ensure_pnpm()?;
    }
    Ok(())
}

/// One package manager as found on a PATH.
#[derive(Serialize)]
pub struct Found {
    pub version: Option<String>,
    pub path: String,
    /// "Anvil", "Homebrew", "Vite+", "Corepack", "Bundled with Node.js 24",
    /// "Homebrew (Node.js 26)" or "System".
    pub source: String,
}

/// npm, pnpm, yarn or bun, for the apps Anvil runs and for a terminal.
#[derive(Serialize)]
pub struct PackageManager {
    pub name: &'static str,
    /// On the PATH apps get: the newest Anvil Node.js and Anvil's package
    /// managers first, then the login shell's.
    pub apps: Option<Found>,
    /// On the login shell's PATH alone; `None` when it is the same program.
    pub terminal: Option<Found>,
    /// Both find the same program.
    pub same: bool,
    /// Installed by Anvil, so Settings can uninstall it.
    pub anvil: bool,
}

/// The first `name` on `path`, its resolved file, and its `--version` run
/// with `envs`. Corepack may not download anything here.
fn find(name: &str, path: &str, envs: &[(String, String)]) -> Option<(Found, PathBuf)> {
    let bin = which(name, path)?;
    let version = crate::output_within(
        crate::platform::command(&bin)
            .arg("--version")
            .envs(envs.iter().cloned())
            .env("PATH", path)
            .env("COREPACK_ENABLE_NETWORK", "0")
            .env("COREPACK_ENABLE_DOWNLOAD_PROMPT", "0")
            .current_dir(std::env::temp_dir()),
        std::time::Duration::from_secs(3),
    )
    .and_then(|o| {
        o.lines()
            .next()
            .map(|l| l.trim().trim_start_matches('v').to_string())
    })
    .filter(|v| !v.is_empty());
    let real = crate::platform::canonicalize(&bin).unwrap_or_else(|_| bin.clone());
    let user = crate::user_home();
    let source = source_of(&real, &home(), &user);
    Some((
        Found {
            version,
            path: bin.display().to_string(),
            source,
        },
        real,
    ))
}

/// The env of an app with no Node.js of its own: the newest Anvil Node.js, else Anvil's
/// package managers in front.
pub fn apps_env() -> Vec<(String, String)> {
    match installed("node").first() {
        Some(v) => env("node", v),
        None => vec![("PATH".into(), with_pms(&crate::env_path()))],
    }
}

/// npm, pnpm, yarn and bun as an app sees them (the newest Anvil Node.js) and
/// as a terminal does (the login shell's PATH, without Anvil's runtimes).
pub fn package_managers() -> Vec<PackageManager> {
    let base = crate::env_path();
    let apps_env = apps_env();
    let apps_path = without_shims(
        &apps_env
            .iter()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| v.clone())
            .unwrap_or_default(),
    );
    let login_raw = crate::login_path().unwrap_or(base);
    let login = without_shims(&login_raw);
    let shims = home().join("shims");
    let mine = [root("pm"), root("bun"), root("pnpm")];
    let real = |b: PathBuf| crate::platform::canonicalize(&b).unwrap_or(b);
    // Each `--version` on a thread of its own: one after another, a shim that answers
    // nothing for `find`'s 3 s held up the rest (two of them took 6 s on one Mac).
    std::thread::scope(|s| {
        let each: Vec<_> = ["npm", "pnpm", "yarn", "bun"]
            .map(|name| {
                let (apps_path, apps_env, login, login_raw) =
                    (&apps_path, &apps_env, &login, &login_raw);
                let (shims, mine) = (&shims, &mine);
                s.spawn(move || {
                    let apps_real = which(name, apps_path).map(real);
                    // A terminal that runs Anvil's shim first gets what apps get.
                    let shimmed =
                        which(name, login_raw).is_some_and(|b| b.parent() == Some(&**shims));
                    let term_real = which(name, login).map(real);
                    let same = apps_real.is_some()
                        && (shimmed || (term_real.is_some() && term_real == apps_real));
                    let terminal = (!same).then(|| s.spawn(move || find(name, login, &[])));
                    PackageManager {
                        name,
                        anvil: apps_real.is_some_and(|r| mine.iter().any(|d| r.starts_with(d))),
                        apps: find(name, apps_path, apps_env).map(|(f, _)| f),
                        terminal: terminal
                            .and_then(|t| t.join().expect("package manager"))
                            .map(|(f, _)| f),
                        same,
                    }
                })
            })
            .into_iter()
            .collect();
        each.into_iter()
            .map(|t| t.join().expect("package manager"))
            .collect()
    })
}

/// The first executable `name` in a PATH string. On Windows `name.exe`, else `name.cmd`
/// (npm, npx and yarn are batch files there).
pub(crate) fn which(name: &str, path: &str) -> Option<PathBuf> {
    let files = if cfg!(windows) {
        vec![crate::platform::exe(name), format!("{name}.cmd")]
    } else {
        vec![name.to_string()]
    };
    path.split(crate::platform::PATH_SEP)
        .filter(|d| !d.is_empty())
        .flat_map(|d| files.iter().map(move |f| Path::new(d).join(f)))
        .find(|p| fs::metadata(p).is_ok_and(|m| crate::platform::is_executable(p, &m)))
}

/// Whether `dir` is an Anvil's shims folder, this home's or another's (a second
/// ANVIL_HOME, an older install): looked up past one, a shim would find the other's and run
/// the CLI again, forever. By what is in it: `composer` (every folder has all of the
/// tools) is a shim script naming the CLI, on Windows (`install` hard-links or copies the CLI
/// as `<tool>.exe`) the same size as `anvil.exe`.
pub(crate) fn is_shims_dir(dir: &Path) -> bool {
    if dir == home().join("shims") {
        return true;
    }
    if cfg!(windows) {
        let size = |f: &str| fs::metadata(dir.join(f)).map(|m| m.len()).ok();
        return size("anvil.exe").is_some() && size("anvil.exe") == size("composer.exe");
    }
    let mut head = [0u8; 512];
    let Ok(n) = fs::File::open(dir.join("composer"))
        .and_then(|mut f| std::io::Read::read(&mut f, &mut head))
    else {
        return false;
    };
    String::from_utf8_lossy(&head[..n]).contains(" shim composer ")
}

/// `path` without Anvil's shims: they run the tools by the folder they're in, so a
/// package manager's own file and version are found past them.
pub(crate) fn without_shims(path: &str) -> String {
    path.split(crate::platform::PATH_SEP)
        .filter(|d| !is_shims_dir(Path::new(d)))
        .collect::<Vec<_>>()
        .join(&crate::platform::PATH_SEP.to_string())
}

/// Where a program (its resolved path) comes from.
fn source_of(real: &Path, anvil: &Path, user_home: &Path) -> String {
    let s = real.to_string_lossy();
    if s.contains("/corepack/") {
        return "Corepack".into();
    }
    // npm itself, bundled with Anvil's Node.js or Homebrew's (node, node@22); on
    // Windows npm.cmd beside node.exe.
    let npm_cmd = cfg!(windows) && real.file_stem().is_some_and(|f| f == "npm");
    if s.contains("/lib/node_modules/npm/") || npm_cmd {
        if let Ok(rest) = real.strip_prefix(anvil.join("runtimes").join("node"))
            && let Some(v) = rest.iter().next()
        {
            return format!("Bundled with Node.js {}", v.to_string_lossy());
        }
        if let Some(v) = s
            .split_once("/Cellar/node")
            .and_then(|(_, r)| r.split('/').nth(1))
            .and_then(|v| v.split('.').next())
        {
            return format!("Homebrew (Node.js {v})");
        }
    }
    if real.starts_with(anvil) {
        "Anvil"
    } else if [
        "/opt/homebrew/",
        "/usr/local/Cellar/",
        "/usr/local/Homebrew/",
    ]
    .iter()
    .any(|p| s.starts_with(p))
    {
        "Homebrew"
    } else if real.starts_with(user_home.join(".local/share/vite-plus")) {
        "Vite+"
    } else {
        "System"
    }
    .into()
}

type Runner<'a> = &'a mut dyn FnMut(&mut Command) -> Result<()>;

/// Install a package manager apps lack into Anvil's folder.
pub fn install_pm(name: &str) -> Result<()> {
    // Errors read in a row of Settings: the tool's last word, not the whole command line.
    install_pm_in(name, &home(), &mut |c| {
        let out = c.output()?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let last = err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty() && !l.contains("A complete log of this run"));
            bail!("{}", last.unwrap_or("The install failed").trim());
        }
        Ok(())
    })
}

/// pnpm as its pinned standalone build (`ensure_pnpm`); yarn with the newest Anvil
/// Node.js's npm into `<anvil>/runtimes/pm`; bun as its official release, checked
/// against the published SHA-256.
fn install_pm_in(name: &str, anvil: &Path, runner: Runner) -> Result<()> {
    let runtimes = anvil.join("runtimes");
    match name {
        "pnpm" => ensure_pnpm().map(drop),
        "yarn" => {
            let node = runtimes.join("node");
            let v = subdirs(&node)
                .into_iter()
                .next()
                .with_context(|| format!("{name} is installed with npm: install Node.js first"))?;
            let npm = if cfg!(windows) {
                node.join(&v).join("npm.cmd")
            } else {
                node.join(&v).join("bin").join("npm")
            };
            runner(
                crate::platform::command(npm)
                    .args(["install", "-g", "--prefix"])
                    .arg(runtimes.join("pm"))
                    .arg(name)
                    .envs(env("node", &v)),
            )
        }
        "bun" => {
            let (_, plat) = platform()?;
            let asset = bun_asset(plat);
            // ponytail: "latest" for both files; a release landing in between fails the checksum, never installs.
            let base = "https://github.com/oven-sh/bun/releases/latest/download/";
            let sum = published_sum(&format!("{base}SHASUMS256.txt"), &format!("{asset}.zip"))?;
            replace_dir(&runtimes.join("bun"), |d| {
                let zip = download(&format!("{base}{asset}.zip"), Some(&sum))?;
                let bin = d.join("bin");
                let ok = fs::create_dir_all(&bin)
                    .map_err(Into::into)
                    .and_then(|_| runner(&mut unzip_bun(&zip, asset, &bin)));
                let _ = fs::remove_file(&zip);
                ok?;
                let bun = crate::platform::exe("bun");
                Ok(crate::platform::link_program(
                    &bun,
                    &bin.join(crate::platform::exe("bunx")),
                )?)
            })
        }
        _ => bail!("Anvil installs pnpm, yarn and bun, not {name}"),
    }
}

/// bun's release asset for a platform (`platform()`'s second part).
fn bun_asset(plat: &str) -> &'static str {
    match plat {
        "mac_arm64" => "bun-darwin-aarch64",
        "mac_amd64" => "bun-darwin-x64",
        "linux_arm64" => "bun-linux-aarch64",
        "windows_amd64" => "bun-windows-x64",
        _ => "bun-linux-x64",
    }
}

/// Only the `bun` binary out of the release zip, straight into `bin`. Windows has no
/// unzip; its own tar (bsdtar) reads zip.
fn unzip_bun(zip: &Path, asset: &str, bin: &Path) -> Command {
    if cfg!(windows) {
        let system = std::env::var_os("SystemRoot").map_or("C:\\Windows".into(), PathBuf::from);
        let mut c = crate::platform::command(system.join("System32").join("tar.exe"));
        c.arg("-xf")
            .arg(zip)
            .arg("-C")
            .arg(bin)
            .arg("--strip-components=1")
            .arg(format!("{asset}/bun.exe"));
        return c;
    }
    let mut c = crate::platform::command("unzip");
    c.args(["-q", "-j"])
        .arg(zip)
        .arg(format!("{asset}/bun"))
        .arg("-d")
        .arg(bin);
    c
}

/// Remove a package manager Anvil installed.
pub fn uninstall_pm(name: &str) -> Result<()> {
    uninstall_pm_in(name, &home())
}

fn uninstall_pm_in(name: &str, anvil: &Path) -> Result<()> {
    let runtimes = anvil.join("runtimes");
    let missing = || format!("{name} isn't installed in Anvil");
    match name {
        "bun" => fs::remove_dir_all(runtimes.join("bun")).with_context(missing),
        // The pinned build, then an npm one an older Anvil installed, if any.
        "pnpm" if runtimes.join("pnpm").is_dir() => {
            fs::remove_dir_all(runtimes.join("pnpm"))?;
            match runtimes.join("pm/lib/node_modules/pnpm").is_dir() {
                true => uninstall_pm_in(name, anvil),
                false => Ok(()),
            }
        }
        "pnpm" | "yarn" => {
            let pm = runtimes.join("pm");
            let pkg = if cfg!(windows) {
                pm.join("node_modules").join(name)
            } else {
                pm.join("lib").join("node_modules").join(name)
            };
            if !pkg.is_dir() {
                bail!(missing());
            }
            // npm's links in bin point into the package: ../lib/node_modules/pnpm/…; on
            // Windows its .cmd, .ps1 and sh files beside the prefix name it in their text.
            let inside = format!("node_modules/{name}/");
            for e in fs::read_dir(pm_bin(&pm)).into_iter().flatten().flatten() {
                let p = e.path();
                let ours = match fs::read_link(&p) {
                    Ok(t) => t.to_string_lossy().contains(&inside),
                    Err(_) => {
                        cfg!(windows)
                            && p.is_file()
                            && fs::read_to_string(&p)
                                .is_ok_and(|t| t.replace('\\', "/").contains(&inside))
                    }
                };
                if ours {
                    fs::remove_file(p)?;
                }
            }
            Ok(fs::remove_dir_all(pkg)?)
        }
        _ => bail!(missing()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotnet_merge_keeps_what_is_there() {
        let base = std::env::temp_dir().join(format!("anvil-merge-{}", std::process::id()));
        let (src, dst) = (base.join("new"), base.join("dotnet"));
        for d in ["sdk/10.0.402", "shared/App/10.0.13"] {
            fs::create_dir_all(src.join(d)).unwrap();
        }
        fs::write(src.join("dotnet"), "new host").unwrap();
        fs::write(src.join("shared/App/10.0.13/a"), "new").unwrap();
        fs::create_dir_all(dst.join("shared/App/9.0.1")).unwrap();
        fs::write(dst.join("dotnet"), "old host").unwrap();
        // An older channel keeps the host; existing versions are left alone.
        merge_new(&src, &dst, false).unwrap();
        assert_eq!(fs::read_to_string(dst.join("dotnet")).unwrap(), "old host");
        assert!(dst.join("sdk/10.0.402").is_dir());
        assert!(dst.join("shared/App/9.0.1").is_dir());
        assert_eq!(
            fs::read_to_string(dst.join("shared/App/10.0.13/a")).unwrap(),
            "new"
        );
        fs::write(src.join("dotnet"), "newest host").unwrap();
        merge_new(&src, &dst, true).unwrap();
        assert_eq!(
            fs::read_to_string(dst.join("dotnet")).unwrap(),
            "newest host"
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn dotnet_sdk_from_release_list() {
        let hash = "a".repeat(128);
        let meta = serde_json::json!({ "releases": [
            { "sdk": { "version": "9.0.100", "files": [] } },
            { "sdk": { "version": "x" }, "sdks": [{ "version": "10.0.402", "files": [
                { "name": "dotnet-sdk-osx-arm64.tar.gz",
                  "url": "https://builds.dotnet.microsoft.com/dotnet/Sdk/10.0.402/dotnet-sdk-10.0.402-osx-arm64.tar.gz",
                  "hash": hash },
                { "name": "dotnet-sdk-osx-x64.tar.gz", "url": "https://evil.example/x.tar.gz", "hash": hash },
            ]}]},
        ]});
        let (url, sum) = sdk_file(&meta, "10.0.402", "dotnet-sdk-osx-arm64.tar.gz").unwrap();
        assert!(url.ends_with("dotnet-sdk-10.0.402-osx-arm64.tar.gz"));
        assert_eq!(sum, hash);
        // Another host, or a file the list doesn't have: refused.
        assert!(sdk_file(&meta, "10.0.402", "dotnet-sdk-osx-x64.tar.gz").is_none());
        assert!(sdk_file(&meta, "10.0.402", "dotnet-sdk-linux-x64.tar.gz").is_none());
    }

    #[test]
    fn tool_folders_stay_in_anvil_home() {
        // Tests beside it set ANVIL_HOME: `home()` must be the same for `env` and the check.
        let _env = crate::lock(&crate::ENV_LOCK);
        for id in RUNTIMES {
            for (k, v) in env(id, "1") {
                if k != "PATH" && v.starts_with('/') {
                    assert!(v.starts_with(&*home().to_string_lossy()), "{id}: {k}={v}");
                }
            }
        }
        let node: Vec<String> = env("node", "22").into_iter().map(|(k, _)| k).collect();
        for k in [
            "npm_config_cache",
            "npm_package_config_node_gyp_devdir",
            "COREPACK_HOME",
        ] {
            assert!(node.iter().any(|n| n == k), "node env lacks {k}");
        }
        // npm warns about any npm_config_ key that isn't its own config.
        for k in node.iter().filter(|k| k.starts_with("npm_config_")) {
            assert_eq!(k, "npm_config_cache", "npm warns about {k}");
        }
    }

    #[test]
    fn package_manager_sources() {
        let anvil = Path::new("/Users/x/.anvil");
        let src = |p: &str| source_of(Path::new(p), anvil, Path::new("/Users/x"));
        assert_eq!(
            src("/Users/x/.anvil/runtimes/node/24/lib/node_modules/npm/bin/npm-cli.js"),
            "Bundled with Node.js 24"
        );
        assert_eq!(
            src("/opt/homebrew/Cellar/node/26.12.0/lib/node_modules/npm/bin/npm-cli.js"),
            "Homebrew (Node.js 26)"
        );
        assert_eq!(
            src("/opt/homebrew/Cellar/node@22/22.20.0/lib/node_modules/npm/bin/npm-cli.js"),
            "Homebrew (Node.js 22)"
        );
        assert_eq!(src("/Users/x/.local/share/vite-plus/0.1.4/bin/vp"), "Vite+");
        assert_eq!(
            src("/Users/x/.anvil/runtimes/pm/lib/node_modules/yarn/bin/yarn.js"),
            "Anvil"
        );
        assert_eq!(src("/Users/x/.anvil/runtimes/bun/bin/bun"), "Anvil");
        assert_eq!(
            src("/Users/x/.nvm/versions/node/v20.1.0/lib/node_modules/npm/bin/npm-cli.js"),
            "System"
        );
        assert_eq!(
            src("/opt/homebrew/Cellar/pnpm/10.12.1/bin/pnpm"),
            "Homebrew"
        );
        assert_eq!(src("/usr/local/Cellar/yarn/1.22.22/bin/yarn"), "Homebrew");
        assert_eq!(
            src("/opt/homebrew/lib/node_modules/corepack/dist/pnpm.js"),
            "Corepack"
        );
        assert_eq!(
            src("/Users/x/.anvil/runtimes/node/24/lib/node_modules/corepack/dist/yarn.js"),
            "Corepack"
        );
        assert_eq!(
            src("/Users/x/.anvil/runtimes/node/24/lib/node_modules/pnpm/bin/pnpm.cjs"),
            "Anvil"
        );
        assert_eq!(src("/Users/x/.bun/bin/bun"), "System");
        let dir = std::env::temp_dir().join(format!("anvil-which-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("pnpm"), "").unwrap();
        // Not executable: skipped.
        assert_eq!(which("pnpm", &dir.display().to_string()), None);
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.join("pnpm"), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            which("pnpm", &format!("/nope::{}", dir.display())),
            Some(dir.join("pnpm"))
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn package_manager_install_and_uninstall() {
        let anvil = std::env::temp_dir().join(format!("anvil-pm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&anvil);
        let mut ran: Vec<Vec<String>> = vec![];
        let mut fake = |c: &mut Command| {
            let mut argv = vec![c.get_program().to_string_lossy().into_owned()];
            argv.extend(c.get_args().map(|a| a.to_string_lossy().into_owned()));
            ran.push(argv);
            Ok(())
        };
        // yarn needs an Anvil Node.js for its npm.
        let err = install_pm_in("yarn", &anvil, &mut fake).unwrap_err();
        assert!(err.to_string().contains("install Node.js first"), "{err}");
        for v in ["22", "24"] {
            fs::create_dir_all(anvil.join("runtimes/node").join(v)).unwrap();
        }
        for bad in ["npm", "../x", "deno", ""] {
            assert!(install_pm_in(bad, &anvil, &mut fake).is_err(), "{bad}");
        }
        install_pm_in("yarn", &anvil, &mut fake).unwrap();
        let a = |p: &str| anvil.join(p).display().to_string();
        // Only the yarn install ran: refusals run nothing.
        assert_eq!(
            ran,
            [vec![
                a("runtimes/node/24/bin/npm"),
                "install".into(),
                "-g".into(),
                "--prefix".into(),
                a("runtimes/pm"),
                "yarn".into(),
            ]]
        );
        let index: Vec<serde_json::Value> = serde_json::from_str(
            r#"[{"version":"v26.1.0","lts":false},{"version":"v24.11.0","lts":"Krypton"},{"version":"v22.9.0","lts":"Jod"}]"#,
        )
        .unwrap();
        assert_eq!(newest_lts(&index).as_deref(), Some("24"));
        assert_eq!(bun_asset("mac_arm64"), "bun-darwin-aarch64");
        assert_eq!(bun_asset("windows_amd64"), "bun-windows-x64");
        let (zip, sum) = llvm_mingw_zip("x86_64").unwrap();
        assert!(zip.ends_with(&format!(
            "/{LLVM_MINGW}/llvm-mingw-{LLVM_MINGW}-ucrt-x86_64.zip"
        )));
        assert_eq!(sum.len(), 64);
        assert!(llvm_mingw_zip("aarch64").is_some() && llvm_mingw_zip("i686").is_none());
        let unzip = unzip_bun(
            Path::new("/b/x.zip"),
            "bun-darwin-aarch64",
            Path::new("/d/bin"),
        );
        assert_eq!(
            unzip.get_args().collect::<Vec<_>>(),
            [
                "-q",
                "-j",
                "/b/x.zip",
                "bun-darwin-aarch64/bun",
                "-d",
                "/d/bin"
            ]
        );

        // Uninstall removes the package and only its own links in bin.
        let pm = anvil.join("runtimes/pm");
        fs::create_dir_all(pm.join("lib/node_modules/yarn/bin")).unwrap();
        fs::create_dir_all(pm.join("bin")).unwrap();
        for (link, to) in [
            ("yarn", "../lib/node_modules/yarn/bin/yarn.js"),
            ("yarnpkg", "../lib/node_modules/yarn/bin/yarn.js"),
            ("pnpm", "../lib/node_modules/pnpm/bin/pnpm.cjs"),
        ] {
            std::os::unix::fs::symlink(to, pm.join("bin").join(link)).unwrap();
        }
        uninstall_pm_in("yarn", &anvil).unwrap();
        assert!(!pm.join("lib/node_modules/yarn").exists());
        assert!(pm.join("bin/pnpm").symlink_metadata().is_ok());
        assert!(pm.join("bin/yarn").symlink_metadata().is_err());
        assert!(uninstall_pm_in("yarn", &anvil).is_err());
        assert!(uninstall_pm_in("bun", &anvil).is_err());
        assert!(uninstall_pm_in("npm", &anvil).is_err());
        // Node apps find them, after Node.js itself.
        let path = env("node", "24")
            .into_iter()
            .find(|(k, _)| k == "PATH")
            .unwrap()
            .1;
        let dirs: Vec<&str> = path.split(':').collect();
        assert!(dirs[0].ends_with("runtimes/node/24/bin"), "{path}");
        assert!(dirs[1].ends_with("runtimes/pm/bin"), "{path}");
        assert!(dirs[2].ends_with("runtimes/bun/bin"), "{path}");
        // Anvil's pnpm last: a pnpm on the user's PATH wins.
        assert!(
            dirs.last()
                .unwrap()
                .ends_with(&format!("runtimes/pnpm/{PNPM}")),
            "{path}"
        );
        fs::remove_dir_all(anvil).unwrap();
    }

    #[test]
    fn pnpm_assets_per_platform() {
        let (file, sum) = pnpm_asset("macos", "aarch64").unwrap();
        assert_eq!(file, "pnpm-darwin-arm64.tar.gz");
        assert_eq!(sum.len(), 64);
        assert!(pnpm_asset("macos", "x86_64").is_ok());
        assert_eq!(
            pnpm_asset("windows", "x86_64").unwrap().0,
            "pnpm-win32-x64.zip"
        );
        assert!(pnpm_asset("windows", "aarch64").is_err());
    }

    /// Stubs of the developer's own `cargo` and `go` first on PATH, beside Anvil's.
    #[test]
    #[cfg(unix)]
    fn own_rust_and_go_come_first_with_their_own_env() {
        let _env = crate::lock(&crate::ENV_LOCK);
        let d = tempfile::tempdir().unwrap();
        let (anvil, own) = (d.path().join("anvil"), d.path().join("own"));
        fs::create_dir_all(anvil.join("runtimes/go/1.27.2")).unwrap();
        // A Go release (its GOROOT has pkg/tool) and a cargo home without rustup.
        fs::create_dir_all(own.join("go/pkg/tool")).unwrap();
        let anvils_cargo = anvil.join("runtimes/rust/cargo/bin/cargo");
        for f in [
            own.join("go/bin/go"),
            own.join("cargo/bin/cargo"),
            anvils_cargo,
        ] {
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(&f, "#!/bin/sh\n").unwrap();
            crate::platform::set_mode(&f, 0o755).unwrap();
        }
        let (old, old_cargo) = (crate::env_path(), std::env::var_os("CARGO_HOME"));
        let old_bt = ["RUST_BACKTRACE", "RUST_LIB_BACKTRACE"].map(std::env::var_os);
        // SAFETY: every test that sets ANVIL_HOME, PATH or CARGO_HOME holds ENV_LOCK.
        unsafe {
            std::env::set_var("ANVIL_HOME", &anvil);
            std::env::set_var("CARGO_HOME", own.join("cargo"));
            std::env::remove_var("RUST_BACKTRACE");
            std::env::remove_var("RUST_LIB_BACKTRACE");
            // The real PATH stays after it: tests without ENV_LOCK run git meanwhile.
            std::env::set_var("PATH", format!("{}:{old}", own.join("go/bin").display()));
        }
        let (go, rust) = (installed("go"), installed("rust"));
        let (go_env, rust_env) = (env("go", "system"), env("rust", "system"));
        let anvils_go = env("go", "1.27.2");
        let remove = uninstall("rust", SYSTEM);
        unsafe {
            std::env::set_var("PATH", old);
            match old_cargo {
                Some(c) => std::env::set_var("CARGO_HOME", c),
                None => std::env::remove_var("CARGO_HOME"),
            }
            for (k, v) in ["RUST_BACKTRACE", "RUST_LIB_BACKTRACE"]
                .into_iter()
                .zip(old_bt)
            {
                match v {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
        // Removing "your own" would have removed Anvil's Rust.
        assert!(
            format!("{remove:?}").contains("isn't Anvil's"),
            "{remove:?}"
        );
        assert!(anvil.join("runtimes/rust/cargo/bin/cargo").exists());
        assert_eq!(go, ["system", "1.27.2"]);
        assert_eq!(rust, ["system", "stable"]);
        // Nothing of Anvil's: the developer's caches, rust-toolchain.toml and go.mod's
        // toolchain line work as in their terminal. Their folder first on PATH.
        let keys = |e: &[(String, String)]| e.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>();
        let starts = |e: &[(String, String)], dir: PathBuf| {
            e[0].1.starts_with(&format!("{}:", dir.display()))
        };
        assert_eq!(keys(&go_env), ["PATH"]);
        let goroot = crate::platform::canonicalize(own.join("go")).unwrap();
        assert!(starts(&go_env, goroot.join("bin")), "{go_env:?}");
        // Only the backtrace beside it.
        assert_eq!(
            keys(&rust_env),
            ["PATH", "RUST_BACKTRACE", "RUST_LIB_BACKTRACE"]
        );
        assert!(starts(&rust_env, own.join("cargo/bin")), "{rust_env:?}");
        // Anvil's own Go keeps its environment.
        assert_eq!(keys(&anvils_go), ["GOROOT", "GOPATH", "GOCACHE", "PATH"]);
    }

    #[cfg(unix)]
    #[test]
    fn another_anvils_shims_are_skipped_not_run_again() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let put = |dir: &str, name: &str, text: &str| {
            let f = d.path().join(dir).join(name);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(&f, text).unwrap();
            fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
        };
        // The real shim text of both forms: an absolute CLI path (with the fallback to the
        // PATH without its own folder) and a bare one (exec only).
        for (dir, cli) in [
            ("other/shims", "/x/.anvil/bin/anvil"),
            ("old/shims", "anvil"),
        ] {
            let shims = d.path().join(dir);
            for tool in crate::shims::TOOLS {
                let text = crate::shims::shim_script(Path::new(cli), tool, &shims);
                put(dir, tool, &text);
            }
        }
        put("real", "pnpm", "#!/bin/sh\n");
        put("plain", "composer", "#!/bin/sh\necho mine\n");
        let p = |n: &str| d.path().join(n).display().to_string();
        let path = format!(
            "{}:{}:{}:{}",
            p("other/shims"),
            p("old/shims"),
            p("plain"),
            p("real")
        );
        // The other home's pnpm shim is passed over; a composer that isn't a shim stays.
        assert_eq!(
            which("pnpm", &without_shims(&path)),
            Some(d.path().join("real/pnpm"))
        );
        assert_eq!(
            without_shims(&path),
            format!("{}:{}", p("plain"), p("real"))
        );
        assert!(!is_shims_dir(&d.path().join("missing")));
        // This home's own folder goes even before it has anything in it.
        let _env = crate::lock(&crate::ENV_LOCK);
        assert!(is_shims_dir(&home().join("shims")));
    }

    #[test]
    fn rust_panics_show_a_backtrace_unless_the_developer_chose() {
        let _env = crate::lock(&crate::ENV_LOCK);
        let old = ["RUST_BACKTRACE", "RUST_LIB_BACKTRACE"].map(std::env::var_os);
        let set = |k: &str, v: Option<&str>| unsafe {
            // SAFETY: every test that sets environment variables holds ENV_LOCK.
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        };
        let has = |e: Vec<(String, String)>, k: &str, v: &str| e.contains(&(k.into(), v.into()));
        set("RUST_BACKTRACE", None);
        set("RUST_LIB_BACKTRACE", None);
        // Panics only: errors of anyhow and eyre don't capture a backtrace each.
        for e in [env("rust", "stable"), env("rust", SYSTEM)] {
            assert!(has(e.clone(), "RUST_BACKTRACE", "1") && has(e, "RUST_LIB_BACKTRACE", "0"));
        }
        let go = env("go", "1.27.2");
        assert!(!go.iter().any(|(k, _)| k.contains("BACKTRACE")));
        set("RUST_LIB_BACKTRACE", Some("1"));
        let lib = env("rust", "stable");
        assert!(
            has(lib.clone(), "RUST_BACKTRACE", "1")
                && !lib.iter().any(|(k, _)| k == "RUST_LIB_BACKTRACE")
        );
        set("RUST_BACKTRACE", Some("full"));
        let theirs = env("rust", "stable");
        for (k, v) in ["RUST_BACKTRACE", "RUST_LIB_BACKTRACE"]
            .into_iter()
            .zip(old)
        {
            set(k, v.as_ref().and_then(|v| v.to_str()));
        }
        assert!(!theirs.iter().any(|(k, _)| k.contains("BACKTRACE")));
    }

    /// `own_bin_in` with no RUSTUP_HOME, the binary alone.
    fn found(id: &str, user: &Path, cargo_home: Option<&Path>, path: &str) -> Option<PathBuf> {
        own_bin_in(id, user, cargo_home, None, path).map(|(bin, _)| bin)
    }

    /// rustup's `~/.cargo/bin/cargo`, or `$CARGO_HOME/bin/cargo`, then PATH; never Anvil's.
    #[test]
    #[cfg(unix)]
    fn own_cargo_is_rustups_then_paths_never_anvils() {
        let _env = crate::lock(&crate::ENV_LOCK);
        let d = tempfile::tempdir().unwrap();
        // SAFETY: every test that sets ANVIL_HOME holds ENV_LOCK.
        unsafe { std::env::set_var("ANVIL_HOME", d.path().join("anvil")) };
        let (user, path) = (d.path().join("home"), d.path().join("brew"));
        let stub = |f: PathBuf| {
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(&f, "#!/bin/sh\n").unwrap();
            crate::platform::set_mode(&f, 0o755).unwrap();
            f
        };
        let path_str = path.display().to_string();
        assert_eq!(found("rust", &user, None, ""), None);
        let brew = stub(path.join("cargo"));
        assert_eq!(found("rust", &user, None, &path_str), Some(brew));
        let rustup = stub(user.join(".cargo/bin/cargo"));
        assert_eq!(found("rust", &user, None, &path_str), Some(rustup.clone()));
        let elsewhere = stub(d.path().join("cargo-home/bin/cargo"));
        let cargo_home = d.path().join("cargo-home");
        assert_eq!(found("rust", &user, Some(&cargo_home), ""), Some(elsewhere));
        // Anvil's CARGO_HOME (inherited from an app Anvil runs) is ignored: ~/.cargo counts.
        let anvils = home().join("runtimes/rust/cargo");
        stub(anvils.join("bin/cargo"));
        assert_eq!(
            found("rust", &user, Some(&anvils), ""),
            Some(rustup.clone())
        );
        let nobody = d.path().join("x");
        assert_eq!(found("rust", &nobody, Some(&anvils), ""), None);
        // Anvil's folders on PATH are skipped.
        let bin = anvils.join("bin").display().to_string();
        assert_eq!(found("rust", &nobody, None, &bin), None);
        let go = stub(path.join("go"));
        assert_eq!(found("go", &user, None, &path_str), Some(go));
        assert_eq!(found("node", &user, None, &path_str), None);
        // Only a folder of the toolchain alone goes first on an app's PATH: a cargo home's
        // bin or a GOROOT/bin, not a shared one found on PATH (Homebrew's /opt/homebrew/bin).
        let first = |id, user: &Path, path: &str| own_bin_in(id, user, None, None, path)?.1;
        assert_eq!(first("rust", &user, ""), Some(user.join(".cargo/bin")));
        assert_eq!(first("rust", &nobody, &path_str), None);
        assert_eq!(first("go", &user, &path_str), None);
        let goroot = d.path().join("sdk/go1.26.0");
        stub(goroot.join("bin/go"));
        fs::create_dir_all(goroot.join("pkg/tool")).unwrap();
        let sdk = goroot.join("bin").display().to_string();
        let goroot = crate::platform::canonicalize(&goroot).unwrap();
        assert_eq!(first("go", &user, &sdk), Some(goroot.join("bin")));
        // Never installed over, never removed by Anvil.
        assert!(install("rust", SYSTEM).is_err());
        assert!(install("go", SYSTEM).is_err());
    }

    /// rustup without a toolchain runs no cargo ("rustup could not choose a version of cargo
    /// to run"): not the developer's own until it has one, so Anvil's still serves.
    #[test]
    #[cfg(unix)]
    fn rustup_without_a_toolchain_isnt_your_own() {
        let d = tempfile::tempdir().unwrap();
        let user = d.path().join("home");
        for f in [".cargo/bin/cargo", ".cargo/bin/rustup"] {
            let f = user.join(f);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(&f, "#!/bin/sh\n").unwrap();
            crate::platform::set_mode(&f, 0o755).unwrap();
        }
        fs::create_dir_all(user.join(".rustup/toolchains")).unwrap();
        assert_eq!(found("rust", &user, None, ""), None);
        let toolchain = "toolchains/stable-aarch64-apple-darwin";
        fs::create_dir_all(user.join(".rustup").join(toolchain)).unwrap();
        // A toolchain but no default (`rustup default none`): a project without
        // rust-toolchain.toml still gets "no default is configured".
        assert_eq!(found("rust", &user, None, ""), None);
        let default = "version = \"12\"\ndefault_toolchain = \"stable-aarch64-apple-darwin\"\n";
        fs::write(user.join(".rustup/settings.toml"), default).unwrap();
        assert_eq!(
            found("rust", &user, None, ""),
            Some(user.join(".cargo/bin/cargo"))
        );
        // RUSTUP_HOME elsewhere: its toolchains and default count, not ~/.rustup's.
        let rustup_home = d.path().join("rustup");
        fs::create_dir_all(rustup_home.join("toolchains")).unwrap();
        let with = |r: &Path| own_bin_in("rust", &user, None, Some(r), "").map(|f| f.0);
        assert_eq!(with(&rustup_home), None);
        fs::create_dir_all(rustup_home.join(toolchain)).unwrap();
        assert_eq!(with(&rustup_home), None);
        fs::write(rustup_home.join("settings.toml"), default).unwrap();
        assert_eq!(with(&rustup_home), Some(user.join(".cargo/bin/cargo")));
    }

    /// Settings asks the version again: after `rustup update` or a new Go it is the new one.
    #[test]
    #[cfg(unix)]
    fn settings_asks_the_own_version_again() {
        let _env = crate::lock(&crate::ENV_LOCK);
        let d = tempfile::tempdir().unwrap();
        let go = d.path().join("go");
        let says = |v: &str| {
            fs::write(&go, format!("#!/bin/sh\necho go{v}\n")).unwrap();
            crate::platform::set_mode(&go, 0o755).unwrap();
        };
        says("1.26.0");
        let old = crate::env_path();
        // SAFETY: every test that sets ANVIL_HOME or PATH holds ENV_LOCK.
        unsafe { std::env::set_var("PATH", format!("{}:{old}", d.path().display())) };
        let first = own("go", false).and_then(|o| o.version);
        says("1.27.0");
        let cached = own("go", false).and_then(|o| o.version);
        let settings = info("go", false).own.and_then(|o| o.version);
        let after = own("go", false).and_then(|o| o.version);
        unsafe { std::env::set_var("PATH", old) };
        assert_eq!(first.as_deref(), Some("1.26.0"));
        assert_eq!(cached.as_deref(), Some("1.26.0"));
        assert_eq!(settings.as_deref(), Some("1.27.0"));
        assert_eq!(after.as_deref(), Some("1.27.0"));
    }

    #[test]
    fn versions_sort_numerically() {
        let mut v = vec!["9".to_string(), "22".into(), "1.9".into(), "1.27.2".into()];
        newest_first(&mut v);
        assert_eq!(v, ["22", "9", "1.27.2", "1.9"]);
        assert!(install("node", "../x").is_err());
        assert!(install("cobol", "1").is_err());
        for bad in ["../../..", "", "..", "22/../.."] {
            assert!(uninstall("node", bad).is_err(), "{bad}");
        }
        let path = env("go", "1.27.2");
        assert!(!path.iter().any(|(k, _)| k == "GOTOOLCHAIN"));
    }
}
