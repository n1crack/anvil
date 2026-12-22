//! Windows: the certificate authorities Anvil's PHP verifies HTTPS with. Windows' PHP
//! has no list of its own: OpenSSL's default file (`C:\Program Files\Common Files\SSL\
//! cert.pem`) isn't there, so curl (Guzzle, Laravel's `Http`) reaches no HTTPS site, and
//! a stream reaches no `.test` one. Anvil writes one file and gives every PHP it starts
//! `curl.cainfo` and `openssl.cafile` (`phpext::php_args_with`):
//! - Mozilla's list (curl's `cacert.pem`, as Composer ships), fetched again when a month
//!   old. Windows' own Root store isn't enough alone: Windows downloads a root the first
//!   time something needs it, so a fresh Windows holds only some.
//! - Anvil's certificate authority, from its file: `.test` sites over HTTPS.
//! - Windows' Root store: what the computer trusts beyond Mozilla (a company's own CA,
//!   one its proxy signs with).
//!
//! Without Mozilla's list (never fetched, offline) no file is written, and PHP goes on
//! as without Anvil's: one with Windows' roots alone would break Composer, which uses
//! `openssl.cafile` over the list it ships.

use crate::home;
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MOZILLA: &str = "https://curl.se/ca/cacert.pem";
const MOZILLA_SUM: &str = "https://curl.se/ca/cacert.pem.sha256";
/// curl.se updates the list when Mozilla's changes, a few times a year.
const MOZILLA_AGE: Duration = Duration::from_secs(30 * 24 * 3600);
/// Fewer certificates than this is no list (an error page, a cut-off download): it
/// holds about 150.
const MOZILLA_FEWEST: usize = 100;
/// The php.ini settings the file goes in.
const SETTINGS: [&str; 2] = ["curl.cainfo", "openssl.cafile"];

/// The file Anvil's PHPs verify HTTPS with.
pub fn bundle() -> PathBuf {
    home().join("data").join("ca-bundle.pem")
}

/// Mozilla's list as last fetched.
fn mozilla() -> PathBuf {
    home().join("data").join("cacert-mozilla.pem")
}

/// Write the bundle again (Windows; elsewhere nothing). True when there was none
/// before: PHPs started without it need a restart to use it. Rewritten only when what
/// it holds changed, through a file beside it, so a PHP never reads half of one.
pub fn refresh() -> Result<bool> {
    if !cfg!(windows) {
        return Ok(false);
    }
    let list = mozilla_list()?;
    let anvil = fs::read_to_string(crate::root_cert()).ok();
    let text = bundle_text(&list, anvil.as_deref(), &windows_roots());
    let path = bundle();
    let had = path.exists();
    if had && fs::read_to_string(&path).is_ok_and(|t| t == text) {
        return Ok(false);
    }
    let tmp = path.with_extension("pem.new");
    fs::create_dir_all(path.parent().context("no data folder")?)?;
    fs::write(&tmp, &text)?;
    fs::rename(&tmp, &path).with_context(|| format!("couldn't write {}", path.display()))?;
    Ok(!had)
}

/// Mozilla's list: the copy kept while under a month old, else fetched (checked against
/// curl.se's published SHA-256); the copy kept, however old, when fetching fails.
fn mozilla_list() -> Result<String> {
    let kept = mozilla();
    let fresh = fs::metadata(&kept)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < MOZILLA_AGE));
    if fresh && let Ok(list) = fs::read_to_string(&kept) {
        return Ok(list);
    }
    match fetch_mozilla(&kept) {
        Ok(list) => Ok(list),
        Err(e) => fs::read_to_string(&kept).map_err(|_| e),
    }
}

