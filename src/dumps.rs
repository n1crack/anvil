//! Dumps: Laravel's and Symfony's `dump()` and `dd()` keep their output on the page, and a
//! text copy goes to the app's dump log. PHP gets its own `dump.php` through the prepend
//! (`browser::write_files`); the log is read by the same collectors as the browser's.

use crate::{Site, apps};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The functions, written under `browser::dir()` by `browser::write_files`.
pub const PHP: &str = include_str!("dumps/dump.php");

/// Ends as Symfony's own file does, so Laravel's dump source lookup finds the caller as before.
pub fn php_file() -> PathBuf {
    crate::browser::dir().join("symfony/var-dumper/Resources/functions/dump.php")
}

/// An app's dump log.
pub fn file(site: &str) -> PathBuf {
    crate::home()
        .join("log")
        .join("dumps")
        .join(format!("{site}.log"))
}

/// Whether an app's unset switch is on: Laravel's, Statamic's and Symfony's dump() is
/// var-dumper's. Another PHP app may define its own before its autoloader, which would then
/// clash with Anvil's ("Cannot redeclare dump()").
pub fn default_on(kind: &str) -> bool {
    matches!(kind, "laravel" | "statamic" | "symfony")
}

/// A PHP app with var-dumper installed, served by PHP-FPM: one whose switch can copy its dumps.
/// Octane's workers get no env from Caddy.
// ponytail: an app with laravel/octane counts as Octane even with its row hidden or while Octane is stopped (PHP-FPM answers then); `processes::octane_row` knows, at a project file read per app
pub fn can(site: &Site) -> bool {
    apps::is_php(&site.kind)
        && site.php.is_some()
        && site.octane_ports.is_none()
        && site.path.join("vendor/symfony/var-dumper").is_dir()
}

/// `can`, with the switch on.
pub fn on(site: &Site) -> bool {
    site.dumps && can(site)
}

/// Turn an app's switch on or off. A worktree keeps its own choice; an app's at its kind's
/// default is unset.
pub fn set(cfg: &mut crate::Config, site: &str, on: bool) -> anyhow::Result<()> {
    let name = crate::site_name(site);
    let Some(s) = crate::sites(cfg).into_iter().find(|s| s.name == name) else {
        anyhow::bail!("No app named {site}");
    };
    if !apps::is_php(&s.kind) {
        anyhow::bail!(
            "Dumps works for PHP apps; {name} is a {} app",
            apps::label(&s.kind)
        );
    }
    let keep = s.worktree_of.is_some() || on != default_on(&s.kind);
    cfg.sites.entry(name).or_default().dumps = keep.then_some(on);
    Ok(())
}

/// One `dump()` or `dd()` call, as `dump.php` writes it: a line of JSON.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Dump {
    pub t: f64,
    pub kind: String,
    pub file: String,
    pub line: u64,
    pub method: Option<String>,
    pub url: Option<String>,
    pub text: String,
}

#[derive(Serialize, Debug, Default)]
pub struct Page {
    /// Oldest first.
    pub dumps: Vec<Dump>,
    /// Where the next read starts (`read`'s `from`).
    pub end: u64,
    /// The whole log (a read from 0, or one whose place two rolls lost): the reader replaces
    /// what it had rather than adding to it.
    pub reset: bool,
}

/// The whole lines of `path` from byte `from`, parsed, and where the last whole line ends.
/// A last line without `\n` is still being written and is left for the next read.
fn lines(path: &Path, from: u64, dumps: &mut Vec<Dump>) -> Result<u64> {
    let Ok(mut f) = std::fs::File::open(path) else {
        return Ok(0);
    };
    let len = f.metadata()?.len();
    let mut end = from;
    f.seek(SeekFrom::Start(end))?;
    for line in BufReader::new(f).split(b'\n') {
        let line = line?;
        if end + line.len() as u64 >= len {
            break; // no newline after it
        }
        end += line.len() as u64 + 1;
        if let Ok(d) = serde_json::from_slice(&line) {
            dumps.push(d);
        }
    }
    Ok(end)
}

/// The dumps written since `from`, oldest first, and where the next read starts. From 0, the
/// whole log: the rolled `<path>.1`, then `path`. Lines that are not dumps are skipped.
pub fn read(path: &Path, from: u64) -> Result<Page> {
    let mut old = path.as_os_str().to_owned();
    old.push(".1");
    let old = PathBuf::from(old);
    let len = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    // A log shorter than `from` was rolled since: the rest of what `from` pointed into is `.1`
    // now. A `.1` shorter too was rolled again: all of it is read anew.
    // ponytail: two rolls with `.1` past `from`, or a roll and regrowth past `from`, read as one roll or none; a file identity (inode) would tell
    let rolled = from > len(path);
    let reset = from == 0 || (rolled && len(&old) < from);
    let mut dumps = Vec::new();
    if reset || rolled {
        lines(&old, if reset { 0 } else { from }, &mut dumps)?;
    }
    let end = lines(path, if reset || rolled { 0 } else { from }, &mut dumps)?;
    Ok(Page { dumps, end, reset })
}

