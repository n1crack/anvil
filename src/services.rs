//! Databases, cache, mail and S3 storage, added like containers: pick a kind, name and
//! port, and Anvil runs it. Each kind's program is installed once into
//! `~/.anvil/services/<kind>` and shared; every service has its own port, data
//! in `~/.anvil/data/<id>` and log. Nothing exists until it's added.
//! Everything listens on 127.0.0.1 only and runs independently of the web
//! server, so changing a site never restarts a database.

use crate::{
    Config, Stopping, fetch_text, fetch_tgz, home, kill_orphans, platform, published_sum,
    replace_dir, run, save,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

pub const SERVICES: [&str; 6] = ["mysql", "postgres", "redis", "mailpit", "versitygw", "silo"];

/// Versions offered per kind, newest first; checked against the download sites.
/// Postgres comes from theseus-rs builds, Redis is built from download.redis.io.
pub fn versions(kind: &str) -> &'static [&'static str] {
    match kind {
        "mysql" => &["9.7.2", "8.4.11", "8.0.46"],
        "postgres" => &["18.6.0", "17.11.0", "16.15.0", "15.19.0", "14.24.0"],
        // Windows: Microsoft's Garnet, which speaks Redis's protocol; Redis has no Windows build.
        "redis" if cfg!(windows) => &[GARNET_VERSION],
        "redis" => &["8.10.2", "7.4.11", "7.2.16"],
        "versitygw" => &["1.9.0"],
        // SILO's own version number; its release is RELEASE.2026-10-18T00-00-00Z.
        "silo" => &["20261018000000"],
        _ => &["1.31.6"],
    }
}

/// Garnet, Anvil's Redis on Windows, and the .NET runtime it runs on.
const GARNET_VERSION: &str = "2.2.3";
const GARNET_DOTNET: &str = "10.0";

/// The license a service's program comes under, shown before it is installed.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct License {
    /// What accepting is recorded under, e.g. "redis:RSALv2-SSPLv1-AGPLv3".
    pub id: String,
    /// The license as people know it.
    pub name: &'static str,
    /// The official text.
    pub url: &'static str,
}

/// Each kind's license; Redis changed licenses between versions, so it goes by version.
pub fn license(kind: &str, version: &str) -> License {
    let (key, name, url) = match kind {
        "mysql" => (
            "GPL-2.0-only",
            "GPL-2.0 with the Universal FOSS Exception",
            "https://github.com/mysql/mysql-server/blob/trunk/LICENSE",
        ),
        "postgres" => (
            "PostgreSQL",
            "the PostgreSQL License",
            "https://www.postgresql.org/about/licence/",
        ),
        "redis" if cfg!(windows) => (
            "Garnet-MIT",
            "the MIT License (Microsoft Garnet)",
            "https://github.com/microsoft/garnet/blob/main/LICENSE",
        ),
        "redis" if version.starts_with("7.2") => (
            "BSD-3-Clause",
            "BSD-3-Clause",
            "https://github.com/redis/redis/blob/7.2/COPYING",
        ),
        "redis" if version.starts_with("7.") => (
            "RSALv2-SSPLv1",
            "RSALv2 or SSPLv1, your choice",
            "https://redis.io/legal/licenses/",
        ),
        "redis" => (
            "RSALv2-SSPLv1-AGPLv3",
            "RSALv2, SSPLv1 or AGPLv3, your choice",
            "https://redis.io/legal/licenses/",
        ),
        "versitygw" => (
            "Apache-2.0",
            "the Apache License 2.0",
            "https://github.com/versity/versitygw/blob/main/LICENSE",
        ),
        "silo" => (
            "AGPL-3.0",
            "the GNU Affero General Public License 3.0",
            "https://github.com/pgsty/silo/blob/main/LICENSE",
        ),
        _ => (
            "MIT",
            "the MIT License",
            "https://github.com/axllent/mailpit/blob/develop/LICENSE",
        ),
    };
    License {
        id: format!("{kind}:{key}"),
        name,
        url,
    }
}

/// When the license of this kind and version was accepted, if it was.
pub fn license_accepted<'a>(cfg: &'a Config, kind: &str, version: &str) -> Option<&'a str> {
    cfg.accepted_licenses
        .get(&license(kind, version).id)
        .map(String::as_str)
}

/// Record that the user accepted the license of this kind and version, today.
pub fn accept_license(cfg: &mut Config, kind: &str, version: &str) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    cfg.accepted_licenses
        .entry(license(kind, version).id)
        .or_insert_with(|| ymd(secs));
}

/// "2026-10-18" (UTC) for a Unix time: the civil-from-days algorithm (H. Hinnant).
fn ymd(secs: u64) -> String {
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Adding needs the license accepted, now (`accept`) or before.
pub fn require_license(cfg: &mut Config, kind: &str, version: &str, accept: bool) -> Result<()> {
    if accept {
        accept_license(cfg, kind, version);
    }
    if license_accepted(cfg, kind, version).is_none() {
        let l = license(kind, version);
        bail!(
            "{} {version} comes under {}; accept its license first ({})",
            name(kind),
            l.name,
            l.url
        );
    }
    Ok(())
}

/// SHA-256 of each MySQL download, pinned: MySQL only publishes MD5, which
/// catches a broken download but not a forged one. Taken from files whose MD5
/// matched the published one (Linux: also MySQL's GPG signature). Add a row for every
/// version offered above.
const MYSQL_SHA256: [(&str, &str, &str); 12] = [
    (
        "9.7.2",
        "arm64",
        "78bd464c0ff6aacee0a19d12bceff45bd57c62813c3e606b72fab2703d3867a6",
    ),
    (
        "9.7.2",
        "x86_64",
        "c290b3ad553a1d4e9831c4bd94e0107a6dc793d2c2a6e5eb37c2943d6a6b8670",
    ),
    (
        "8.4.11",
        "arm64",
        "b96e00493bc3499b9ffd7f08d65c5d64933af0383a8287d9873b64f94c2d6009",
    ),
    (
        "8.4.11",
        "x86_64",
        "90e8aea10698d01b978f0179e72e8d5e2cbe9f9bd5771e88b0b75d7c82244d3f",
    ),
    (
        "8.0.46",
        "arm64",
        "6ca4a361a45f5019fbf6d500997986b4aaf6f0e30ff9c41179d1e8ecd635f3db",
    ),
    (
        "8.0.46",
        "x86_64",
        "8590bc6c3203fe17f51f757dc9132fb755d1b73cbdad9d12a67f85025a3c3b8f",
    ),
    (
        "9.7.2",
        "winx64",
        "5592ea38e53edd67f5baa68303e7fcf2f0a40fc08978fdb4a7b0c38d12baea17",
    ),
    (
        "8.4.11",
        "winx64",
        "a492371d687d2bab088b0062581144a0044b8964baefdf4faa579292b423d25c",
    ),
    (
        "8.0.46",
        "winx64",
        "28e9eda019d88eff4478d811ea2110b83f02a3966be157fe91cc55def3ab0d4d",
    ),
    (
        "9.7.2",
        "linux-x86_64",
        "6fe0baf13792e56afa3d93d6a174b4d5700901db1c8d09665225423dc094d0bb",
    ),
    (
        "8.4.11",
        "linux-x86_64",
        "383f54e124d5f325d67f0c6912a8f96814eedc761a17ea30112e52fa4cc6b143",
    ),
    (
        "8.0.46",
        "linux-x86_64",
        "e2777d490fcaadc5a4be06db89b6935c78909bd9c3382af859ab284af0c950b0",
    ),
];

/// What a new service gets unless another version is picked (MySQL: the LTS).
pub fn default_version(kind: &str) -> &'static str {
    match kind {
        "mysql" => "8.4.11",
        k => versions(k)[0],
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct ServiceConfig {
    /// Which program runs it (`redis`). Older configs leave it out and use
    /// the kind as the name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Program version, fixed when the service is added: data folders don't
    /// survive a major version change. Unset means the kind's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Start with Anvil.
    pub enabled: bool,
    pub port: Option<u16>,
    /// Mailpit's web inbox or S3 storage's web console port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web_port: Option<u16>,
    /// Free-form labels, e.g. "queue" or "client-x".
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Applications that use it, by site name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
    /// Kind `docker`: the container instead of a program of Anvil's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docker: Option<Docker>,
    /// Kind `external`: a server Anvil doesn't run, reached at its host and `port`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external: Option<External>,
}

/// A Docker service's container. Anvil only runs `docker start|stop|restart` on it, and
/// for an image it runs, `docker run` the first time and `docker rm` on Remove.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Docker {
    /// The container's name: `anvil-<id>` for an image Anvil runs.
    pub container: String,
    /// The image Anvil runs; None for a container that was there before (adopted),
    /// which Anvil never creates or deletes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// The container port the service's `port` publishes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container_port: Option<u16>,
    /// `KEY=value` lines the container gets, e.g. a root password.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
}

/// An external service: a server elsewhere, or on this computer but not Anvil's.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct External {
    /// What it speaks: one of `EXTERNAL_KINDS`.
    pub kind: String,
    pub host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
}

/// Kinds that aren't a program of Anvil's: a Docker container, a server elsewhere.
pub const DOCKER: &str = "docker";
pub const EXTERNAL: &str = "external";
/// What an external service can be; the first three get .env lines and database apps.
pub const EXTERNAL_KINDS: [&str; 4] = ["mysql", "postgres", "redis", "other"];

#[derive(Serialize)]
pub struct ServiceInfo {
    /// The name it was added under, e.g. `redis` or `cache`.
    pub id: String,
    pub kind: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub version: String,
    pub port: u16,
    /// Mailpit's web inbox, S3 storage's web console.
    pub web: Option<String>,
    pub web_port: Option<u16>,
    pub installed: bool,
    pub enabled: bool,
    pub running: bool,
    pub tags: Vec<String>,
    pub apps: Vec<String>,
    /// Lines to paste into an app's `.env` to connect.
    pub env: String,
    pub log: PathBuf,
    /// Set when the port is taken by another program: the next free one.
    pub suggested_port: Option<u16>,
    /// The same for Mailpit's web inbox port.
    pub suggested_web_port: Option<u16>,
    /// What it speaks: its kind, or an external one's (`mysql`… or `other`).
    pub speaks: &'static str,
    /// External: the host it is reached at.
    pub host: Option<String>,
    /// Docker: the container, and whether it was there before Anvil (adopted).
    pub container: Option<String>,
    pub adopted: bool,
    /// Why its state can't be known: Docker isn't installed or running.
    pub problem: Option<String>,
}

pub fn name(id: &str) -> &'static str {
    match id {
        "mysql" => "MySQL",
        "postgres" => "PostgreSQL",
        "redis" if cfg!(windows) => "Redis (Garnet)",
        "redis" => "Redis",
        "versitygw" => "Versity S3 Gateway",
        "silo" => "SILO (MinIO fork)",
        DOCKER => "Docker",
        EXTERNAL | "other" => "External",
        _ => "Mailpit",
    }
}

fn category(id: &str) -> &'static str {
    match id {
        "mysql" | "postgres" => "Database",
        "redis" => "Cache & Queue",
        "versitygw" | "silo" => "Object Storage",
        DOCKER => "Docker",
        EXTERNAL => "External",
        _ => "Mail",
    }
}

use crate::port_answers as in_use;

/// The next free port after `port`, for when another program holds it.
fn next_free(port: u16) -> Option<u16> {
    crate::free_port(&[], port + 1..port.saturating_add(100))
}

fn default_port(id: &str) -> u16 {
    match id {
        "mysql" => 3306,
        "postgres" => 5432,
        "redis" => 6379,
        "versitygw" => 7070,
        "silo" => 9000,
        DOCKER | EXTERNAL => 0,
        _ => 1025, // Mailpit SMTP
    }
}

/// The usual port of a kind's web page: Mailpit's inbox, S3 storage's console.
fn default_web_port(kind: &str) -> Option<u16> {
    match kind {
        "mailpit" => Some(8025),
        "versitygw" => Some(7071),
        "silo" => Some(9001),
        _ => None,
    }
}

/// The web page's port, for the kinds that have one.
pub fn web_port(cfg: &Config, id: &str) -> Option<u16> {
    let usual = default_web_port(kind_of(cfg, id).ok()?)?;
    Some(
        cfg.services
            .get(id)
            .and_then(|s| s.web_port)
            .unwrap_or(usual),
    )
}

/// S3 storage's one account and the bucket its first start makes. Fixed: it
/// listens on 127.0.0.1 only, and the .env lines show them anyway.
pub const S3_ACCESS_KEY: &str = "anvil";
pub const S3_SECRET_KEY: &str = "anvil-secret";
pub const S3_BUCKET: &str = "anvil";

pub fn port(cfg: &Config, id: &str) -> u16 {
    cfg.services
        .get(id)
        .and_then(|s| s.port)
        .unwrap_or_else(|| kind_of(cfg, id).map_or(0, default_port))
}

/// The version a service runs.
pub fn version(cfg: &Config, id: &str) -> String {
    cfg.services
        .get(id)
        .and_then(|s| s.version.clone())
        .unwrap_or_else(|| kind_of(cfg, id).map_or("", default_version).to_string())
}

/// The program folder a service runs from.
pub fn program_dir(cfg: &Config, id: &str) -> Result<PathBuf> {
    Ok(dir(kind_of(cfg, id)?, &version(cfg, id)))
}

/// Programs live in `services/<kind>/<version>/`.
fn dir(kind: &str, version: &str) -> PathBuf {
    let root = kind_root(kind);
    // Best effort for a path; `migrate_kind` before a start or an install says why it failed.
    let _ = migrate(&root);
    root.join(version)
}

fn kind_root(kind: &str) -> PathBuf {
    home().join("services").join(kind)
}

/// `migrate` for one kind, with what went wrong.
fn migrate_kind(kind: &str) -> Result<()> {
    migrate(&kind_root(kind))
        .with_context(|| format!("couldn't move {kind} into its version folder"))
}

/// Before versions, a kind's program sat directly in `services/<kind>/`; move it
/// into its version folder. Done in steps through `<kind>.migrating`, so a move
/// that stopped halfway is finished on the next call instead of leaving it there.
fn migrate(root: &Path) -> Result<()> {
    let tmp = root.with_extension("migrating");
    let version = |dir: &Path| -> Option<String> {
        let v = fs::read_to_string(dir.join("VERSION")).ok()?;
        let v = v.trim();
        (!v.is_empty() && !v.contains('/') && !v.starts_with('.')).then(|| v.to_string())
    };
    if !tmp.exists() {
        if version(root).is_none() {
            return Ok(());
        }
        fs::rename(root, &tmp)
            .with_context(|| format!("couldn't rename {} to {}", root.display(), tmp.display()))?;
    }
    let v = version(&tmp).with_context(|| format!("{} has no VERSION", tmp.display()))?;
    fs::create_dir_all(root).with_context(|| format!("couldn't create {}", root.display()))?;
    let to = root.join(v);
    fs::rename(&tmp, &to)
        .with_context(|| format!("couldn't move {} to {}", tmp.display(), to.display()))
}

/// Installed versions of a kind, newest first.
pub fn installed_versions(kind: &str) -> Vec<String> {
    versions(kind)
        .iter()
        .filter(|v| installed(kind, v))
        .map(|v| v.to_string())
        .collect()
}

pub fn data(id: &str) -> PathBuf {
    home().join("data").join(id)
}

fn binary(kind: &str, version: &str) -> PathBuf {
    let d = dir(kind, version);
    let exe = crate::platform::exe;
    match kind {
        "mysql" => d.join("bin").join(exe("mysqld")),
        "postgres" => d.join("bin").join(exe("postgres")),
        "redis" if cfg!(windows) => d.join("garnet").join("GarnetServer.exe"),
        "redis" => d.join("bin/redis-server"),
        "versitygw" => d.join(exe("versitygw")),
        "silo" => d.join(exe("silo")),
        _ => d.join(exe("mailpit")),
    }
}

fn check(id: &str) -> Result<()> {
    if !SERVICES.contains(&id) {
        bail!(
            "Unknown service type {id}; use one of: {}",
            SERVICES.join(", ")
        );
    }
    Ok(())
}