fn fetch_mozilla(kept: &Path) -> Result<String> {
    let list = crate::fetch_text(MOZILLA)?;
    if list.matches("-----BEGIN CERTIFICATE-----").count() < MOZILLA_FEWEST {
        bail!("{MOZILLA} sent no certificate list");
    }
    let sum = crate::published_sum(MOZILLA_SUM, "cacert.pem")?;
    fs::create_dir_all(kept.parent().context("no data folder")?)?;
    let tmp = kept.with_extension("pem.new");
    fs::write(&tmp, &list)?;
    if let Err(e) = crate::verify(&tmp, &sum, "cacert.pem") {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    fs::rename(&tmp, kept)?;
    Ok(list)
}

/// The bundle: Mozilla's list, Anvil's certificate authority, then Windows' roots,
/// each as PEM. A root in more than one is harmless to OpenSSL.
fn bundle_text(mozilla: &str, anvil: Option<&str>, windows: &[Vec<u8>]) -> String {
    let mut out = mozilla.trim_end().to_string();
    out.push('\n');
    if let Some(a) = anvil.map(str::trim).filter(|a| !a.is_empty()) {
        out += "\n# Anvil's certificate authority (.test over HTTPS)\n";
        out += a;
        out.push('\n');
    }
    if !windows.is_empty() {
        out += "\n# Windows' Root store\n";
        for der in windows {
            out += &pem(der);
        }
    }
    out
}

/// A DER certificate as PEM: base64 in lines of 64.
fn pem(der: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::with_capacity(der.len().div_ceil(3) * 4);
    for chunk in der.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            b64.push(if i <= chunk.len() {
                ABC[(n >> (18 - 6 * i)) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in b64.as_bytes().chunks(64) {
        out += std::str::from_utf8(line).unwrap_or_default();
        out.push('\n');
    }
    out + "-----END CERTIFICATE-----\n"
}

/// The certificates of the user's Root store, which holds the computer's too.
#[cfg(windows)]
fn windows_roots() -> Vec<Vec<u8>> {
    use windows_sys::Win32::Security::Cryptography::{
        CERT_CONTEXT, CertCloseStore, CertEnumCertificatesInStore, CertOpenSystemStoreW,
    };
    let name: Vec<u16> = "ROOT\0".encode_utf16().collect();
    let mut out = Vec::new();
    // SAFETY: the store is open from here to CertCloseStore; each context is read before
    // the next call, which frees it.
    unsafe {
        let store = CertOpenSystemStoreW(0, name.as_ptr());
        if store.is_null() {
            return out;
        }
        let mut cert: *const CERT_CONTEXT = std::ptr::null();
        loop {
            cert = CertEnumCertificatesInStore(store, cert).cast_const();
            if cert.is_null() {
                break;
            }
            let c = &*cert;
            if !c.pbCertEncoded.is_null() {
                out.push(
                    std::slice::from_raw_parts(c.pbCertEncoded, c.cbCertEncoded as usize).to_vec(),
                );
            }
        }
        CertCloseStore(store, 0);
    }
    out
}

#[cfg(not(windows))]
fn windows_roots() -> Vec<Vec<u8>> {
    Vec::new()
}

/// The `-d` arguments that point a PHP at the bundle (Windows), for each setting
/// neither Anvil's php.ini overrides (`ini`) nor the version's php.ini sets.
pub fn php_args(ini: &BTreeMap<String, String>, php_ini: &Path) -> Vec<String> {
    let bundle = bundle();
    if !cfg!(windows) || !bundle.exists() {
        return vec![];
    }
    let text = fs::read_to_string(php_ini).unwrap_or_default();
    args_for(ini, &text, &bundle)
}

fn args_for(ini: &BTreeMap<String, String>, php_ini: &str, bundle: &Path) -> Vec<String> {
    SETTINGS
        .iter()
        .filter(|s| !ini.contains_key(**s) && !sets(php_ini, s))
        .flat_map(|s| ["-d".to_string(), format!("{s}={}", bundle.display())])
        .collect()
}

/// Whether php.ini gives `key` a value on a line not commented out.
fn sets(php_ini: &str, key: &str) -> bool {
    php_ini.lines().any(|l| {
        let l = l.trim();
        !l.starts_with(';')
            && l.split_once('=').is_some_and(|(k, v)| {
                k.trim() == key && !v.trim().trim_matches(['"', '\'']).is_empty()
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pem_is_base64_in_lines_of_64() {
        assert_eq!(
            pem(b"Man"),
            "-----BEGIN CERTIFICATE-----\nTWFu\n-----END CERTIFICATE-----\n"
        );
        assert!(pem(b"Ma").contains("\nTWE=\n"));
        assert!(pem(b"M").contains("\nTQ==\n"));
        assert!(pem(&[0xfb, 0xff]).contains("\n+/8=\n"));
        // 100 bytes: 33 groups of 3 and one byte, 136 characters in lines of 64, 64 and 8.
        let long = pem(&[0u8; 100]);
        let lines: Vec<&str> = long.lines().collect();
        assert_eq!(lines.len(), 5, "{long}");
        assert_eq!((lines[1].len(), lines[2].len()), (64, 64));
        assert_eq!(lines[3], "AAAAAA==");
    }

    #[test]
    fn the_bundle_is_mozilla_then_anvil_then_windows() {
        let moz = "-----BEGIN CERTIFICATE-----\nMOZ\n-----END CERTIFICATE-----\n\n";
        let anvil = "-----BEGIN CERTIFICATE-----\nANVIL\n-----END CERTIFICATE-----\n";
        let text = bundle_text(moz, Some(anvil), &[b"Man".to_vec()]);
        let (m, a, w) = (
            text.find("MOZ").unwrap(),
            text.find("ANVIL").unwrap(),
            text.find("TWFu").unwrap(),
        );
        assert!(m < a && a < w, "{text}");
        assert!(text.ends_with("-----END CERTIFICATE-----\n"));
        // Before Caddy made its CA, and with an empty Root store: Mozilla's alone.
        assert_eq!(
            bundle_text(moz, None, &[]),
            "-----BEGIN CERTIFICATE-----\nMOZ\n-----END CERTIFICATE-----\n"
        );
    }

    #[test]
    fn php_gets_the_bundle_unless_its_ini_names_one() {
        let b = Path::new("C:/Users/a b/.anvil/data/ca-bundle.pem");
        let none = BTreeMap::new();
        assert_eq!(
            args_for(
                &none,
                "memory_limit = 512M\n;curl.cainfo = \"C:/x.pem\"\n",
                b
            ),
            [
                "-d",
                "curl.cainfo=C:/Users/a b/.anvil/data/ca-bundle.pem",
                "-d",
                "openssl.cafile=C:/Users/a b/.anvil/data/ca-bundle.pem"
            ]
        );
        // The user's own, in php.ini or through Anvil, stands; an empty one doesn't count.
        let mine = "curl.cainfo = \"C:\\certs\\mine.pem\"\nopenssl.cafile =\n";
        assert_eq!(
            args_for(&none, mine, b),
            [
                "-d",
                "openssl.cafile=C:/Users/a b/.anvil/data/ca-bundle.pem"
            ]
        );
        let ini = BTreeMap::from([("openssl.cafile".to_string(), "C:/o.pem".to_string())]);
        assert!(args_for(&ini, mine, b).is_empty());
    }
}