pub fn any(sites: &[Site]) -> bool {
    sites.iter().any(on)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dumps_site(dir: &std::path::Path) -> Site {
        std::fs::create_dir_all(dir.join("vendor/symfony/var-dumper")).unwrap();
        let mut s = crate::tests::site("shop", dir.to_str().unwrap(), Some("8.4"));
        s.kind = "laravel".into();
        s.dumps = true;
        s
    }

    fn row(n: u64) -> String {
        format!(
            "{{\"t\":1.5,\"kind\":\"dump\",\"file\":\"a.php\",\"line\":{n},\"method\":null,\"url\":null,\"text\":\"x\"}}\n"
        )
    }

    #[test]
    fn reads_whole_lines_and_leaves_a_torn_one() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("shop.log");
        let torn = row(3);
        let (head, tail) = torn.split_at(6);
        std::fs::write(&p, format!("{}{}{head}", row(1), row(2))).unwrap();
        let page = read(&p, 0).unwrap();
        assert_eq!(page.dumps.len(), 2);
        assert_eq!(page.end, (row(1).len() + row(2).len()) as u64);
        // From 0 is the whole log: the reader replaces what it had.
        assert!(page.reset);
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        std::io::Write::write_all(&mut f, tail.as_bytes()).unwrap();
        let next = read(&p, page.end).unwrap();
        assert_eq!(next.dumps.len(), 1);
        assert_eq!(next.dumps[0].line, 3);
        assert_eq!(next.end, std::fs::metadata(&p).unwrap().len());
        assert!(!next.reset);
    }

    #[test]
    fn skips_lines_that_are_not_dumps() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("shop.log");
        std::fs::write(&p, format!("{}garbage\n{}", row(1), row(2))).unwrap();
        assert_eq!(read(&p, 0).unwrap().dumps.len(), 2);
    }

    #[test]
    fn a_rolled_log_reads_the_older_copy_first() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("shop.log");
        std::fs::write(d.path().join("shop.log.1"), row(1)).unwrap();
        std::fs::write(&p, row(2)).unwrap();
        let page = read(&p, 0).unwrap();
        let at: Vec<u64> = page.dumps.iter().map(|d| d.line).collect();
        assert_eq!(at, [1, 2]);
        assert_eq!(page.end, row(2).len() as u64);
        // Only the older copy left: its dumps, end 0.
        std::fs::remove_file(&p).unwrap();
        let page = read(&p, 0).unwrap();
        assert_eq!((page.dumps.len(), page.end), (1, 0));
    }

    #[test]
    fn a_roll_between_reads_keeps_the_old_tail() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("shop.log");
        std::fs::write(&p, format!("{}{}", row(1), row(2))).unwrap();
        let first = read(&p, 0).unwrap();
        // Another dump, then PHP rolls the log and writes one more.
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        std::io::Write::write_all(&mut f, row(3).as_bytes()).unwrap();
        std::fs::rename(&p, d.path().join("shop.log.1")).unwrap();
        std::fs::write(&p, row(4)).unwrap();
        let next = read(&p, first.end).unwrap();
        let at: Vec<u64> = next.dumps.iter().map(|d| d.line).collect();
        assert_eq!(at, [3, 4]);
        assert!(!next.reset);
        assert_eq!(next.end, row(4).len() as u64);
    }

    #[test]
    fn an_old_copy_shorter_than_the_offset_starts_over() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("shop.log");
        let old = d.path().join("shop.log.1");
        std::fs::write(&old, row(1)).unwrap();
        std::fs::write(&p, row(2)).unwrap();
        // Rolled twice since: `.1` too is shorter than where the last read ended.
        let page = read(&p, 10_000).unwrap();
        assert!(page.reset);
        let at: Vec<u64> = page.dumps.iter().map(|d| d.line).collect();
        assert_eq!(at, [1, 2]);
        assert_eq!(page.end, row(2).len() as u64);
    }

    #[test]
    fn an_offset_past_the_end_starts_over() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("shop.log");
        std::fs::write(&p, row(1)).unwrap();
        let page = read(&p, 10_000).unwrap();
        assert!(page.reset);
        assert_eq!(page.dumps.len(), 1);
    }

    #[test]
    fn on_needs_the_switch_var_dumper_a_php_app_with_a_version_and_no_octane() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = dumps_site(dir.path());
        assert!(on(&s) && any(&[s.clone()]));
        s.dumps = false;
        assert!(!on(&s) && !any(&[s.clone()]));
        s.dumps = true;
        s.kind = "static".into();
        assert!(!on(&s));
        s.kind = "laravel".into();
        s.php = None;
        assert!(!on(&s));
        s.php = Some("8.4".into());
        // Octane's workers get no env from Caddy: nothing to copy to.
        s.octane_ports = Some((8100, 8101));
        assert!(!on(&s) && !can(&s));
        s.octane_ports = None;
        s.dumps = false;
        assert!(can(&s), "the switch can be turned on");
        s.dumps = true;
        std::fs::remove_dir_all(dir.path().join("vendor")).unwrap();
        assert!(!on(&s) && !can(&s));
    }

    #[test]
    fn the_dump_file_and_the_prepend_line_are_written() {
        let _g = crate::lock(&crate::ENV_LOCK);
        let home = tempfile::tempdir().unwrap();
        // SAFETY: every test that sets ANVIL_HOME holds ENV_LOCK.
        unsafe { std::env::set_var("ANVIL_HOME", home.path()) };
        crate::browser::write_files().unwrap();
        let php = std::fs::read_to_string(php_file()).unwrap();
        assert!(php_file().ends_with("symfony/var-dumper/Resources/functions/dump.php"));
        assert!(php.contains("function dump(") && php.contains("function dd("));
        assert!(php.contains("setMaxItems(400)") && php.contains("setMaxString(4096)"));
        assert!(php.contains("$_SERVER['ANVIL_DUMPS']"));
        assert!(home.path().join("log/dumps").is_dir());
        let prepend = std::fs::read_to_string(crate::browser::prepend_file()).unwrap();
        assert!(prepend.contains("!empty($_SERVER['ANVIL_DUMPS']) && !function_exists('dump')"));
        // Before the app's own prepend, so the app's file sees Anvil's functions.
        assert!(prepend.find("ANVIL_DUMPS").unwrap() < prepend.find("ANVIL_PREPEND").unwrap());
    }
}