/// The service kind behind an instance id.
pub fn kind_of(cfg: &Config, id: &str) -> Result<&'static str> {
    if let Some(k) = SERVICES.iter().find(|k| **k == id) {
        return Ok(k);
    }
    let kind = cfg.services.get(id).and_then(|s| s.kind.as_deref());
    SERVICES
        .into_iter()
        .chain([DOCKER, EXTERNAL])
        .find(|k| Some(*k) == kind)
        .with_context(|| format!("No service named {id}"))
}

/// Every added service, by name.
pub fn instances(cfg: &Config) -> Vec<String> {
    cfg.services
        .keys()
        .filter(|id| kind_of(cfg, id).is_ok())
        .cloned()
        .collect()
}

#[derive(Serialize)]
pub struct Kind {
    pub kind: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub installed: bool,
    pub versions: &'static [&'static str],
    pub default_version: &'static str,
    pub installed_versions: Vec<String>,
    /// Name and port the Add Service sheet starts with.
    pub suggested_name: String,
    pub suggested_port: u16,
    /// The kind's usual port; differs from `suggested_port` when that one is taken.
    pub default_port: u16,
    /// Each version's license, and when it was accepted (None: not yet).
    pub licenses: Vec<(String, License, Option<String>)>,
    /// Versions this Mac is too old for, with why ("MySQL 8.4.11 needs macOS 14…").
    pub unsupported: BTreeMap<String, String>,
}

/// What can be added, with a free name and port for each.
pub fn kinds(cfg: &Config) -> Vec<Kind> {
    let taken = ports_taken(cfg, "");
    // At once: each free port is a connection that Windows takes `port_answers`' 250 ms
    // to give up on, one after another 1.5 s before the Add service sheet opened.
    let ports: Vec<u16> = std::thread::scope(|s| {
        let probes: Vec<_> = SERVICES
            .into_iter()
            .map(|kind| {
                let taken = &taken;
                s.spawn(move || free_port(taken, default_port(kind)))
            })
            .collect();
        probes
            .into_iter()
            .zip(SERVICES)
            .map(|(p, kind)| p.join().unwrap_or(default_port(kind)))
            .collect()
    });
    SERVICES
        .into_iter()
        .zip(ports)
        .map(|(kind, suggested_port)| Kind {
            kind,
            name: name(kind),
            category: category(kind),
            installed: installed(kind, default_version(kind)),
            versions: versions(kind),
            default_version: default_version(kind),
            installed_versions: installed_versions(kind),
            suggested_name: free_name(cfg, kind),
            suggested_port,
            default_port: default_port(kind),
            licenses: versions(kind)
                .iter()
                .map(|v| {
                    let accepted = license_accepted(cfg, kind, v).map(String::from);
                    (v.to_string(), license(kind, v), accepted)
                })
                .collect(),
            unsupported: versions(kind)
                .iter()
                .filter_map(|v| {
                    let why = crate::platform::needs_newer_macos(name(kind), kind, v)?;
                    Some((v.to_string(), why))
                })
                .collect(),
        })
        .collect()
}

const ADJECTIVES: [&str; 24] = [
    "bold", "bright", "brisk", "calm", "eager", "gentle", "golden", "keen", "lucky", "noble",
    "proud", "quick", "quiet", "rapid", "sharp", "silver", "solid", "steady", "swift", "tidy",
    "warm", "wise", "lively", "sturdy",
];
const NOUNS: [&str; 24] = [
    "anvil", "bellows", "blade", "bronze", "chisel", "cinder", "copper", "crucible", "ember",
    "flint", "forge", "hammer", "ingot", "iron", "kiln", "rivet", "spark", "steel", "tongs",
    "furnace", "smelter", "nail", "chain", "bolt",
];

/// A readable name like `redis-swift-ember` that no service has yet.
fn free_name(cfg: &Config, kind: &str) -> String {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() as usize ^ d.as_secs() as usize);
    (0..ADJECTIVES.len() * NOUNS.len())
        .map(|i| {
            let n = seed.wrapping_add(i.wrapping_mul(7919));
            format!(
                "{kind}-{}-{}",
                ADJECTIVES[n % ADJECTIVES.len()],
                NOUNS[(n / ADJECTIVES.len()) % NOUNS.len()]
            )
        })
        .chain((2..).map(|i| format!("{kind}-{i}")))
        .find(|n| !cfg.services.contains_key(n))
        .unwrap()
}

/// `from` or the next port no service and no other program uses.
fn free_port(taken: &[u16], from: u16) -> u16 {
    crate::free_port(taken, from..u16::MAX).unwrap_or(from)
}

/// Whether a version of a kind's program is installed.
pub fn installed(kind: &str, version: &str) -> bool {
    binary(kind, version).exists()
}

/// Ports every other instance uses (service and web), for clash checks.
/// Ports a service can't get: other services', and Anvil's own (which a connection
/// can't always tell are taken: `port_held`).
fn ports_taken(cfg: &Config, except: &str) -> Vec<u16> {
    instances(cfg)
        .iter()
        .filter(|i| *i != except && kind_of(cfg, i).is_ok_and(|k| k != EXTERNAL))
        .flat_map(|i| [Some(port(cfg, i)), web_port(cfg, i)])
        .flatten()
        .chain([cfg.http_port, cfg.https_port, cfg.dns_port])
        .collect()
}

/// Add a service: `name` defaults to the kind (`redis`, then `redis-2`…),
/// `port` to its usual one or the next free. Returns the name.
pub fn add(
    cfg: &mut Config,
    kind: &str,
    name: Option<&str>,
    port: Option<u16>,
    version: Option<&str>,
) -> Result<String> {
    let id = insert(cfg, kind, name, port, version)?;
    save(cfg)?;
    Ok(id)
}

fn insert(
    cfg: &mut Config,
    kind: &str,
    name: Option<&str>,
    port: Option<u16>,
    version: Option<&str>,
) -> Result<String> {
    check(kind)?;
    let version = version.unwrap_or(default_version(kind));
    if !versions(kind).contains(&version) {
        bail!(
            "Anvil offers {} {}",
            self::name(kind),
            versions(kind).join(", ")
        );
    }
    if let Some(why) = crate::platform::needs_newer_macos(self::name(kind), kind, version) {
        bail!(why);
    }
    let id = new_id(cfg, kind, name)?;
    let mut taken = ports_taken(cfg, "");
    let port = match port {
        Some(p) => {
            check_port(cfg, "", p)?;
            // Said now rather than after a download that can take minutes.
            if in_use(p) {
                bail!("Port {p} is in use by another program; pick another one");
            }
            p
        }
        None => free_port(&taken, default_port(kind)),
    };
    taken.push(port);
    let web = default_web_port(kind).map(|p| free_port(&taken, p));
    cfg.services.insert(
        id.clone(),
        ServiceConfig {
            kind: Some(kind.into()),
            enabled: false,
            port: Some(port),
            web_port: web,
            version: Some(version.into()),
            ..Default::default()
        },
    );
    Ok(id)
}

/// `name`, or a free one like `<base>-swift-ember`, checked and not taken yet.
fn new_id(cfg: &Config, base: &str, name: Option<&str>) -> Result<String> {
    let id = name.map_or_else(|| free_name(cfg, base), str::to_string);
    crate::validate::service_id(&id)?;
    if cfg.services.contains_key(&id) {
        bail!("There's already a service called {id}");
    }
    Ok(id)
}

/// Add a Docker service: `image`, one Anvil runs (its container is made at the first
/// start), or `container`, one that is there already. `port` is the one on this computer,
/// publishing `container_port` (default the same); `env` is `KEY=value` lines. Returns the name.
pub fn add_docker(
    cfg: &mut Config,
    name: Option<&str>,
    image: Option<&str>,
    container: Option<&str>,
    port: Option<u16>,
    container_port: Option<u16>,
    env: &[String],
) -> Result<String> {
    let id = insert_docker(cfg, name, image, container, port, container_port, env)?;
    save(cfg)?;
    Ok(id)
}

fn insert_docker(
    cfg: &mut Config,
    name: Option<&str>,
    image: Option<&str>,
    container: Option<&str>,
    port: Option<u16>,
    container_port: Option<u16>,
    env: &[String],
) -> Result<String> {
    let docker = match (image, container) {
        (Some(image), None) => {
            if !docker_ref(image) {
                bail!("{image} isn't an image name, like mongo:7");
            }
            let p = port.context("Give the port it gets on this computer")?;
            check_port(cfg, "", p)?;
            if in_use(p) {
                bail!("Port {p} is in use by another program; pick another one");
            }
            for e in env {
                let key = e.split_once('=').map_or("", |(k, _)| k);
                let ok = key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                if !ok || e.contains('\n') {
                    bail!("Write each variable as KEY=value: {e}");
                }
            }
            Docker {
                image: Some(image.into()),
                container_port: Some(container_port.unwrap_or(p)),
                env: env.to_vec(),
                ..Default::default()
            }
        }
        (None, Some(c)) => {
            if !docker_ref(c) || c.contains([':', '/', '@']) {
                bail!("{c} isn't a container name");
            }
            if cfg
                .services
                .values()
                .any(|s| s.docker.as_ref().is_some_and(|d| d.container == c))
            {
                bail!("{c} is a service already");
            }
            Docker {
                container: c.into(),
                ..Default::default()
            }
        }
        _ => bail!("Give an image to run or a container to add"),
    };
    // `ghcr.io/org/mongo:7` and a container `my_mongo` suggest `mongo-…` and `my-mongo-…`.
    let base = image
        .or(container)
        .unwrap_or_default()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .split([':', '@'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let base = match base.starts_with(|c: char| c.is_ascii_lowercase()) {
        true => base.trim_end_matches('-').to_string(),
        false => DOCKER.to_string(),
    };
    // A container that is there keeps its own name when it can.
    let own = (image.is_none() && !cfg.services.contains_key(&base)).then_some(base.as_str());
    let id = new_id(cfg, &base, name.or(own))?;
    let docker = Docker {
        container: match image {
            Some(_) => format!("anvil-{id}"),
            None => docker.container,
        },
        ..docker
    };
    cfg.services.insert(
        id.clone(),
        ServiceConfig {
            kind: Some(DOCKER.into()),
            port: port.filter(|p| *p > 0),
            docker: Some(docker),
            ..Default::default()
        },
    );
    Ok(id)
}

/// An image or container name docker takes as one, never as an option.
fn docker_ref(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.len() <= 200
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-/:@".contains(c))
}

/// Add an external service at `ext.host` and `port`. Returns the name.
pub fn add_external(
    cfg: &mut Config,
    name: Option<&str>,
    ext: External,
    port: u16,
) -> Result<String> {
    let id = insert_external(cfg, name, ext, port)?;
    save(cfg)?;
    Ok(id)
}

fn insert_external(
    cfg: &mut Config,
    name: Option<&str>,
    ext: External,
    port: u16,
) -> Result<String> {
    if !EXTERNAL_KINDS.contains(&ext.kind.as_str()) {
        bail!(
            "Use one of {} for an external service",
            EXTERNAL_KINDS.join(", ")
        );
    }
    let host = ext.host.trim();
    let ok = host.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '[')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_:[]".contains(c));
    if !ok {
        bail!("Give the host as a name or address, like db.example.com");
    }
    if port == 0 {
        bail!("Give its port");
    }
    let blank = |v: Option<String>| v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let database = blank(ext.database);
    if let Some(db) = &database {
        crate::databases::check_db(db)?;
    }
    let base = match ext.kind.as_str() {
        "other" => EXTERNAL,
        k => k,
    };
    let id = new_id(cfg, base, name)?;
    cfg.services.insert(
        id.clone(),
        ServiceConfig {
            kind: Some(EXTERNAL.into()),
            port: Some(port),
            external: Some(External {
                host: host.into(),
                user: blank(ext.user),
                password: ext.password.filter(|p| !p.is_empty()),
                database,
                ..ext
            }),
            ..Default::default()
        },
    );
    Ok(id)
}

/// Rename a service that doesn't run; its data folder and log move along.
pub fn rename(cfg: &mut Config, id: &str, to: &str) -> Result<()> {
    if id == to {
        return Ok(());
    }
    rename_entry(cfg, id, to)?;
    if runs_somewhere(id) {
        bail!("Stop {id} first");
    }
    // A removed `to`'s kept data would become this one's.
    if data(to).exists() {
        bail!("There is data of an earlier {to}; pick another name");
    }
    for (from, into) in [(data(id), data(to)), (log_file(id), log_file(to))] {
        if from.exists() {
            fs::rename(from, into)?;
        }
    }
    save(cfg)
}

/// `rename`'s config part: the entry and the worktrees' copies made in it.
fn rename_entry(cfg: &mut Config, id: &str, to: &str) -> Result<()> {
    let kind = kind_of(cfg, id)?;
    new_id(cfg, kind, Some(to))?;
    let entry = cfg.services.remove(id).context("No service")?;
    cfg.services.insert(to.into(), entry);
    for w in cfg.worktrees.values_mut() {
        for (svc, _) in &mut w.copies {
            if svc == id {
                *svc = to.into();
            }
        }
    }
    Ok(())
}

/* ---------- Docker and external services: not Anvil's processes ---------- */

/// A container `docker ps --all` lists: the Add sheet offers them, and a Docker
/// service's state is its container's.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Container {
    pub name: String,
    pub image: String,
    /// `running`, `exited`, `created`…
    pub state: String,
    /// The first published port, on this computer and in the container.
    pub port: Option<u16>,
    pub container_port: Option<u16>,
}

fn docker(args: &[&str], timeout: Duration) -> Result<String> {
    crate::compose::run(&crate::compose::docker_bin(), Path::new("/"), args, timeout)
}

/// Read `docker ps --all --format '{{.Names}}\t{{.State}}\t{{.Image}}\t{{.Ports}}'`.
fn parse_ps(out: &str) -> Vec<Container> {
    out.lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (name, state, image) = (f.next()?, f.next()?, f.next()?);
            // "0.0.0.0:27017->27017/tcp, [::]:27017->27017/tcp".
            let published = f.next().unwrap_or("").split(", ").find_map(|p| {
                let (host, inside) = p.split_once("->")?;
                let host = host.rsplit(':').next()?.parse().ok()?;
                Some((host, inside.split('/').next()?.parse().ok()?))
            });
            Some(Container {
                name: name.into(),
                image: image.into(),
                state: state.into(),
                port: published.map(|p| p.0),
                container_port: published.map(|p| p.1),
            })
        })
        .collect()
}

/// Every container, stopped ones too, or why Docker can't say.
pub fn containers() -> Result<Vec<Container>> {
    let format = "{{.Names}}\t{{.State}}\t{{.Image}}\t{{.Ports}}";
    let out = docker(&["ps", "--all", "--format", format], Duration::from_secs(5))?;
    Ok(parse_ps(&out))
}

/// A slow look's last answer, kept by `probe`.
struct Probe<T> {
    at: Option<std::time::Instant>,
    last: Option<T>,
    busy: bool,
}
type Probes<T> = std::sync::Mutex<BTreeMap<String, Probe<T>>>;

/// The last answer of `look` for `key`, asked again on a thread once older than `age`, so
/// a poll never waits on Docker or the network; only a first look is waited for, `wait` at
/// most.
fn probe<T: Clone + Send + 'static>(
    cache: &'static Probes<T>,
    key: &str,
    age: Duration,
    wait: Duration,
    look: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let mut all = crate::lock(cache);
    let p = all.entry(key.into()).or_insert(Probe {
        at: None,
        last: None,
        busy: false,
    });
    if p.busy || p.at.is_some_and(|t| t.elapsed() < age) {
        return p.last.clone();
    }
    p.busy = true;
    let last = p.last.clone();
    drop(all);
    let (tx, rx) = std::sync::mpsc::channel();
    let key = key.to_string();
    std::thread::spawn(move || {
        let v = look();
        let fresh = Probe {
            at: Some(std::time::Instant::now()),
            last: Some(v.clone()),
            busy: false,
        };
        crate::lock(cache).insert(key, fresh);
        let _ = tx.send(v);
    });
    last.or_else(|| rx.recv_timeout(wait).ok())
}

