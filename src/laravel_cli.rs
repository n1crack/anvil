//! The Laravel CLI (github.com/laravel/cli-releases, what laravel.com/install.sh installs):
//! one `laravel` that makes PHP, Rust and Go apps. Anvil keeps its own in ~/.anvil/laravel-cli,
//! checked against the release's published sum, and the `laravel` shim prefers it to the
//! Composer installer; Settings › PHP installs, updates and removes it.

use anyhow::{Context, Result, bail};
use std::fs;
use std::path::PathBuf;

const RELEASES: &str = "https://github.com/laravel/cli-releases/releases";

/// Its row's name in Settings › PHP's list, and what `packages::global_require` knows it by.
pub const NAME: &str = "Laravel CLI";

fn dir() -> PathBuf {
    crate::home().join("laravel-cli")
}

pub fn bin() -> PathBuf {
    dir().join(crate::platform::exe("laravel"))
}

/// The installed version, from the file `install` writes beside it: the binary isn't run.
pub fn version() -> Option<String> {
    let v = fs::read_to_string(dir().join("version")).ok()?;
    Some(v.trim().to_string()).filter(|v| !v.is_empty() && bin().exists())
}

fn target() -> Result<&'static str> {
    Ok(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        (os, arch) => bail!("The Laravel CLI has no build for {os}/{arch}"),
    })
}

/// "0.5.5" from a release tag "v0.5.5"; anything else isn't put in a URL.
fn plain(tag: &str) -> Option<String> {
    let v = tag.strip_prefix('v')?;
    (!v.is_empty() && v.bytes().all(|b| b.is_ascii_digit() || b == b'.')).then(|| v.into())
}

/// The newest release, from its dist-manifest.json (GitHub's latest/download redirect: no
/// API, no rate limit).
pub fn latest() -> Result<String> {
    let url = format!("{RELEASES}/latest/download/dist-manifest.json");
    let m: serde_json::Value = crate::fetch_json(&url)?;
    m["announcement_tag"]
        .as_str()
        .and_then(plain)
        .with_context(|| format!("{url} names no release"))
}

/// Install the newest release over Anvil's (or anew): unpacked beside it, then moved into
/// place, so a failed download leaves the old one whole. Returns the version.
pub fn install() -> Result<String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one_at_a_time = crate::lock(&ONE);
    let v = latest()?;
    let target = target()?;
    // Windows' zip has the files at its top; the tarballs in a folder of their own.
    let (ext, strip) = if cfg!(windows) {
        ("zip", false)
    } else {
        ("tar.xz", true)
    };
    let file = format!("laravel-cli-{target}.{ext}");
    let base = format!("{RELEASES}/download/v{v}/");
    let sum = crate::published_sum(&format!("{base}{file}.sha256"), &file)?;
    let stage = crate::home().join("laravel-cli.new");
    let _ = fs::remove_dir_all(&stage);
    let staged =
        crate::fetch_tgz(&format!("{base}{file}"), &stage, strip, Some(&sum)).and_then(|()| {
            if !stage.join(crate::platform::exe("laravel")).is_file() {
                bail!("The Laravel CLI {v} download has no laravel in it");
            }
            Ok(fs::write(stage.join("version"), &v)?)
        });
    if let Err(e) = staged {
        let _ = fs::remove_dir_all(&stage);
        return Err(e);
    }
    let _ = fs::remove_dir_all(dir());
    crate::rename_soon(&stage, &dir())?;
    Ok(v)
}

/// The newest release when it is newer than Anvil's (none installed: Install, not this).
pub fn newer() -> Result<Option<String>> {
    let current = version().context("The Laravel CLI isn't installed")?;
    let latest = latest()?;
    Ok(crate::packages::level(&current, &latest).map(|_| latest))
}

pub fn remove() -> Result<()> {
    fs::remove_dir_all(dir()).context("The Laravel CLI isn't installed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_tag_is_a_version() {
        assert_eq!(plain("v0.5.5").as_deref(), Some("0.5.5"));
        assert_eq!(plain("0.5.5"), None);
        assert_eq!(plain("v0.5.5/../x"), None);
        assert_eq!(plain("v"), None);
    }

    /// Downloads the real release (not run): `cargo test live_laravel_cli -- --ignored`.
    #[test]
    #[ignore]
    fn live_laravel_cli_installs_updates_and_goes() {
        let _env = crate::lock(&crate::ENV_LOCK);
        let d = std::env::temp_dir().join(format!("anvil-laravel-cli-{}", std::process::id()));
        // SAFETY: every test that sets ANVIL_HOME holds ENV_LOCK.
        unsafe { std::env::set_var("ANVIL_HOME", &d) };
        assert_eq!(version(), None);
        let v = install().unwrap();
        assert_eq!(version().as_deref(), Some(v.as_str()));
        assert_eq!(latest().unwrap(), v);
        // Over itself: the old one replaced, no stage left.
        install().unwrap();
        assert!(bin().is_file() && !d.join("laravel-cli.new").exists());
        remove().unwrap();
        assert_eq!(version(), None);
        fs::remove_dir_all(d).unwrap();
    }
}