type Listed = Result<Vec<Container>, String>;
static PS: Probes<Listed> = std::sync::Mutex::new(BTreeMap::new());

/// `containers`, at most 4 s old: one `docker ps` for every Docker service and poll.
fn docker_states() -> Listed {
    let look = || containers().map_err(|e| format!("{e:#}"));
    probe(
        &PS,
        "",
        Duration::from_secs(4),
        Duration::from_secs(3),
        look,
    )
    .unwrap_or(Ok(vec![]))
}

static REACH: Probes<bool> = std::sync::Mutex::new(BTreeMap::new());

/// Whether something answers at `host:port`, looked at most every 10 s.
fn answers(host: &str, port: u16) -> bool {
    let h = host.trim_matches(['[', ']']).to_string();
    let look = move || {
        use std::net::ToSocketAddrs;
        (h.as_str(), port)
            .to_socket_addrs()
            .ok()
            .and_then(|mut a| a.next())
            .is_some_and(|a| {
                std::net::TcpStream::connect_timeout(&a, Duration::from_millis(500)).is_ok()
            })
    };
    let key = format!("{host}:{port}");
    probe(
        &REACH,
        &key,
        Duration::from_secs(10),
        Duration::from_millis(600),
        look,
    )
    .unwrap_or(false)
}

/// Whether docker has a container by that name; an error when Docker can't say.
fn exists(container: &str) -> Result<bool> {
    match docker(
        &["container", "inspect", "--format", "{{.Id}}", container],
        Duration::from_secs(5),
    ) {
        Ok(_) => Ok(true),
        Err(e) if format!("{e:#}").contains("No such") => Ok(false),
        Err(e) => Err(e),
    }
}

/// `docker pull` an image that isn't here yet.
fn pull(image: &str) -> Result<()> {
    if docker(
        &["image", "inspect", "--format", "{{.Id}}", image],
        Duration::from_secs(10),
    )
    .is_err()
    {
        *crate::lock(&INSTALLING) = Some((image.into(), false));
        let done = docker(&["pull", image], Duration::from_secs(1800));
        *crate::lock(&INSTALLING) = None;
        done?;
    }
    Ok(())
}

/// The volume for an image's data folder: `anvil-cache` and `/data` make `anvil-cache-data`.
fn volume_name(container: &str, path: &str) -> String {
    let p: String = path
        .chars()
        .map(
            |c| match c.is_ascii_alphanumeric() || c == '.' || c == '_' {
                true => c,
                false => '-',
            },
        )
        .collect();
    format!("{container}-{}", p.trim_matches('-'))
}

/// `docker run` an image's container: on 127.0.0.1 only, labelled with the service, each
/// of the image's data folders (`VOLUME`) in a volume named after it, so a Remove that
/// keeps the data and an Add under the same name find it again.
fn create(id: &str, d: &Docker, image: &str, port: Option<u16>) -> Result<()> {
    pull(image)?;
    let format = "{{range $p, $_ := .Config.Volumes}}{{$p}}\n{{end}}";
    let paths = docker(
        &["image", "inspect", "--format", format, image],
        Duration::from_secs(10),
    )?;
    let mut args: Vec<String> = ["run", "-d", "--name", &d.container, "--label"]
        .map(String::from)
        .into();
    args.push(format!("dev.anvil.service={id}"));
    if let (Some(p), Some(inside)) = (port, d.container_port) {
        args.extend(["-p".into(), format!("127.0.0.1:{p}:{inside}")]);
    }
    for e in &d.env {
        args.extend(["-e".into(), e.clone()]);
    }
    for path in paths.lines().filter(|p| p.starts_with('/')) {
        args.extend([
            "-v".into(),
            format!("{}:{path}", volume_name(&d.container, path)),
        ]);
    }
    args.push(image.into());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    docker(&args, Duration::from_secs(120)).map(drop)
}

/// Start, stop or restart a service Anvil doesn't run as a process of its own: a Docker
/// one's container (an image's first start makes it). None for Anvil's own services.
pub fn outside_run(cfg: &Config, id: &str, action: &str) -> Option<Result<()>> {
    let s = cfg.services.get(id)?;
    if s.external.is_some() {
        return Some(Err(anyhow::anyhow!(
            "Anvil doesn't run {id}: it is a server elsewhere"
        )));
    }
    let d = s.docker.as_ref()?;
    let c = d.container.as_str();
    let done = match (action, &d.image) {
        ("start", Some(image)) => match exists(c) {
            Ok(false) => create(id, d, image, s.port),
            Ok(true) => docker(&["start", c], Duration::from_secs(60)).map(drop),
            Err(e) => Err(e),
        },
        ("start" | "stop" | "restart", _) => {
            docker(&[action, c], GRACE + Duration::from_secs(60)).map(drop)
        }
        _ => Err(anyhow::anyhow!("Unknown action: {action}")),
    };
    crate::lock(&PS).clear();
    Some(done)
}

/// Remove's Docker part, before `remove`: the container of an image Anvil runs is stopped
/// and deleted, its volumes too when `delete_data`. A container that was there before
/// stays as it is.
pub fn drop_container(cfg: &Config, id: &str, delete_data: bool) -> Result<()> {
    let Some(d) = cfg.services.get(id).and_then(|s| s.docker.as_ref()) else {
        return Ok(());
    };
    if d.image.is_none() || !exists(&d.container)? {
        return Ok(());
    }
    let c = d.container.as_str();
    let format = "{{range .Mounts}}{{if eq .Type \"volume\"}}{{.Name}}\n{{end}}{{end}}";
    let mounts = docker(
        &["container", "inspect", "--format", format, c],
        Duration::from_secs(5),
    )?;
    docker(&["stop", c], GRACE + Duration::from_secs(60))?;
    docker(&["rm", c], Duration::from_secs(60))?;
    crate::lock(&PS).clear();
    if delete_data {
        // Only the volumes Anvil named for it.
        let ours = format!("{c}-");
        for v in mounts.lines().filter(|v| v.starts_with(&ours)) {
            docker(&["volume", "rm", v], Duration::from_secs(60))?;
        }
    }
    Ok(())
}

/// How an app reaches a MySQL, PostgreSQL or Redis service: Anvil's own on 127.0.0.1, an
/// external one where it is.
pub struct Conn {
    pub kind: &'static str,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub database: Option<String>,
}

impl Conn {
    /// `scheme://user:password@host:port`, both percent-encoded.
    pub fn url(&self, scheme: &str) -> String {
        use crate::worktrees::encoded;
        let auth = match (self.user.as_str(), self.password.as_str()) {
            ("", "") => String::new(),
            (u, "") => format!("{}@", encoded(u)),
            (u, p) => format!("{}:{}@", encoded(u), encoded(p)),
        };
        format!("{scheme}://{auth}{}:{}", self.host, self.port)
    }
}

/// What a service speaks: its kind, or an external one's (`mysql`… or `other`).
pub fn speaks(cfg: &Config, id: &str) -> &'static str {
    match kind_of(cfg, id) {
        Ok(EXTERNAL) => cfg
            .services
            .get(id)
            .and_then(|s| s.external.as_ref())
            .and_then(|e| EXTERNAL_KINDS.into_iter().find(|k| *k == e.kind))
            .unwrap_or("other"),
        Ok(k) => k,
        Err(_) => "other",
    }
}

/// `Conn` for a service that speaks MySQL, PostgreSQL or Redis.
pub fn conn(cfg: &Config, id: &str) -> Option<Conn> {
    let kind = speaks(cfg, id);
    let user = match kind {
        "mysql" => "root",
        "postgres" => "postgres",
        "redis" => "",
        _ => return None,
    };
    let ext = cfg.services.get(id).and_then(|s| s.external.as_ref());
    Some(Conn {
        kind,
        host: ext.map_or_else(|| "127.0.0.1".into(), |e| e.host.clone()),
        port: port(cfg, id),
        user: ext.and_then(|e| e.user.clone()).unwrap_or(user.into()),
        password: ext.and_then(|e| e.password.clone()).unwrap_or_default(),
        database: ext.and_then(|e| e.database.clone()),
    })
}

/// Remove a service. Its data stays unless `delete_data`, so adding the same
/// name again finds the databases; the program stays for other services. A Docker
/// service's container goes with `drop_container` first.
pub fn remove(cfg: &mut Config, id: &str, delete_data: bool) -> Result<()> {
    if !cfg.services.contains_key(id) {
        bail!("No service named {id}");
    }
    crate::validate::service_id(id)?;
    let own = !matches!(kind_of(cfg, id), Ok(DOCKER | EXTERNAL));
    cfg.services.remove(id);
    save(cfg)?;
    if delete_data && own {
        match fs::remove_dir_all(data(id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

/// What `install` is at, for the Add sheet: "MySQL 8.4.2", whether it is built from
/// source, and how much of its download has come in.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Installing {
    pub what: String,
    pub build: bool,
    pub downloaded: Option<u64>,
}

static INSTALLING: std::sync::Mutex<Option<(String, bool)>> = std::sync::Mutex::new(None);

/// The running install, if one runs.
pub fn installing() -> Option<Installing> {
    let (what, build) = crate::lock(&INSTALLING).clone()?;
    Some(Installing {
        what,
        build,
        downloaded: crate::downloaded(),
    })
}

/// Download (or for Redis, build) a version into `~/.anvil/services/<kind>/<version>`.
pub fn install(id: &str, version: &str) -> Result<()> {
    check(id)?;
    if !versions(id).contains(&version) {
        bail!("Anvil offers {} {}", name(id), versions(id).join(", "));
    }
    if let Some(why) = crate::platform::needs_newer_macos(name(id), id, version) {
        bail!(why);
    }
    let build = id == "redis" && !cfg!(windows);
    *crate::lock(&INSTALLING) = Some((format!("{} {version}", name(id)), build));
    let done = install_now(id, version);
    *crate::lock(&INSTALLING) = None;
    done
}

fn install_now(id: &str, version: &str) -> Result<()> {
    let (_, caddy_plat) = platform()?;
    let mac = caddy_plat.starts_with("mac");
    let arm = caddy_plat.ends_with("arm64");
    let windows = cfg!(windows);
    // Windows downloads are zips; Windows' tar reads them (`fetch_tgz`).
    let archive = if windows { "zip" } else { "tar.gz" };
    replace_dir(&dir(id, version), |d| {
        match id {
            "mysql" => {
                // Linux: the glibc "minimal" builds, x86_64 only (MySQL makes none for ARM).
                let linux = !mac && !windows;
                if linux && arm {
                    bail!("MySQL publishes no minimal build for Linux on ARM");
                }
                let arch = if windows {
                    "winx64"
                } else if linux {
                    "linux-x86_64"
                } else if arm {
                    "arm64"
                } else {
                    "x86_64"
                };
                let minor = version.rsplit_once('.').map_or(version, |m| m.0);
                let file = if windows {
                    format!("mysql-{version}-winx64.zip")
                } else if linux {
                    // 8.0 is built against glibc 2.17, later versions 2.28.
                    let glibc = if minor == "8.0" { "2.17" } else { "2.28" };
                    format!("mysql-{version}-linux-glibc{glibc}-x86_64-minimal.tar.xz")
                } else {
                    format!("mysql-{version}-macos15-{arch}.tar.gz")
                };
                let url = format!("https://cdn.mysql.com/Downloads/MySQL-{minor}/{file}");
                let sum = MYSQL_SHA256
                    .iter()
                    .find(|(v, a, _)| *v == version && *a == arch)
                    .map(|(_, _, s)| *s)
                    .with_context(|| format!("No pinned checksum for {file}"))?;
                fetch_tgz(&url, d, true, Some(sum))?;
                #[cfg(unix)]
                if linux {
                    build_mysql_libs(&d.join("lib/private"))?;
                }
                Ok(())
            }
            "postgres" => {
                let target = match (mac, arm) {
                    _ if windows => "x86_64-pc-windows-msvc",
                    (true, true) => "aarch64-apple-darwin",
                    (true, false) => "x86_64-apple-darwin",
                    (false, true) => "aarch64-unknown-linux-gnu",
                    (false, false) => "x86_64-unknown-linux-gnu",
                };
                let file = format!("postgresql-{version}-{target}.{archive}");
                let url = format!(
                    "https://github.com/theseus-rs/postgresql-binaries/releases/download/{version}/{file}"
                );
                let sum = published_sum(&format!("{url}.sha256"), &file)?;
                fetch_tgz(&url, d, true, Some(&sum))?;
                #[cfg(unix)]
                if !mac {
                    build_postgres_libxml2(&d.join("lib"))?;
                }
                Ok(())
            }
            "redis" if windows => install_garnet(d, version),
            "redis" => build_redis(d, version),
            "versitygw" => {
                let os = if windows {
                    "Windows"
                } else if mac {
                    "Darwin"
                } else {
                    "Linux"
                };
                let arch = if arm { "arm64" } else { "x86_64" };
                let file = format!("versitygw_v{version}_{os}_{arch}.{archive}");
                let base =
                    format!("https://github.com/versity/versitygw/releases/download/v{version}");
                let sum = published_sum(&format!("{base}/checksums.txt"), &file)?;
                fetch_tgz(&format!("{base}/{file}"), d, true, Some(&sum))
            }
            "silo" => {
                let os = if windows {
                    "windows"
                } else if mac {
                    "darwin"
                } else {
                    "linux"
                };
                let arch = if arm { "arm64" } else { "amd64" };
                let file = format!("silo_{version}.0.0_{os}_{arch}.tar.gz");
                let base = format!(
                    "https://github.com/pgsty/silo/releases/download/{}",
                    silo_tag(version)
                );
                let sums = format!("{base}/silo_{version}.0.0_checksums.txt");
                let sum = published_sum(&sums, &file)?;
                fetch_tgz(&format!("{base}/{file}"), d, false, Some(&sum))
            }
            _ => {
                let os = if windows {
                    "windows"
                } else if mac {
                    "darwin"
                } else {
                    "linux"
                };
                let arch = if arm { "arm64" } else { "amd64" };
                let file = format!("mailpit-{os}-{arch}.{archive}");
                let sum = github_digest("axllent/mailpit", &format!("v{version}"), &file)?;
                fetch_tgz(
                    &format!(
                        "https://github.com/axllent/mailpit/releases/download/v{version}/{file}"
                    ),
                    d,
                    false,
                    Some(&sum),
                )
            }
        }?;
        fs::write(d.join("VERSION"), version)?;
        Ok(())
    })
}

/// SILO's release tag for its version number: 20261018000000 is
/// RELEASE.2026-10-18T00-00-00Z.
fn silo_tag(v: &str) -> String {
    let p = |a: usize, b: usize| v.get(a..b).unwrap_or("");
    let (y, mo, d) = (p(0, 4), p(4, 6), p(6, 8));
    let (h, mi, s) = (p(8, 10), p(10, 12), p(12, 14));
    format!("RELEASE.{y}-{mo}-{d}T{h}-{mi}-{s}Z")
}

/// Mailpit publishes no checksums file; GitHub records a SHA-256 of every
/// release asset at upload, so check against that.
fn github_digest(repo: &str, tag: &str, file: &str) -> Result<String> {
    let release: serde_json::Value = serde_json::from_str(&fetch_text(&format!(
        "https://api.github.com/repos/{repo}/releases/tags/{tag}"
    ))?)?;
    release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["name"] == file)
        .and_then(|a| a["digest"].as_str()?.strip_prefix("sha256:"))
        .map(String::from)
        .with_context(|| format!("GitHub lists no checksum for {file}"))
}

/// Windows' Redis: Garnet's release for x64 in `<prefix>/garnet`, and the .NET runtime it
/// needs (it ships without one) in `<prefix>/dotnet`, from Microsoft's release list with
/// its SHA-512. Garnet's own file is checked against GitHub's digest.
fn install_garnet(prefix: &Path, version: &str) -> Result<()> {
    let file = "win-x64-based-readytorun.zip";
    let sum = github_digest("microsoft/garnet", &format!("v{version}"), file)?;
    let tmp = prefix.join("garnet.unpack");
    fetch_tgz(
        &format!("https://github.com/microsoft/garnet/releases/download/v{version}/{file}"),
        &tmp,
        false,
        Some(&sum),
    )?;
    // The server sits in a folder named for its .NET version (net10.0).
    let server = walk_find(&tmp, "GarnetServer.exe")
        .with_context(|| format!("{file} has no GarnetServer.exe"))?;
    fs::rename(server.parent().context("no folder")?, prefix.join("garnet"))?;
    let _ = fs::remove_dir_all(&tmp);

    let meta: serde_json::Value = serde_json::from_str(&fetch_text(&format!(
        "https://builds.dotnet.microsoft.com/dotnet/release-metadata/{GARNET_DOTNET}/releases.json"
    ))?)?;
    let latest = meta["latest-runtime"]
        .as_str()
        .context("no .NET runtime release")?;
    let runtime = meta["releases"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["runtime"]["version"] == latest)
        .and_then(|r| r["runtime"]["files"].as_array())
        .into_iter()
        .flatten()
        .find(|f| f["name"] == "dotnet-runtime-win-x64.zip")
        .context("no .NET runtime for Windows x64")?;
    let (url, hash) = (
        runtime["url"].as_str().unwrap_or_default(),
        runtime["hash"].as_str().unwrap_or_default(),
    );
    if !url.starts_with("https://builds.dotnet.microsoft.com/") || hash.len() != 128 {
        bail!(".NET's release list names an unexpected download");
    }
    fetch_tgz(url, &prefix.join("dotnet"), false, Some(hash))
}

/// The first file named `name` under `dir`, depth first.
fn walk_find(dir: &Path, name: &str) -> Option<PathBuf> {
    for e in fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if let Some(f) = walk_find(&p, name) {
                return Some(f);
            }
        } else if p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
    }
    None
}

/// Redis publishes no macOS binaries, so build it (needs the Xcode command line tools).
fn build_redis(prefix: &std::path::Path, version: &str) -> Result<()> {
    let src = home().join("build").join(format!("redis-{version}"));
    let _ = fs::remove_dir_all(&src);
    let file = format!("redis-{version}.tar.gz");
    let sum = published_sum(
        "https://raw.githubusercontent.com/redis/redis-hashes/master/README",
        &file,
    )?;
    fetch_tgz(
        &format!("https://download.redis.io/releases/{file}"),
        &src,
        true,
        Some(&sum),
    )?;
    let jobs = std::thread::available_parallelism().map_or(4, |n| n.get());
    // Only the server and CLI: the bundled modules need a newer GNU Make than macOS ships.
    run(crate::platform::command("make")
        .args(["-C", "src", &format!("-j{jobs}"), "BUILD_TLS=no", "redis-server", "redis-cli"])
        .current_dir(&src))
    .context("Building Redis failed — are the Xcode command line tools installed? (xcode-select --install)")?;
    fs::create_dir_all(prefix.join("bin"))?;
    for bin in ["redis-server", "redis-cli"] {
        fs::copy(src.join("src").join(bin), prefix.join("bin").join(bin))?;
    }
    let version = crate::platform::command(prefix.join("bin/redis-server"))
        .arg("--version")
        .output()?;
    let v = String::from_utf8_lossy(&version.stdout);
    let v = v
        .split_whitespace()
        .find_map(|w| w.strip_prefix("v="))
        .unwrap_or("stable");
    fs::write(prefix.join("REDIS_VERSION"), v)?;
    let _ = fs::remove_dir_all(src);
    Ok(())
}

/// The two system libraries Linux's mysqld needs and few distributions have: libaio
/// (Ubuntu 24.04 renamed its to libaio.so.1t64) and libnuma. Pinned sources: the
/// projects publish no checksums, so Debian's (signed .dsc) and Fedora's (dist-git).
#[cfg(unix)]
const LIBAIO: (&str, &str) = (
    "https://deb.debian.org/debian/pool/main/liba/libaio/libaio_0.3.113.orig.tar.gz",
    "2c44d1c5fd0d43752287c9ae1eb9c023f04ef848ea8d4aafa46e9aedb678200b",
);
#[cfg(unix)]
const NUMACTL: (&str, &str) = (
    "https://github.com/numactl/numactl/releases/download/v2.0.19/numactl-2.0.19.tar.gz",
    "f2672a0381cb59196e9c246bf8bcc43d5568bc457700a697f1a1df762b9af884",
);

/// Build libaio and libnuma into `private`, MySQL's own library folder, which mysqld
/// looks in first (its RUNPATH is `$ORIGIN/../lib/private`): no system package needed.
#[cfg(unix)]
fn build_mysql_libs(private: &std::path::Path) -> Result<()> {
    println!("Building libaio and libnuma, which MySQL needs on Linux (a few seconds)…");
    let src = home().join("build").join("mysql-libs");
    let _ = fs::remove_dir_all(&src);
    let tools = "Building MySQL's libraries failed — are gcc and make installed?";
    let aio = src.join("libaio");
    fetch_tgz(LIBAIO.0, &aio, true, Some(LIBAIO.1))?;
    run(crate::platform::command("make")
        .args(["-s", "-C", "src"])
        .current_dir(&aio))
    .context(tools)?;
    let numa = src.join("numactl");
    fetch_tgz(NUMACTL.0, &numa, true, Some(NUMACTL.1))?;
    run(crate::platform::command("./configure")
        .arg("-q")
        .current_dir(&numa))
    .context(tools)?;
    run(crate::platform::command("make")
        .args(["-s", "libnuma.la"])
        .current_dir(&numa))
    .context(tools)?;
    // The soname files are links; the copy is the library itself.
    fs::copy(aio.join("src/libaio.so.1.0.2"), private.join("libaio.so.1"))?;
    fs::copy(
        numa.join(".libs/libnuma.so.1.0.0"),
        private.join("libnuma.so.1"),
    )?;
    let _ = fs::remove_dir_all(src);
    // The mysql client wants libncurses.so.6; Arch only has the wide-character build,
    // which serves the same calls.
    let libs = system_libs();
    if system_lib(&libs, "libncurses.so.6").is_none()
        && let Some(wide) = system_lib(&libs, "libncursesw.so.6")
    {
        std::os::unix::fs::symlink(wide, private.join("libncurses.so.6"))?;
    }
    Ok(())
}

/// The shared libraries the system has, as `ldconfig -p` lists them.
#[cfg(unix)]
fn system_libs() -> String {
    ["ldconfig", "/sbin/ldconfig"]
        .iter()
        .find_map(|l| crate::platform::command(l).arg("-p").output().ok())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Where the system keeps `soname`, from `system_libs`' listing.
#[cfg(unix)]
fn system_lib<'a>(ldconfig: &'a str, soname: &str) -> Option<&'a str> {
    ldconfig
        .lines()
        .filter(|l| l.split_whitespace().next() == Some(soname))
        .find_map(|l| l.split_once(" => ").map(|(_, p)| p.trim()))
}

/// libxml2 2.13, the last to be libxml2.so.2, which Linux's PostgreSQL needs. GNOME
/// publishes its SHA-256.
#[cfg(unix)]
const LIBXML2: (&str, &str) = (
    "https://download.gnome.org/sources/libxml2/2.13/libxml2-2.13.9.tar.xz",
    "a2c9ae7b770da34860050c309f903221c67830c86e4a7e760692b803df95143a",
);

/// PostgreSQL's libxml2.so.2 in its own `lib` folder, which it looks in first (its
/// RUNPATH is `$ORIGIN/../lib`), when the system has none: Arch's libxml2 2.14 and
/// later is libxml2.so.16.
#[cfg(unix)]
fn build_postgres_libxml2(lib: &std::path::Path) -> Result<()> {
    if system_lib(&system_libs(), "libxml2.so.2").is_some() {
        return Ok(());
    }
    println!("Building libxml2, which PostgreSQL needs on this Linux (a few seconds)…");
    let src = home().join("build").join("libxml2");
    let _ = fs::remove_dir_all(&src);
    fetch_tgz(LIBXML2.0, &src, true, Some(LIBXML2.1))?;
    let tools = "Building libxml2 for PostgreSQL failed — are gcc and make installed?";
    // Only what PostgreSQL's XML functions use: no other library to find.
    run(crate::platform::command("./configure")
        .args(["-q", "--without-python", "--without-icu", "--without-lzma"])
        .args([
            "--without-zlib",
            "--without-readline",
            "--without-http",
            "--without-modules",
        ])
        .current_dir(&src))
    .context(tools)?;
    let jobs = std::thread::available_parallelism().map_or(4, |n| n.get());
    run(crate::platform::command("make")
        .args(["-s", &format!("-j{jobs}"), "libxml2.la"])
        .current_dir(&src))
    .context(tools)?;
    fs::copy(
        src.join(".libs/libxml2.so.2.13.9"),
        lib.join("libxml2.so.2"),
    )?;
    let _ = fs::remove_dir_all(src);
    Ok(())
}

/// Download a service's program version if it isn't there yet.
pub fn ensure_installed(cfg: &Config, id: &str) -> Result<()> {
    if let Some(s) = cfg.services.get(id)
        && (s.docker.is_some() || s.external.is_some())
    {
        // A Docker service's image is pulled now, not at its first start.
        let image = s.docker.as_ref().and_then(|d| d.image.as_deref());
        return image.map_or(Ok(()), pull);
    }
    let (kind, v) = (kind_of(cfg, id)?, version(cfg, id));
    migrate_kind(kind)?;
    if installed(kind, &v) {
        return Ok(());
    }
    install(kind, &v)
}

/// Remove one version of a program; service data is never touched.
pub fn uninstall(kind: &str, version: &str) -> Result<()> {
    check(kind)?;
    if !versions(kind).contains(&version) {
        bail!("Unknown {} version {version}", name(kind));
    }
    fs::remove_dir_all(dir(kind, version))
        .with_context(|| format!("{} {version} is not installed", name(kind)))
}

/// Replace a service's tags; blanks and duplicates are dropped.
pub fn set_tags(cfg: &mut Config, id: &str, tags: &[String]) -> Result<()> {
    let mut clean: Vec<String> = vec![];
    for t in tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
        if t.len() > 30 || t.contains(',') {
            bail!("Keep tags short and without commas");
        }
        if !clean.iter().any(|c| c == t) {
            clean.push(t.to_string());
        }
    }
    entry(cfg, id)?.tags = clean;
    save(cfg)
}

/// Which applications use a service.
pub fn set_apps(cfg: &mut Config, id: &str, apps: &[String]) -> Result<()> {
    let mut list: Vec<String> = vec![];
    for a in apps.iter().filter(|a| !a.is_empty()) {
        if !list.contains(a) {
            list.push(a.clone());
        }
    }
    entry(cfg, id)?.apps = list;
    save(cfg)
}

fn entry<'a>(cfg: &'a mut Config, id: &str) -> Result<&'a mut ServiceConfig> {
    cfg.services
        .get_mut(id)
        .with_context(|| format!("No service named {id}"))
}

/// What an app puts in `.env` to use this service (Laravel names plus a URL).
pub fn env_lines(cfg: &Config, id: &str) -> String {
    if let Some(c) = conn(cfg, id) {
        let (h, p, u, pw) = (&c.host, c.port, &c.user, &c.password);
        let db = c.database.as_deref();
        let named = db.map_or(String::new(), |d| format!("DB_DATABASE={d}\n"));
        return match c.kind {
            "mysql" => format!(
                "DB_CONNECTION=mysql\nDB_HOST={h}\nDB_PORT={p}\nDB_USERNAME={u}\nDB_PASSWORD={pw}\n{named}DATABASE_URL={}/{}",
                c.url("mysql"),
                db.unwrap_or("")
            ),
            "postgres" => format!(
                "DB_CONNECTION=pgsql\nDB_HOST={h}\nDB_PORT={p}\nDB_USERNAME={u}\nDB_PASSWORD={pw}\n{named}DATABASE_URL={}/{}",
                c.url("postgres"),
                db.unwrap_or("postgres")
            ),
            _ => {
                let user = (!u.is_empty()).then(|| format!("REDIS_USERNAME={u}\n"));
                let pass = (!pw.is_empty()).then(|| format!("REDIS_PASSWORD={pw}\n"));
                format!(
                    "REDIS_HOST={h}\nREDIS_PORT={p}\n{}{}REDIS_URL={}",
                    user.unwrap_or_default(),
                    pass.unwrap_or_default(),
                    c.url("redis")
                )
            }
        };
    }
    let p = port(cfg, id);
    match kind_of(cfg, id).unwrap_or(EXTERNAL) {
        DOCKER | EXTERNAL => String::new(),
        "versitygw" | "silo" => format!(
            "AWS_ACCESS_KEY_ID={S3_ACCESS_KEY}\nAWS_SECRET_ACCESS_KEY={S3_SECRET_KEY}\nAWS_DEFAULT_REGION=us-east-1\nAWS_BUCKET={S3_BUCKET}\nAWS_ENDPOINT=http://127.0.0.1:{p}\nAWS_USE_PATH_STYLE_ENDPOINT=true"
        ),
        _ => format!("MAIL_MAILER=smtp\nMAIL_HOST=127.0.0.1\nMAIL_PORT={p}"),
    }
}

/// `dir/name` as a file inside `dir`: `None` when there is none, else its path with links
/// followed. A link out of `dir` (`.env -> ~/.ssh/config`), a dangling one and anything
/// that isn't a file are refused, never followed.
fn env_file(dir: &Path, name: &str) -> Result<Option<PathBuf>> {
    let real = inside(dir, name)?;
    if real.as_ref().is_some_and(|r| !r.is_file()) {
        bail!("{} isn't a file", dir.join(name).display());
    }
    Ok(real)
}

/// `dir/name` inside `dir`: `None` when there is none, else its path with links followed. A
/// link out of `dir` and a dangling one are refused, never followed.
fn inside(dir: &Path, name: &str) -> Result<Option<PathBuf>> {
    let file = dir.join(name);
    let meta = match std::fs::symlink_metadata(&file) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("Can't read {}", file.display())),
    };
    if !meta.is_symlink() {
        return Ok(Some(file));
    }
    let Ok(target) = crate::platform::canonicalize(&file) else {
        bail!("{} links to a file that doesn't exist", file.display());
    };
    if !crate::platform::canonicalize(dir).is_ok_and(|d| target.starts_with(d)) {
        bail!("{} links outside the app folder", file.display());
    }
    Ok(Some(target))
}

/// Laravel's default SQLite database, `database/database.sqlite`, when its folder is one in
/// the app (`inside`): a `database` linked out of it, dangling or not a folder is refused.
fn sqlite_file(dir: &Path) -> Result<PathBuf> {
    let Some(folder) = inside(dir, "database")? else {
        bail!("{} has no database folder", dir.display());
    };
    if !folder.is_dir() {
        bail!("{} isn't a folder", dir.join("database").display());
    }
    Ok(folder.join("database.sqlite"))
}

/// Before Set up's migrate, which with --no-interaction won't create a missing SQLite
/// database: an empty `database/database.sqlite` (`sqlite_file`). One there already, a link
/// too, is never written over.
pub fn create_sqlite(dir: &Path) -> Result<()> {
    let file = sqlite_file(dir)?;
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
    {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            Err(e).with_context(|| format!("Can't create {}", file.display()))
        }
        _ => Ok(()),
    }
}

/// Set up's `cp .env.example .env`, without a shell: an `.env.example` linked out of `dir`
/// is refused (`env_file`), and a `.env` there already, a link too, is never written over.
pub fn copy_env_example(dir: &Path) -> Result<()> {
    let Some(example) = env_file(dir, ".env.example")? else {
        bail!("{} has no .env.example", dir.display());
    };
    let text =
        std::fs::read(&example).with_context(|| format!("Can't read {}", example.display()))?;
    let new = dir.join(".env");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&new)
        .with_context(|| format!("Can't write {}", new.display()))?;
    std::io::Write::write_all(&mut f, &text)
        .with_context(|| format!("Can't write {}", new.display()))
}

/// Set up's `.env` steps (`packages::setup`): whether `cp .env.example .env` is needed (no
/// `.env`, an `.env.example` to copy), whether `key:generate` is (no APP_KEY in the `.env`
/// there or to be copied) and whether `migrate` is (the `.env` there or to be copied says
/// `DB_CONNECTION=sqlite` without a DB_DATABASE line or a DB_URL, and `sqlite_file` is
/// missing or an empty file, not a link; an empty `DB_DATABASE=` is no default to Laravel, it
/// opens the app folder and fails). One `env_file` refuses gets none: Set up would only fail on it.
pub fn env_steps(dir: &Path) -> (bool, bool, bool) {
    let env = env_file(dir, ".env");
    let example = env_file(dir, ".env.example");
    let copy = matches!(env, Ok(None)) && matches!(example, Ok(Some(_)));
    let text = match (&env, &example) {
        (Ok(Some(f)), _) | (Ok(None), Ok(Some(f))) => fs::read_to_string(f).unwrap_or_default(),
        _ => String::new(),
    };
    let key = match env {
        Ok(Some(_)) => !last_value(&text, "APP_KEY").is_some_and(|v| !v.is_empty()),
        Ok(None) => copy,
        Err(_) => false,
    };
    let database = last_value(&text, "DB_CONNECTION") == Some("sqlite")
        && last_value(&text, "DB_DATABASE").is_none()
        && last_value(&text, "DB_URL").is_none_or(str::is_empty)
        && sqlite_file(dir)
            .is_ok_and(|f| !fs::symlink_metadata(f).is_ok_and(|m| m.is_symlink() || m.len() > 0));
    (copy, key, database)
}

/// `key`'s value in a `.env`'s text: its last line's, which phpdotenv keeps (`env_value`).
fn last_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .rev()
        .find_map(|l| env_value(l, key))
        .map(|(_, v)| v)
}

/// The `.env` line's `key` when it is that key's line: whether it is `export`ed, and its value
/// as phpdotenv reads it, enough to tell an empty one (`""`, `APP_KEY= # note`).
fn env_value<'a>(line: &'a str, key: &str) -> Option<(bool, &'a str)> {
    let (k, v) = line.split_once('=')?;
    let k = k.trim();
    if k.strip_prefix("export ").unwrap_or(k).trim() != key {
        return None;
    }
    let v = v.trim();
    let v = if v.starts_with('#') {
        ""
    } else {
        v.split(" #").next().unwrap_or_default()
    };
    Some((k.starts_with("export "), v.trim().trim_matches(['"', '\''])))
}

/// Before Set up's key:generate, which only replaces an `APP_KEY=` line that is there (with
/// none it says so and still exits 0): the `.env` (`env_file`'s rules) gets one at its end
/// when it has none, and an empty one (`APP_KEY=""`, `APP_KEY= # note`) becomes `APP_KEY=`,
/// which Laravel replaces whole. Of two, the last, the one phpdotenv keeps. The rest of the
/// file stays as it is.
pub fn app_key_line(dir: &Path) -> Result<()> {
    let Some(file) = env_file(dir, ".env")? else {
        bail!("{} has no .env", dir.display());
    };
    let text =
        fs::read_to_string(&file).with_context(|| format!("Can't read {}", file.display()))?;
    let line = |piece: &str| piece.trim_end_matches(['\r', '\n']).len();
    let pieces: Vec<&str> = text.split_inclusive('\n').collect();
    let last = pieces
        .iter()
        .rposition(|p| env_value(&p[..line(p)], "APP_KEY").is_some());
    let mut out = String::with_capacity(text.len() + 9);
    for (i, piece) in pieces.iter().enumerate() {
        let n = line(piece);
        if Some(i) == last
            && env_value(&piece[..n], "APP_KEY").is_some_and(|(export, v)| !export && v.is_empty())
        {
            out.push_str("APP_KEY=");
            out.push_str(&piece[n..]);
        } else {
            out.push_str(piece);
        }
    }
    if last.is_none() {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("APP_KEY=\n");
    }
    if out != text {
        fs::write(&file, out).with_context(|| format!("Can't write {}", file.display()))?;
    }
    Ok(())
}

/// What `write_env` did: the keys set, and for a `.env` it had to create, what it was copied
/// from and whether git ignores it (`None`: not a repository, or git can't say).
#[derive(Debug, serde::Serialize)]
pub struct EnvWritten {
    pub keys: Vec<String>,
    pub created: bool,
    /// `.env.example` when the new file started as a copy of it.
    pub from: Option<String>,
    pub git_ignores: Option<bool>,
}

/// Write the Connect lines (`env_lines`, pointed at `database` as the page shows them) into
/// `dir`'s `.env`: those keys' lines are replaced or appended, the rest stays. Without a
/// `.env` it is created, from `.env.example` when there is one.
pub fn write_env(cfg: &Config, id: &str, dir: &Path, database: Option<&str>) -> Result<EnvWritten> {
    kind_of(cfg, id)?;
    let existing = env_file(dir, ".env")?;
    let mut pairs: Vec<(String, String)> = env_lines(cfg, id)
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    if let Some(db) = database.filter(|d| !d.is_empty()) {
        for (k, v) in &mut pairs {
            if k == "DATABASE_URL" {
                *v = format!(
                    "{}/{db}",
                    v.rsplit_once('/').map_or(v.as_str(), |(base, _)| base)
                );
            }
        }
        match pairs.iter_mut().find(|(k, _)| k == "DB_DATABASE") {
            Some(p) => p.1 = db.into(),
            None => pairs.push(("DB_DATABASE".into(), db.into())),
        }
    }
    let mut example = None;
    let mut created = existing.is_none();
    if created {
        if let Some(f) = env_file(dir, ".env.example")? {
            example = Some(
                std::fs::read_to_string(&f)
                    .with_context(|| format!("Can't read {}", f.display()))?,
            );
        }
        let new = dir.join(".env");
        let text = crate::create::set_env(example.as_deref().unwrap_or_default(), &pairs);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&new)
        {
            Ok(mut f) => std::io::Write::write_all(&mut f, text.as_bytes())
                .with_context(|| format!("Can't write {}", new.display()))?,
            // A setup script made it meanwhile: its lines stay, ours go in.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                created = false;
                example = None;
            }
            Err(e) => return Err(e).with_context(|| format!("Can't write {}", new.display())),
        }
    }
    if !created {
        let Some(file) = existing.map_or_else(|| env_file(dir, ".env"), |f| Ok(Some(f)))? else {
            bail!(
                "{} vanished while it was written",
                dir.join(".env").display()
            );
        };
        let text = std::fs::read_to_string(&file)
            .with_context(|| format!("Can't read {}", file.display()))?;
        std::fs::write(&file, crate::create::set_env(&text, &pairs))
            .with_context(|| format!("Can't write {}", file.display()))?;
    }
    // exit 0: ignored, 1: not, 128: not a repository.
    let git_ignores = created
        .then(|| {
            let status = crate::git::command(dir)
                .ok()?
                .args(["check-ignore", "-q", ".env"])
                .status()
                .ok()?;
            match status.code()? {
                0 => Some(true),
                1 => Some(false),
                _ => None,
            }
        })
        .flatten();
    Ok(EnvWritten {
        keys: pairs.into_iter().map(|(k, _)| k).collect(),
        created,
        from: example.map(|_| ".env.example".into()),
        git_ignores,
    })
}

/// An added service, by name: settings never add one (`add` does), so a kind's bare
/// name that was never added (`mysql`) is refused instead of becoming a service with
/// no version.
pub fn require_added(cfg: &Config, id: &str) -> Result<()> {
    if !cfg.services.contains_key(id) {
        bail!("No service named {id}: add it with `anvil service add`");
    }
    Ok(())
}

pub fn set_enabled(cfg: &mut Config, id: &str, enabled: bool) -> Result<()> {
    require_added(cfg, id)?;
    if kind_of(cfg, id)? == EXTERNAL {
        bail!("Anvil doesn't run {id}: it is a server elsewhere");
    }
    cfg.services.entry(id.into()).or_default().enabled = enabled;
    save(cfg)
}

pub fn set_port(cfg: &mut Config, id: &str, port: Option<u16>) -> Result<()> {
    require_added(cfg, id)?;
    let kind = kind_of(cfg, id)?;
    if matches!(kind, DOCKER | EXTERNAL) {
        bail!("{id}'s port is set where it runs; add it again for another one");
    }
    check_port(cfg, id, port.unwrap_or(default_port(kind)))?;
    cfg.services.entry(id.into()).or_default().port = port;
    save(cfg)
}

fn check_port(cfg: &Config, id: &str, port: u16) -> Result<()> {
    if port < 1024 {
        bail!("Use a port of 1024 or higher");
    }
    if [cfg.http_port, cfg.https_port, cfg.dns_port].contains(&port) {
        bail!("Port {port} is Anvil's own web or DNS port");
    }
    if ports_taken(cfg, id).contains(&port) {
        bail!("Another Anvil service already uses port {port}");
    }
    Ok(())
}

pub fn set_web_port(cfg: &mut Config, id: &str, port: Option<u16>) -> Result<()> {
    require_added(cfg, id)?;
    let usual =
        default_web_port(kind_of(cfg, id)?).with_context(|| format!("{id} has no web port"))?;
    check_port(cfg, id, port.unwrap_or(usual))?;
    cfg.services.entry(id.into()).or_default().web_port = port;
    save(cfg)
}

/// First start: create the data directory the way each server expects.
fn init(cfg: &Config, kind: &str, id: &str, log: &fs::File) -> Result<()> {
    let data = data(id);
    if data.exists() {
        return Ok(());
    }
    // mysqld makes the data folder but not ~/.anvil/data above it (a fresh install).
    if let Some(parent) = data.parent() {
        fs::create_dir_all(parent)?;
    }
    let d = dir(kind, &version(cfg, id));
    let status = match kind {
        "mysql" => crate::platform::command(d.join("bin/mysqld"))
            .arg("--no-defaults")
            .arg("--initialize-insecure")
            .arg(format!("--basedir={}", d.display()))
            .arg(format!("--datadir={}", data.display()))
            .stdout(log.try_clone()?)
            .stderr(log.try_clone()?)
            .status()?,
        "postgres" => crate::platform::command(d.join("bin/initdb"))
            .arg("-D")
            .arg(&data)
            .args(["-U", "postgres", "--auth=trust", "-E", "UTF8", "--locale=C"])
            .stdout(log.try_clone()?)
            .stderr(log.try_clone()?)
            .status()?,
        // Every folder in the data folder is a bucket, so the first one is just made;
        // SILO takes it as one too when it formats the empty folder.
        "versitygw" | "silo" => {
            fs::create_dir_all(data.join(S3_BUCKET))?;
            return Ok(());
        }
        _ => {
            fs::create_dir_all(&data)?;
            return Ok(());
        }
    };
    if !status.success() {
        let _ = fs::remove_dir_all(&data);
        bail!("Setting up {id} failed — see {}", log_file(id).display());
    }
    Ok(())
}

fn command(cfg: &Config, id: &str) -> Command {
    let kind = kind_of(cfg, id).unwrap_or("redis");
    let v = version(cfg, id);
    let (d, data, run_dir) = (dir(kind, &v), data(id), home().join("run"));
    let port = port(cfg, id).to_string();
    // PostgreSQL refuses to start with an administrator's rights (an elevated Anvil).
    let mut c = if kind == "postgres" {
        crate::platform::command_without_admin(binary(kind, &v))
    } else {
        crate::platform::command(binary(kind, &v))
    };
    match kind {
        "mysql" => {
            c.arg("--no-defaults")
                .arg(format!("--basedir={}", d.display()))
                .arg(format!("--datadir={}", data.display()))
                .arg(format!("--port={port}"))
                .arg("--bind-address=127.0.0.1")
                .arg(format!(
                    "--socket={}",
                    run_dir.join(format!("{id}.sock")).display()
                ))
                .arg("--mysqlx=OFF");
        }
        "postgres" => {
            c.arg("-D")
                .arg(&data)
                .args(["-p", &port, "-c", "listen_addresses=127.0.0.1", "-k"])
                .arg(&run_dir);
        }
        "redis" if cfg!(windows) => {
            // Garnet: the .NET runtime beside it; snapshots in the data folder, read back
            // at start, as Redis's dump.rdb is.
            c.env("DOTNET_ROOT", d.join("dotnet"))
                .env("DOTNET_ROOT_X64", d.join("dotnet"))
                .args(["--port", &port, "--bind", "127.0.0.1", "--checkpointdir"])
                .arg(&data)
                .arg("--recover");
        }
        "redis" => {
            c.args(["--port", &port, "--bind", "127.0.0.1", "--dir"])
                .arg(&data);
        }
        "versitygw" => {
            let web = format!("127.0.0.1:{}", web_port(cfg, id).unwrap_or(7071));
            c.env("ROOT_ACCESS_KEY", S3_ACCESS_KEY)
                .env("ROOT_SECRET_KEY", S3_SECRET_KEY)
                .args(["--port", &format!("127.0.0.1:{port}"), "--webui", &web])
                .args(["--cors-allow-origin", &format!("http://{web}"), "posix"])
                .arg(&data);
        }
        "silo" => {
            // Its config and certs folders go in the data folder instead of ~/.silo;
            // both are needed, either one left out is made there anyway.
            let own = data.join(".silo");
            let web = format!("127.0.0.1:{}", web_port(cfg, id).unwrap_or(9001));
            c.env("MINIO_ROOT_USER", S3_ACCESS_KEY)
                .env("MINIO_ROOT_PASSWORD", S3_SECRET_KEY)
                .arg("server")
                .arg(&data)
                .args(["--address", &format!("127.0.0.1:{port}")])
                .args(["--console-address", &web, "--config-dir"])
                .arg(&own)
                .arg("--certs-dir")
                .arg(own.join("certs"));
        }
        _ => {
            c.args([
                "--smtp",
                &format!("127.0.0.1:{port}"),
                "--listen",
                &format!("127.0.0.1:{}", web_port(cfg, id).unwrap_or(8025)),
                "--database",
            ])
            .arg(data.join("mailpit.db"));
        }
    }
    c
}

/// `svc-<id>`: a service named `app-blog` or `caddy` gets files of its own instead of
/// the app `blog`'s or the web server's.
fn pid_file(id: &str) -> PathBuf {
    pid_in(&home(), id)
}

fn pid_in(home: &Path, id: &str) -> PathBuf {
    home.join("run").join(format!("svc-{id}.pids"))
}

/// Running in some Anvil (the app or `anvil start`), by the pid its launch wrote: for the
/// CLI, whose own `Services` started nothing.
pub fn runs_somewhere(id: &str) -> bool {
    pid_alive(&pid_file(id))
}

fn pid_alive(file: &Path) -> bool {
    fs::read_to_string(file)
        .ok()
        // `pid` or `pid started`.
        .and_then(|t| {
            let line = t.lines().nth(1)?;
            Some(crate::alive(line.split(' ').next()?.trim()))
        })
        .unwrap_or(false)
}

pub fn log_file(id: &str) -> PathBuf {
    log_in(&home(), id)
}

fn log_in(home: &Path, id: &str) -> PathBuf {
    home.join("log").join(format!("svc-{id}.log"))
}

/// The pid file name from before `svc-`: still read, for a service an older Anvil
/// started and still runs (`migrate_files` leaves that one where it is).
fn legacy_pid_file(id: &str) -> PathBuf {
    home().join("run").join(format!("{id}.pids"))
}

/// Move the services' pid files and logs from `<id>.pids`/`<id>.log` to the `svc-`
/// names. Run at startup, before `apps::kill_all_orphans` (it would take a service's
/// `app-<x>.pids` for an app's). A pid file whose Anvil still runs stays: that Anvil
/// removes it by its old name when it stops the service. A log that could be another
/// one's (`caddy.log`, `app-*`, `create-*`, `php-*`) stays too.
pub fn migrate_files(cfg: &Config) {
    migrate_files_in(&home(), &instances(cfg));
}

fn migrate_files_in(home: &Path, ids: &[String]) {
    for id in ids {
        let old = home.join("run").join(format!("{id}.pids"));
        if let Ok(f) = fs::read_to_string(&old) {
            let mut lines = f.lines();
            let owner_gone = !lines.next().is_some_and(crate::alive);
            // An app's pid file has "<pid> <start time>" lines; a service's only pids.
            let a_service_s = !id.starts_with("app-") || lines.all(|l| !l.contains(' '));
            let new = pid_in(home, id);
            if owner_gone && a_service_s && !new.exists() {
                let _ = fs::rename(&old, new);
            }
        }
        let shared = id == "caddy"
            || ["app-", "create-", "php-"]
                .iter()
                .any(|p| id.starts_with(p));
        let (old, new) = (home.join("log").join(format!("{id}.log")), log_in(home, id));
        if !shared && old.is_file() && !new.exists() {
            // Safe while a service still writes to it: its open file moves along.
            let _ = fs::rename(old, new);
        }
    }
}

/// Running services, keyed by id.
#[derive(Default)]
pub struct Services {
    children: BTreeMap<String, Child>,
    /// Ids between `begin` and `finish`: a second start of one leaves it alone.
    starting: std::collections::BTreeSet<String>,
}

impl Services {
    pub fn running(&mut self, id: &str) -> bool {
        // Notice services that exited on their own (crash, bad config).
        if let Some(c) = self.children.get_mut(id)
            && !matches!(c.try_wait(), Ok(None))
        {
            self.children.remove(id);
        }
        self.children.contains_key(id)
    }

    pub fn start(&mut self, cfg: &Config, id: &str) -> Result<()> {
        if let Some(done) = outside_run(cfg, id, "start") {
            return done;
        }
        if !self.begin(cfg, id)? {
            return Ok(());
        }
        let launched = launch(cfg, id);
        self.finish(id, launched)
    }

    /// A start in three steps, so `Services` needn't stay locked through `launch` (an
    /// init and a 300 ms check): false when it already runs or another start is on it.
    pub fn begin(&mut self, cfg: &Config, id: &str) -> Result<bool> {
        kind_of(cfg, id)?;
        Ok(!self.running(id) && self.starting.insert(id.into()))
    }

    /// Record what `launch` did after `begin`.
    pub fn finish(&mut self, id: &str, launched: Result<Child>) -> Result<()> {
        self.starting.remove(id);
        self.children.insert(id.into(), launched?);
        Ok(())
    }

    /// Running services and their pids, to look at without holding on to `Services`.
    pub fn pids(&mut self) -> BTreeMap<String, u32> {
        let ids: Vec<String> = self.children.keys().cloned().collect();
        ids.into_iter()
            .filter_map(|id| self.pid(&id).map(|p| (id, p)))
            .collect()
    }

    pub fn pid(&mut self, id: &str) -> Option<u32> {
        self.running(id).then(|| self.children[id].id())
    }

    pub fn stop(&mut self, id: &str) {
        if let Some(s) = self.take(id) {
            s.wait(GRACE);
        }
    }

    /// Forget a running service and hand back its process, to stop with
    /// `Stopping::wait` once the lock on `Services` is released.
    pub fn take(&mut self, id: &str) -> Option<Stopping> {
        let child = self.children.remove(id)?;
        Some(Stopping {
            dir: None,
            child,
            pid_files: vec![pid_file(id), legacy_pid_file(id)],
        })
    }

    /// `take` every service, to stop together with `stop_all`.
    pub fn take_all(&mut self) -> Vec<Stopping> {
        let ids: Vec<String> = self.children.keys().cloned().collect();
        ids.iter().filter_map(|id| self.take(id)).collect()
    }

    /// Start every enabled service; returns the ones that failed with why.
    pub fn start_enabled(&mut self, cfg: &Config) -> Vec<(String, String)> {
        enabled(cfg)
            .iter()
            .filter_map(|id| {
                self.start(cfg, id)
                    .err()
                    .map(|e| (id.to_string(), format!("{e:#}")))
            })
            .collect()
    }

    pub fn info(&mut self, cfg: &Config) -> Vec<ServiceInfo> {
        let ids = instances(cfg);
        // One `docker ps` for every Docker service, and none without one.
        let ps = ids
            .iter()
            .any(|id| kind_of(cfg, id).is_ok_and(|k| k == DOCKER))
            .then(docker_states);
        ids.into_iter()
            .map(|id| {
                let kind = kind_of(cfg, &id).unwrap_or("redis");
                let s = cfg.services.get(&id);
                let ext = s.and_then(|s| s.external.as_ref());
                let dock = s.and_then(|s| s.docker.as_ref());
                let port = port(cfg, &id);
                let seen = match (&ps, dock) {
                    (Some(Ok(all)), Some(d)) => all.iter().find(|c| c.name == d.container),
                    _ => None,
                };
                let (running, problem) = match (kind, &ps) {
                    (DOCKER, Some(Err(e))) => (false, Some(e.clone())),
                    (DOCKER, _) => (seen.is_some_and(|c| c.state == "running"), None),
                    (EXTERNAL, _) => (ext.is_some_and(|e| answers(&e.host, port)), None),
                    _ => (self.running(&id), None),
                };
                let outside = matches!(kind, DOCKER | EXTERNAL);
                let speaks = speaks(cfg, &id);
                let version = match (dock, ext) {
                    (Some(d), _) => d
                        .image
                        .clone()
                        .or_else(|| seen.map(|c| c.image.clone()))
                        .unwrap_or_default(),
                    (_, Some(_)) => String::new(),
                    _ => version(cfg, &id),
                };
                let web_port = web_port(cfg, &id);
                let suggest = |p: u16| {
                    (!running && !outside && in_use(p))
                        .then(|| next_free(p))
                        .flatten()
                };
                ServiceInfo {
                    kind,
                    name: match ext {
                        Some(_) => name(speaks),
                        None => name(kind),
                    },
                    category: category(kind),
                    installed: outside || installed(kind, &version),
                    version,
                    port,
                    web: web_port.map(|p| format!("http://127.0.0.1:{p}")),
                    web_port,
                    speaks,
                    host: ext.map(|e| e.host.clone()),
                    container: dock.map(|d| d.container.clone()),
                    adopted: dock.is_some_and(|d| d.image.is_none()),
                    problem,
                    enabled: cfg.services.get(&id).is_some_and(|s| s.enabled),
                    running,
                    suggested_port: suggest(port),
                    suggested_web_port: web_port.and_then(suggest),
                    tags: cfg
                        .services
                        .get(&id)
                        .map(|s| s.tags.clone())
                        .unwrap_or_default(),
                    apps: cfg
                        .services
                        .get(&id)
                        .map(|s| s.apps.clone())
                        .unwrap_or_default(),
                    env: env_lines(cfg, &id),
                    log: log_file(&id),
                    id,
                }
            })
            .collect()
    }
}

/// Services that start with Anvil.
pub fn enabled(cfg: &Config) -> Vec<String> {
    instances(cfg)
        .into_iter()
        .filter(|id| cfg.services.get(id).is_some_and(|s| s.enabled))
        .collect()
}

/// How long a service gets to exit after SIGTERM: databases flush and shut down cleanly.
pub const GRACE: Duration = Duration::from_secs(10);

/// Everything of a start but the bookkeeping (`Services::begin`/`finish`): check, init,
/// spawn and see that it stays up.
pub fn launch(cfg: &Config, id: &str) -> Result<Child> {
    let kind = kind_of(cfg, id)?;
    let v = version(cfg, id);
    migrate_kind(kind)?;
    if !installed(kind, &v) {
        bail!("{} {v} is not installed", name(kind));
    }
    // Windows: with its process tree, as Stop does (`terminate_all`). MySQL runs its
    // server as a child of the mysqld the pid file names (a monitor); the monitor alone
    // ended, the server kept the port and the service couldn't start again.
    let tree = cfg!(windows);
    kill_orphans(&pid_file(id), tree);
    if !id.starts_with("app-") {
        // Left by an Anvil from before `svc-` (an `app-` one is the app's to clean up).
        kill_orphans(&legacy_pid_file(id), tree);
    }
    let port = port(cfg, id);
    for p in [Some(port), web_port(cfg, id)].into_iter().flatten() {
        // What was just stopped lets go of its port a moment later, even with its pid file
        // gone: on Windows, as administrator, Stop waits for a wrapper, not the server.
        let mut waits = 0;
        while in_use(p) {
            if waits == 30 {
                bail!("{id}: port {p} is already in use by another program — pick another port");
            }
            waits += 1;
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    crate::state_dirs()?;
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_file(id))?;
    if cfg!(windows) && matches!(kind, "mysql" | "postgres") {
        crate::vc_runtime_beside(&dir(kind, &version(cfg, id)).join("bin"))?;
    }
    init(cfg, kind, id, &log)?;
    let mut child = command(cfg, id)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()
        .with_context(|| format!("failed to start {id}"))?;

    // A server that dies right away (bad data dir, port race) should say so now.
    std::thread::sleep(Duration::from_millis(300));
    if let Ok(Some(status)) = child.try_wait() {
        bail!(
            "{id} stopped right after starting ({}) — see {}",
            crate::platform::ended(status),
            log_file(id).display()
        );
    }
    fs::write(
        pid_file(id),
        format!(
            "{}\n{} {}",
            crate::owner_line(),
            child.id(),
            crate::started(child.id()).unwrap_or_default()
        )
        .trim_end(),
    )?;
    Ok(child)
}

impl Drop for Services {
    fn drop(&mut self) {
        crate::stop_all(self.take_all(), GRACE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_and_redis_version_has_its_license() {
        assert_eq!(license("mysql", "8.4.11").id, "mysql:GPL-2.0-only");
        assert_eq!(license("postgres", "18.6.0").id, "postgres:PostgreSQL");
        assert_eq!(license("mailpit", "1.31.6").id, "mailpit:MIT");
        assert_eq!(license("redis", "8.10.2").id, "redis:RSALv2-SSPLv1-AGPLv3");
        assert_eq!(license("redis", "7.4.11").id, "redis:RSALv2-SSPLv1");
        assert_eq!(license("redis", "7.2.16").id, "redis:BSD-3-Clause");
        assert_eq!(license("versitygw", "1.9.0").id, "versitygw:Apache-2.0");
        assert_eq!(license("silo", "20261018000000").id, "silo:AGPL-3.0");
        // Every offered version has an https link to its text.
        for kind in SERVICES {
            for v in versions(kind) {
                assert!(license(kind, v).url.starts_with("https://"), "{kind} {v}");
            }
        }
    }

    #[test]
    fn adding_needs_the_license_accepted_once_per_license() {
        let mut cfg = Config::default();
        let err = require_license(&mut cfg, "redis", "8.10.2", false).unwrap_err();
        assert!(format!("{err:#}").contains("accept its license"), "{err:#}");
        require_license(&mut cfg, "redis", "8.10.2", true).unwrap();
        // Remembered, with the date it was accepted.
        require_license(&mut cfg, "redis", "8.10.2", false).unwrap();
        assert_eq!(
            license_accepted(&cfg, "redis", "8.10.2").map(str::len),
            Some(10)
        );
        // Another Redis version under another license asks again.
        assert!(require_license(&mut cfg, "redis", "7.2.16", false).is_err());
        // An old config without the field still loads.
        let old: Config = toml::from_str("tld = \"test\"").unwrap();
        assert!(old.accepted_licenses.is_empty());
    }

    #[test]
    fn dates_are_civil_utc() {
        assert_eq!(ymd(0), "1970-01-01");
        assert_eq!(ymd(951_782_400), "2000-02-29");
        assert_eq!(ymd(1_792_281_600), "2026-10-18");
    }

    #[test]
    fn a_program_moves_into_its_version_folder_even_after_an_interrupted_move() {
        let base = std::env::temp_dir().join(format!("anvil-migrate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("redis");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("VERSION"), "7.2.16\n").unwrap();
        migrate(&root).unwrap();
        assert!(root.join("7.2.16/bin").is_dir() && !base.join("redis.migrating").exists());
        migrate(&root).unwrap(); // done: nothing to do

        // Stopped after the first step: the program waits in `redis.migrating`.
        let pg = base.join("postgres");
        let tmp = base.join("postgres.migrating");
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("VERSION"), "17.2").unwrap();
        migrate(&pg).unwrap();
        assert!(pg.join("17.2/VERSION").is_file() && !tmp.exists());

        // A move that can't finish says so, and what's there stays.
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("VERSION"), "17.2").unwrap();
        fs::write(pg.join("17.2/keep"), "x").unwrap();
        let e = format!("{:#}", migrate(&pg).unwrap_err());
        assert!(e.contains("postgres.migrating"), "{e}");
        assert!(tmp.join("VERSION").is_file() && pg.join("17.2/keep").is_file());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn service_files_move_to_svc_names_and_never_take_anothers() {
        let home = std::env::temp_dir().join(format!("anvil-svc-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        crate::state_dirs_in(&home).unwrap();
        let (run, log) = (home.join("run"), home.join("log"));
        // A service named like an app's files and one named like the web server's log.
        assert_ne!(pid_in(&home, "app-blog"), run.join("app-blog.pids"));
        assert_ne!(log_in(&home, "caddy"), log.join("caddy.log"));

        let dead = "999999"; // no such process: its Anvil is gone
        let me = std::process::id().to_string();
        fs::write(run.join("redis.pids"), format!("{dead}\n123")).unwrap();
        fs::write(log.join("redis.log"), "old output").unwrap();
        fs::write(run.join("mysql.pids"), format!("{me}\n456")).unwrap(); // its Anvil runs
        fs::write(log.join("caddy.log"), "web server").unwrap();
        fs::write(run.join("app-blog.pids"), format!("{dead}\n789 Mon Oct 12")).unwrap();
        let ids = ["redis", "mysql", "caddy", "app-blog"].map(String::from);
        migrate_files_in(&home, &ids);

        assert_eq!(
            fs::read_to_string(pid_in(&home, "redis")).unwrap(),
            format!("{dead}\n123")
        );
        assert!(!run.join("redis.pids").exists());
        assert_eq!(
            fs::read_to_string(log_in(&home, "redis")).unwrap(),
            "old output"
        );
        assert!(run.join("mysql.pids").exists() && !pid_in(&home, "mysql").exists());
        assert_eq!(
            fs::read_to_string(log.join("caddy.log")).unwrap(),
            "web server"
        );
        assert!(!log_in(&home, "caddy").exists());
        // The app blog's pid file (with start times) is not the service's.
        assert!(run.join("app-blog.pids").exists() && !pid_in(&home, "app-blog").exists());
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn system_libraries_by_soname() {
        let arch = "\tlibncursesw.so.6 (libc6,x86-64) => /usr/lib/libncursesw.so.6\n\
                    \tlibxml2.so.16 (libc6,x86-64) => /usr/lib/libxml2.so.16\n";
        assert_eq!(
            system_lib(arch, "libncursesw.so.6"),
            Some("/usr/lib/libncursesw.so.6")
        );
        assert_eq!(system_lib(arch, "libncurses.so.6"), None);
        assert_eq!(system_lib(arch, "libxml2.so.2"), None);
        let ubuntu = "\tlibxml2.so.2 (libc6,x86-64) => /lib/x86_64-linux-gnu/libxml2.so.2\n";
        assert_eq!(
            system_lib(ubuntu, "libxml2.so.2"),
            Some("/lib/x86_64-linux-gnu/libxml2.so.2")
        );
        assert_eq!(system_lib("", "libxml2.so.2"), None);
    }

    #[test]
    fn every_mysql_version_has_pinned_checksums() {
        for v in versions("mysql") {
            for arch in ["arm64", "x86_64", "linux-x86_64"] {
                let row = MYSQL_SHA256.iter().find(|(pv, a, _)| pv == v && *a == arch);
                assert!(
                    row.is_some_and(|(_, _, s)| s.len() == 64),
                    "MySQL {v} {arch}"
                );
            }
        }
    }

    #[test]
    fn ports_and_ids() {
        let mut cfg = Config::default();
        assert_eq!(port(&cfg, "mysql"), 3306);
        cfg.services.insert(
            "redis".into(),
            ServiceConfig {
                enabled: true,
                port: Some(6380),
                ..Default::default()
            },
        );
        assert_eq!(port(&cfg, "redis"), 6380);
        assert!(check("mongodb").is_err());
        assert!(crate::alive(&std::process::id().to_string()));

        let args: Vec<String> = command(&cfg, "redis")
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.windows(2).any(|w| w == ["--port", "6380"]));
        assert!(args.windows(2).any(|w| w == ["--bind", "127.0.0.1"]));

        assert_eq!(web_port(&cfg, "redis"), None);
        assert_eq!(web_port(&cfg, "mailpit"), Some(8025));
        cfg.services.entry("mailpit".into()).or_default().web_port = Some(8026);
        let args: Vec<String> = command(&cfg, "mailpit")
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.windows(2).any(|w| w == ["--listen", "127.0.0.1:8026"]));
        assert!(args.windows(2).any(|w| w == ["--smtp", "127.0.0.1:1025"]));
    }

    #[test]
    fn installing_says_what_and_clears_after_a_refused_install() {
        assert_eq!(installing(), None);
        *crate::lock(&INSTALLING) = Some(("Redis 8.2.1".into(), true));
        let now = installing().unwrap();
        assert_eq!((now.what.as_str(), now.build), ("Redis 8.2.1", true));
        *crate::lock(&INSTALLING) = None;
        assert!(install("mysql", "0.0").is_err());
        assert_eq!(installing(), None);
    }

    #[test]
    fn write_env_sets_the_connect_keys_and_keeps_the_rest() {
        let mut cfg = Config::default();
        // A port the system just found free: 5433 is often a real PostgreSQL's (or Docker's).
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .unwrap()
            .port();
        let id = insert(&mut cfg, "postgres", Some("pg"), Some(port), None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join(".env");
        fs::write(&env, "APP_KEY=x\nDB_CONNECTION=sqlite\n# DB_HOST=db\n").unwrap();
        let done = write_env(&cfg, &id, dir.path(), Some("shop")).unwrap();
        assert!(done.keys.contains(&"DB_DATABASE".to_string()));
        // An existing file is no news: not created, nothing about git.
        assert!(!done.created && done.from.is_none() && done.git_ignores.is_none());
        let text = fs::read_to_string(&env).unwrap();
        for line in [
            "APP_KEY=x".to_string(),
            "DB_CONNECTION=pgsql".into(),
            "DB_HOST=127.0.0.1".into(),
            format!("DB_PORT={port}"),
            format!("DATABASE_URL=postgres://postgres@127.0.0.1:{port}/shop"),
            "DB_DATABASE=shop".into(),
        ] {
            assert!(text.lines().any(|l| l == line), "{line} in {text}");
        }
        assert!(!text.contains("sqlite") && !text.contains("DB_HOST=db"));
    }

    #[test]
    fn write_env_creates_a_missing_env_from_the_example_or_alone() {
        let mut cfg = Config::default();
        let id = insert(&mut cfg, "postgres", Some("pg"), Some(15433), None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join(".env");
        // Neither file: only the keys.
        let done = write_env(&cfg, &id, dir.path(), None).unwrap();
        assert!(done.created && done.from.is_none());
        let text = fs::read_to_string(&env).unwrap();
        let lines: Vec<_> = text.lines().map(|l| l.split('=').next().unwrap()).collect();
        assert_eq!(lines, done.keys);
        // The example's other lines stay, its DB lines are set.
        fs::remove_file(&env).unwrap();
        fs::write(
            dir.path().join(".env.example"),
            "APP_NAME=shop\nDB_CONNECTION=sqlite\n# DB_HOST=db\n",
        )
        .unwrap();
        let done = write_env(&cfg, &id, dir.path(), None).unwrap();
        assert_eq!(done.from.as_deref(), Some(".env.example"));
        let text = fs::read_to_string(&env).unwrap();
        assert!(
            text.starts_with("APP_NAME=shop\nDB_CONNECTION=pgsql\nDB_HOST=127.0.0.1\n"),
            "{text}"
        );
        assert!(!text.contains("sqlite"));
    }

    #[cfg(unix)]
    #[test]
    fn write_env_never_follows_a_link_out_of_the_app_or_into_nothing() {
        use std::os::unix::fs::symlink;
        let mut cfg = Config::default();
        let id = insert(&mut cfg, "postgres", Some("pg"), Some(15433), None).unwrap();
        let (app, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (dir, secret) = (app.path(), outside.path().join("config"));
        fs::write(&secret, "Host *\n").unwrap();
        let run = || write_env(&cfg, &id, dir, None);
        // .env linked out of the app: refused, the target untouched.
        symlink(&secret, dir.join(".env")).unwrap();
        assert!(format!("{:#}", run().unwrap_err()).ends_with("links outside the app folder"));
        assert_eq!(fs::read_to_string(&secret).unwrap(), "Host *\n");
        // Dangling: refused, nothing created at its target.
        fs::remove_file(dir.join(".env")).unwrap();
        let gone = outside.path().join("gone");
        symlink(&gone, dir.join(".env")).unwrap();
        assert!(
            format!("{:#}", run().unwrap_err()).ends_with("links to a file that doesn't exist")
        );
        assert!(!gone.exists());
        // A directory.
        fs::remove_file(dir.join(".env")).unwrap();
        fs::create_dir(dir.join(".env")).unwrap();
        assert!(format!("{:#}", run().unwrap_err()).contains("isn't a file"));
        fs::remove_dir(dir.join(".env")).unwrap();
        // .env.example linked out: not read into the new file.
        symlink(&secret, dir.join(".env.example")).unwrap();
        assert!(run().is_err() && !dir.join(".env").exists());
        fs::remove_file(dir.join(".env.example")).unwrap();
        // A link inside the app keeps working, and the file it names gets the keys.
        fs::write(dir.join("real.env"), "APP_KEY=x\n").unwrap();
        symlink(dir.join("real.env"), dir.join(".env")).unwrap();
        let done = run().unwrap();
        assert!(!done.created);
        assert!(
            fs::read_to_string(dir.join("real.env"))
                .unwrap()
                .contains("DB_HOST=127.0.0.1")
        );
        assert!(dir.join(".env").is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn set_up_copies_the_env_example_but_never_through_a_link_out_of_the_app() {
        use std::os::unix::fs::symlink;
        let (app, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (dir, secret) = (app.path(), outside.path().join("config"));
        fs::write(&secret, "Host *\n").unwrap();
        assert!(
            format!("{:#}", copy_env_example(dir).unwrap_err()).ends_with("has no .env.example")
        );
        // .env.example linked out of the app: refused, no .env made.
        symlink(&secret, dir.join(".env.example")).unwrap();
        let e = copy_env_example(dir).unwrap_err();
        assert!(
            format!("{e:#}").ends_with("links outside the app folder"),
            "{e:#}"
        );
        assert!(!dir.join(".env").exists());
        fs::remove_file(dir.join(".env.example")).unwrap();
        // Copied as it is.
        fs::write(dir.join(".env.example"), "APP_NAME=blog\nAPP_KEY=\n").unwrap();
        copy_env_example(dir).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(".env")).unwrap(),
            "APP_NAME=blog\nAPP_KEY=\n"
        );
        // A .env there already, or a link out, even a dangling one: left alone.
        fs::write(dir.join(".env"), "APP_KEY=mine\n").unwrap();
        assert!(copy_env_example(dir).is_err());
        assert_eq!(
            fs::read_to_string(dir.join(".env")).unwrap(),
            "APP_KEY=mine\n"
        );
        fs::remove_file(dir.join(".env")).unwrap();
        symlink(&secret, dir.join(".env")).unwrap();
        assert!(copy_env_example(dir).is_err());
        assert_eq!(fs::read_to_string(&secret).unwrap(), "Host *\n");
        fs::remove_file(dir.join(".env")).unwrap();
        let gone = outside.path().join("gone");
        symlink(&gone, dir.join(".env")).unwrap();
        assert!(copy_env_example(dir).is_err());
        assert!(!gone.exists());
    }

    #[cfg(unix)]
    #[test]
    fn set_up_offers_no_env_step_its_links_would_refuse() {
        use std::os::unix::fs::symlink;
        let (app, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (dir, secret) = (app.path(), outside.path().join("config"));
        fs::write(&secret, "DB_CONNECTION=sqlite\n").unwrap();
        let gone = outside.path().join("gone");
        fs::create_dir(dir.join("database")).unwrap();
        // .env.example linked out: no copy, and no key or database without a .env.
        symlink(&secret, dir.join(".env.example")).unwrap();
        assert_eq!(env_steps(dir), (false, false, false));
        fs::remove_file(dir.join(".env.example")).unwrap();
        fs::write(dir.join(".env.example"), "APP_KEY=\nDB_CONNECTION=sqlite\n").unwrap();
        assert_eq!(env_steps(dir), (true, true, true));
        // .env linked out or dangling: no key or database step, and key:generate's line isn't
        // written there.
        for target in [&secret, &gone] {
            symlink(target, dir.join(".env")).unwrap();
            assert_eq!(env_steps(dir), (false, false, false));
            assert!(app_key_line(dir).is_err());
            fs::remove_file(dir.join(".env")).unwrap();
        }
        assert_eq!(
            fs::read_to_string(&secret).unwrap(),
            "DB_CONNECTION=sqlite\n"
        );
        assert!(!gone.exists());
        // Linked inside the app: the file it names.
        fs::write(dir.join("real.env"), "APP_NAME=blog\n").unwrap();
        symlink(dir.join("real.env"), dir.join(".env")).unwrap();
        assert_eq!(env_steps(dir), (false, true, false));
        app_key_line(dir).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("real.env")).unwrap(),
            "APP_NAME=blog\nAPP_KEY=\n"
        );
        assert!(dir.join(".env").is_symlink());
    }

    #[test]
    fn key_generate_gets_an_app_key_line_it_can_fill() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, env) = (tmp.path(), tmp.path().join(".env"));
        assert!(app_key_line(dir).is_err());
        let after = |before: &str| {
            fs::write(&env, before).unwrap();
            app_key_line(dir).unwrap();
            fs::read_to_string(&env).unwrap()
        };
        // None: one at the end, after a last line without its newline too.
        assert_eq!(after("APP_NAME=blog\n"), "APP_NAME=blog\nAPP_KEY=\n");
        assert_eq!(after("APP_NAME=blog"), "APP_NAME=blog\nAPP_KEY=\n");
        assert_eq!(after("# APP_KEY=old\n"), "# APP_KEY=old\nAPP_KEY=\n");
        // Empty, as phpdotenv reads it: written as Laravel's pattern replaces it whole.
        assert_eq!(
            after("A=1\r\nAPP_KEY=\"\"\r\nB=2\r\n"),
            "A=1\r\nAPP_KEY=\r\nB=2\r\n"
        );
        assert_eq!(after("APP_KEY= # set below\nB=2\n"), "APP_KEY=\nB=2\n");
        // Set, or exported: left as it is.
        assert_eq!(after("APP_KEY=base64:abc=\n"), "APP_KEY=base64:abc=\n");
        assert_eq!(after("export APP_KEY=\n"), "export APP_KEY=\n");
        // Two: the last, the one phpdotenv keeps. key:generate's `^APP_KEY=` (for the empty
        // key it read) also matches the earlier line, which it leaves as junk nothing reads.
        assert_eq!(
            after("APP_KEY=base64:old=\nAPP_KEY=\"\"\n"),
            "APP_KEY=base64:old=\nAPP_KEY=\n"
        );
        assert_eq!(
            after("APP_KEY=\"\"\nAPP_KEY=base64:abc=\n"),
            "APP_KEY=\"\"\nAPP_KEY=base64:abc=\n"
        );
        // What Set up sees: an empty key needs key:generate, a set one doesn't.
        for (text, key) in [
            ("APP_KEY= # note\n", true),
            ("APP_KEY=''\n", true),
            ("APP_KEY=\"\" # note\n", true),
            ("APP_KEY=base64:abc= # note\n", false),
            ("export APP_KEY=base64:abc=\n", false),
            ("APP_KEY=base64:abc=\nAPP_KEY=\n", true),
            ("APP_KEY=\nAPP_KEY=base64:abc=\n", false),
        ] {
            fs::write(&env, text).unwrap();
            assert_eq!(env_steps(dir), (false, key, false), "{text}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn set_up_makes_the_sqlite_database_in_the_app_and_never_writes_over_one() {
        use std::os::unix::fs::symlink;
        let (app, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (dir, db) = (app.path(), app.path().join("database/database.sqlite"));
        fs::write(dir.join(".env"), "APP_KEY=x\nDB_CONNECTION=sqlite\n").unwrap();
        assert!(format!("{:#}", create_sqlite(dir).unwrap_err()).ends_with("no database folder"));
        // A database folder linked out of the app, or a file: refused, and no step for it.
        symlink(outside.path(), dir.join("database")).unwrap();
        let e = create_sqlite(dir).unwrap_err();
        assert!(
            format!("{e:#}").ends_with("links outside the app folder"),
            "{e:#}"
        );
        assert!(!env_steps(dir).2);
        assert!(!outside.path().join("database.sqlite").exists());
        fs::remove_file(dir.join("database")).unwrap();
        fs::write(dir.join("database"), "").unwrap();
        assert!(create_sqlite(dir).is_err() && !env_steps(dir).2);
        fs::remove_file(dir.join("database")).unwrap();
        // A real folder: an empty file, still to migrate.
        fs::create_dir(dir.join("database")).unwrap();
        assert!(env_steps(dir).2);
        create_sqlite(dir).unwrap();
        assert_eq!(fs::read(&db).unwrap(), b"");
        assert!(env_steps(dir).2);
        // One with tables, or a link (dangling too): never truncated or written through.
        fs::write(&db, "SQLite format 3\0").unwrap();
        create_sqlite(dir).unwrap();
        assert_eq!(fs::read(&db).unwrap(), b"SQLite format 3\0");
        fs::remove_file(&db).unwrap();
        let (theirs, gone) = (outside.path().join("x.sqlite"), outside.path().join("gone"));
        fs::write(&theirs, "data").unwrap();
        symlink(&theirs, &db).unwrap();
        create_sqlite(dir).unwrap();
        assert_eq!(fs::read(&theirs).unwrap(), b"data");
        fs::remove_file(&db).unwrap();
        symlink(&gone, &db).unwrap();
        create_sqlite(dir).unwrap();
        assert!(!gone.exists());
        // A link gets no step: dangling, to an empty file out of the app or in it.
        let (empty, mine) = (
            outside.path().join("empty.sqlite"),
            dir.join("database/a.sqlite"),
        );
        fs::write(&empty, "").unwrap();
        fs::write(&mine, "").unwrap();
        for target in [&gone, &empty, &mine] {
            let _ = fs::remove_file(&db);
            symlink(target, &db).unwrap();
            assert!(!env_steps(dir).2, "{}", target.display());
        }
    }

    #[test]
    fn write_env_says_when_git_does_not_ignore_the_new_file() {
        if !crate::git_installed() {
            return;
        }
        let mut cfg = Config::default();
        let id = insert(&mut cfg, "postgres", Some("pg"), Some(15433), None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let ok = crate::git::command(dir.path())
                .unwrap()
                .args(args)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q"]);
        // The developer's own global ignore file must not decide this.
        git(&["config", "core.excludesFile", "/dev/null"]);
        let env = dir.path().join(".env");
        assert_eq!(
            write_env(&cfg, &id, dir.path(), None).unwrap().git_ignores,
            Some(false)
        );
        fs::remove_file(&env).unwrap();
        fs::write(dir.path().join(".gitignore"), "/.env\n").unwrap();
        assert_eq!(
            write_env(&cfg, &id, dir.path(), None).unwrap().git_ignores,
            Some(true)
        );
    }

    #[test]
    fn s3_gateway_listens_locally_with_its_console_and_env() {
        // Its binary's path is in Anvil's home, which other tests change.
        let _env = crate::lock(&crate::ENV_LOCK);
        let mut cfg = Config::default();
        let id = insert(&mut cfg, "versitygw", Some("files"), Some(17070), None).unwrap();
        assert_eq!(version(&cfg, &id), "1.9.0");
        let web = web_port(&cfg, &id).unwrap();
        assert_ne!(web, 17070);

        let c = command(&cfg, &id);
        assert_eq!(c.get_program(), binary("versitygw", "1.9.0"));
        let args: Vec<String> = c
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.windows(2).any(|w| w == ["--port", "127.0.0.1:17070"]));
        let ui = format!("127.0.0.1:{web}");
        assert!(args.windows(2).any(|w| w[0] == "--webui" && w[1] == ui));
        // The backend and its root folder come last: posix <data>.
        assert_eq!(args[args.len() - 2], "posix");
        assert!(args.last().unwrap().ends_with("data/files"));
        let envs: Vec<_> = c.get_envs().collect();
        assert!(envs.contains(&("ROOT_ACCESS_KEY".as_ref(), Some(S3_ACCESS_KEY.as_ref()))));
        assert!(envs.contains(&("ROOT_SECRET_KEY".as_ref(), Some(S3_SECRET_KEY.as_ref()))));

        let env = env_lines(&cfg, &id);
        for line in [
            "AWS_ENDPOINT=http://127.0.0.1:17070",
            "AWS_USE_PATH_STYLE_ENDPOINT=true",
            "AWS_BUCKET=anvil",
            "AWS_ACCESS_KEY_ID=anvil",
            "AWS_SECRET_ACCESS_KEY=anvil-secret",
        ] {
            assert!(env.lines().any(|l| l == line), "{line} in {env}");
        }
        // Its console port moves like Mailpit's inbox port; others have none.
        cfg.services.get_mut(&id).unwrap().web_port = Some(17099);
        assert_eq!(web_port(&cfg, &id), Some(17099));
        cfg.services
            .insert("redis".into(), ServiceConfig::default());
        assert!(set_web_port(&mut cfg, "redis", Some(17100)).is_err());
    }

    #[test]
    fn silo_serves_its_data_folder_locally_with_its_console_and_env() {
        // Its paths come from ANVIL_HOME, which other tests set.
        let _env = crate::lock(&crate::ENV_LOCK);
        assert_eq!(silo_tag("20261018000000"), "RELEASE.2026-10-18T00-00-00Z");
        assert_eq!(silo_tag("20260903131801"), "RELEASE.2026-09-03T13-18-01Z");

        let mut cfg = Config::default();
        let id = insert(&mut cfg, "silo", Some("objects"), Some(19000), None).unwrap();
        assert_eq!(version(&cfg, &id), "20261018000000");
        let web = web_port(&cfg, &id).unwrap();
        assert_ne!(web, 19000);

        let c = command(&cfg, &id);
        assert_eq!(c.get_program(), binary("silo", "20261018000000"));
        let args: Vec<String> = c
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[0], "server");
        assert!(args[1].ends_with("data/objects"));
        assert!(
            args.windows(2)
                .any(|w| w == ["--address", "127.0.0.1:19000"])
        );
        let ui = format!("127.0.0.1:{web}");
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--console-address" && w[1] == ui)
        );
        // Nothing goes to ~/.silo: config and certs live with the data.
        let own = format!("{}/.silo", args[1]);
        assert!(args.windows(2).any(|w| w == ["--config-dir", own.as_str()]));
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--certs-dir" && w[1].starts_with(&own))
        );
        let envs: Vec<_> = c.get_envs().collect();
        assert!(envs.contains(&("MINIO_ROOT_USER".as_ref(), Some(S3_ACCESS_KEY.as_ref()))));
        assert!(envs.contains(&("MINIO_ROOT_PASSWORD".as_ref(), Some(S3_SECRET_KEY.as_ref()))));

        let env = env_lines(&cfg, &id);
        assert!(
            env.lines()
                .any(|l| l == "AWS_ENDPOINT=http://127.0.0.1:19000")
        );
        assert!(env.lines().any(|l| l == "AWS_USE_PATH_STYLE_ENDPOINT=true"));
        assert!(!env.contains("FILESYSTEM_DISK"));
    }

    #[test]
    fn added_services() {
        // Reads ANVIL_HOME twice: no test may point it elsewhere in between.
        let _env = crate::lock(&crate::ENV_LOCK);
        let mut cfg = Config::default();
        assert!(instances(&cfg).is_empty());
        assert_eq!(
            insert(&mut cfg, "redis", Some("redis"), Some(16379), None).unwrap(),
            "redis"
        );
        let id = insert(&mut cfg, "redis", Some("redis-2"), None, None).unwrap();
        let auto = insert(&mut cfg, "redis", None, None, None).unwrap();
        assert!(
            auto.starts_with("redis-") && auto.matches('-').count() == 2,
            "{auto}"
        );
        assert!(crate::validate::service_id(&auto).is_ok());
        cfg.services.remove(&auto);
        assert_eq!(kind_of(&cfg, &id).unwrap(), "redis");
        let p = port(&cfg, &id);
        assert_ne!(p, 16379);
        assert!(insert(&mut cfg, "redis", Some("cache"), Some(p), None).is_err()); // port taken
        assert!(insert(&mut cfg, "redis", Some("redis-2"), None, None).is_err());
        assert!(insert(&mut cfg, "redis", Some("../x"), None, None).is_err());
        assert!(insert(&mut cfg, "mongodb", None, None, None).is_err());
        assert!(insert(&mut cfg, "redis", Some("old"), None, Some("6.0.0")).is_err());
        let old = insert(&mut cfg, "redis", Some("old"), None, Some("7.2.16")).unwrap();
        assert_eq!(version(&cfg, &old), "7.2.16");
        assert_eq!(version(&cfg, &id), "8.10.2");
        assert_eq!(command(&cfg, &old).get_program(), binary("redis", "7.2.16"));
        cfg.services.remove(&old);
        assert!(check_port(&cfg, "redis", p).is_err());
        assert!(check_port(&cfg, "redis-2", p).is_ok());
        // Anvil's own ports are never a service's.
        for own in [cfg.http_port, cfg.https_port, cfg.dns_port] {
            assert!(check_port(&cfg, "redis-2", own).is_err());
        }

        // Each service gets its own data, log and socket; the program is shared.
        let args: Vec<String> = command(&cfg, &id)
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.iter().any(|a| a.ends_with("data/redis-2")));
        assert_eq!(command(&cfg, &id).get_program(), binary("redis", "8.10.2"));

        let a = insert(&mut cfg, "mailpit", Some("mail-a"), None, None).unwrap();
        let b = insert(&mut cfg, "mailpit", Some("mail-b"), None, None).unwrap();
        assert_ne!(web_port(&cfg, &a), web_port(&cfg, &b));
        assert_eq!(instances(&cfg), ["mail-a", "mail-b", "redis", "redis-2"]);
    }
    #[test]
    fn a_docker_image_gets_a_container_of_its_own_and_a_container_is_adopted_as_it_is() {
        let mut cfg = Config::default();
        let env = vec!["MONGO_INITDB_ROOT_PASSWORD=s3cret=x".to_string()];
        let id = insert_docker(
            &mut cfg,
            None,
            Some("mongo:7"),
            None,
            Some(47017),
            Some(27017),
            &env,
        )
        .unwrap();
        assert!(id.starts_with("mongo-"), "{id}");
        let s = &cfg.services[&id];
        let d = s.docker.as_ref().unwrap();
        assert_eq!(d.container, format!("anvil-{id}"));
        assert_eq!(
            (d.image.as_deref(), d.container_port),
            (Some("mongo:7"), Some(27017))
        );
        assert_eq!(
            (kind_of(&cfg, &id).unwrap(), s.port, s.enabled),
            (DOCKER, Some(47017), false)
        );
        assert_eq!(env_lines(&cfg, &id), "");
        // The port is the one on this computer: no other service may take it.
        assert!(check_port(&cfg, "", 47017).is_err());
        // The container port defaults to the same; names come from the image's last part.
        let ghcr = Some("ghcr.io/org/my_cache:1");
        let id2 = insert_docker(&mut cfg, None, ghcr, None, Some(47018), None, &[]).unwrap();
        assert!(id2.starts_with("my-cache-"), "{id2}");
        assert_eq!(
            cfg.services[&id2].docker.as_ref().unwrap().container_port,
            Some(47018)
        );
        for (image, port, env) in [
            ("-v", Some(47019), vec![]),      // an option, not an image
            ("mongo 7", Some(47019), vec![]), // two words
            ("mongo:7", None, vec![]),        // no port
            ("mongo:7", Some(47019), vec!["=x".to_string()]),
            ("mongo:7", Some(47019), vec!["A B=x".to_string()]),
        ] {
            assert!(
                insert_docker(&mut cfg, None, Some(image), None, port, None, &env).is_err(),
                "{image}"
            );
        }
        assert!(insert_docker(&mut cfg, None, None, None, Some(1), None, &[]).is_err());

        let mine = insert_docker(
            &mut cfg,
            Some("old-db"),
            None,
            Some("legacy_db"),
            Some(3307),
            Some(3306),
            &[],
        )
        .unwrap();
        let d = cfg.services[&mine].docker.clone().unwrap();
        assert_eq!((d.container.as_str(), d.image), ("legacy_db", None));
        // Once is enough; a name with a tag isn't a container.
        assert!(insert_docker(&mut cfg, None, None, Some("legacy_db"), None, None, &[]).is_err());
        assert!(insert_docker(&mut cfg, None, None, Some("redis:7"), None, None, &[]).is_err());
        // Unnamed, it keeps the container's name, as a service name.
        let kept =
            insert_docker(&mut cfg, None, None, Some("Queue_Redis"), None, None, &[]).unwrap();
        assert_eq!(kept, "queue-redis");

        // What the config keeps, read back.
        let text = toml::to_string(&cfg.services[&id]).unwrap();
        assert!(text.contains("image = \"mongo:7\""), "{text}");
        let back: ServiceConfig = toml::from_str(&text).unwrap();
        assert_eq!(back.docker, cfg.services[&id].docker);
    }

    #[test]
    fn docker_ps_lines_and_volume_names() {
        let ps = "anvil-cache\trunning\tredis:7-alpine\t127.0.0.1:46379->6379/tcp\n\
                  db\texited\tmariadb:11\t\n\
                  web\trunning\tnginx\t0.0.0.0:8080->80/tcp, [::]:8080->80/tcp\n";
        let rows = parse_ps(ps);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0],
            Container {
                name: "anvil-cache".into(),
                image: "redis:7-alpine".into(),
                state: "running".into(),
                port: Some(46379),
                container_port: Some(6379),
            }
        );
        assert_eq!(
            (rows[1].port, rows[2].port, rows[2].container_port),
            (None, Some(8080), Some(80))
        );
        assert_eq!(volume_name("anvil-cache", "/data"), "anvil-cache-data");
        assert_eq!(
            volume_name("anvil-m", "/data/configdb/"),
            "anvil-m-data-configdb"
        );
    }

    #[test]
    fn settings_refuse_a_kind_that_was_never_added() {
        // `anvil service start mysql` before any add once wrote a bare
        // `[services.mysql]`: a service with no version, holding port 3306.
        let mut cfg = Config::default();
        assert!(set_enabled(&mut cfg, "mysql", true).is_err());
        assert!(set_port(&mut cfg, "mysql", Some(3310)).is_err());
        assert!(set_web_port(&mut cfg, "mailpit", Some(18025)).is_err());
        assert!(cfg.services.is_empty());
    }

    #[test]
    fn an_external_service_connects_where_it_is_and_never_runs() {
        let mut cfg = Config::default();
        let ext = |kind: &str, host: &str| External {
            kind: kind.into(),
            host: host.into(),
            user: Some(" app ".into()),
            password: Some("p@ss:w".into()),
            database: Some("shop".into()),
        };
        let id = insert_external(&mut cfg, None, ext("mysql", "db.example.com"), 3306).unwrap();
        assert!(id.starts_with("mysql-"), "{id}");
        assert_eq!(
            (kind_of(&cfg, &id).unwrap(), speaks(&cfg, &id)),
            (EXTERNAL, "mysql")
        );
        assert_eq!(
            env_lines(&cfg, &id),
            "DB_CONNECTION=mysql\nDB_HOST=db.example.com\nDB_PORT=3306\nDB_USERNAME=app\nDB_PASSWORD=p@ss:w\nDB_DATABASE=shop\nDATABASE_URL=mysql://app:p%40ss%3Aw@db.example.com:3306/shop"
        );
        assert_eq!(
            crate::databases::url(&cfg, &id, None).unwrap(),
            "mysql://app:p%40ss%3Aw@db.example.com:3306/shop"
        );
        // Anvil's own MySQL can still take 3306: the external one is elsewhere.
        assert!(check_port(&cfg, "", 3306).is_ok());
        assert!(set_enabled(&mut cfg, &id, true).is_err());
        assert!(set_port(&mut cfg, &id, Some(3307)).is_err());
        let mut started = Services::default();
        assert!(started.start(&cfg, &id).is_err());

        let redis = External {
            user: None,
            database: None,
            ..ext("redis", "10.0.0.5")
        };
        let r = insert_external(&mut cfg, Some("shared-cache"), redis, 6379).unwrap();
        assert_eq!(
            env_lines(&cfg, &r),
            "REDIS_HOST=10.0.0.5\nREDIS_PORT=6379\nREDIS_PASSWORD=p@ss:w\nREDIS_URL=redis://:p%40ss%3Aw@10.0.0.5:6379"
        );
        let other = insert_external(&mut cfg, None, ext("other", "mq.lan"), 5672).unwrap();
        assert!(other.starts_with("external-"), "{other}");
        assert_eq!(
            (speaks(&cfg, &other), env_lines(&cfg, &other).as_str()),
            ("other", "")
        );
        assert!(crate::databases::url(&cfg, &other, None).is_err());
        for (kind, host, port) in [
            ("mongo", "h", 1),
            ("mysql", "", 1),
            ("mysql", "-oProxy", 1),
            ("mysql", "a b", 1),
            ("mysql", "h", 0),
        ] {
            assert!(
                insert_external(&mut cfg, None, ext(kind, host), port).is_err(),
                "{kind} {host}"
            );
        }
        // Anvil's own keep their lines as they were.
        let own = insert(&mut cfg, "mysql", Some("mine"), Some(13306), None).unwrap();
        assert_eq!(
            env_lines(&cfg, &own),
            "DB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_PORT=13306\nDB_USERNAME=root\nDB_PASSWORD=\nDATABASE_URL=mysql://root@127.0.0.1:13306/"
        );
    }

    #[test]
    fn a_rename_moves_the_entry_and_the_worktrees_copies() {
        let mut cfg = Config::default();
        let id = insert(&mut cfg, "redis", Some("cache"), Some(16380), None).unwrap();
        insert(&mut cfg, "redis", Some("taken"), Some(16381), None).unwrap();
        let wt = crate::worktrees::WorktreeConfig {
            copies: vec![(id.clone(), "shop_x".into()), ("other".into(), "y".into())],
            ..Default::default()
        };
        cfg.worktrees.insert("shop--x".into(), wt);
        assert!(rename_entry(&mut cfg, &id, "taken").is_err());
        assert!(rename_entry(&mut cfg, &id, "Bad Name").is_err());
        assert!(rename_entry(&mut cfg, "nope", "fine").is_err());
        rename_entry(&mut cfg, &id, "queue").unwrap();
        assert!(!cfg.services.contains_key("cache"));
        assert_eq!(port(&cfg, "queue"), 16380);
        assert_eq!(cfg.worktrees["shop--x"].copies[0].0, "queue");
        assert_eq!(cfg.worktrees["shop--x"].copies[1].0, "other");
    }

    #[test]
    fn a_service_runs_somewhere_while_its_launched_pid_lives() {
        let dir = std::env::temp_dir().join(format!("anvil-svc-pid-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("svc-x.pids");
        assert!(!pid_alive(&file));
        let mut child = crate::platform::command("sleep").arg("30").spawn().unwrap();
        fs::write(&file, format!("1\n{}", child.id())).unwrap();
        assert!(pid_alive(&file));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!pid_alive(&file));
        let _ = fs::remove_dir_all(dir);
    }
}
