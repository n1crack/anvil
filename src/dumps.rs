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

/// A PHP app with var-dumper installed and the switch on.
pub fn on(site: &Site) -> bool {
    site.dumps
        && apps::is_php(&site.kind)
        && site.php.is_some()
        && site.path.join("vendor/symfony/var-dumper").is_dir()
}

/// Turn an app's switch on or off. A worktree keeps its own choice; an app's on is unset.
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
    let worktree = s.worktree_of.is_some();
    cfg.sites.entry(name).or_default().dumps = (!on || worktree).then_some(on);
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
    /// The log shrank (PHP rolled it), so it was read from its start.
    pub reset: bool,
}

/// The whole lines of `path` from byte `from`, parsed, and where the last whole line ends.
/// A last line without `\n` is still being written and is left for the next read.
fn lines(path: &Path, from: u64, dumps: &mut Vec<Dump>) -> Result<(u64, bool)> {
    let Ok(mut f) = std::fs::File::open(path) else {
        return Ok((0, false));
    };
    let len = f.metadata()?.len();
    let reset = from > len;
    let mut end = if reset { 0 } else { from };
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
    Ok((end, reset))
}

/// The dumps written since `from` (0: the whole log, the rolled `<path>.1` first). A log that
/// shrank is read from its start. Lines that are not dumps are skipped.
pub fn read(path: &Path, from: u64) -> Result<Page> {
    let mut dumps = Vec::new();
    if from == 0 {
        let mut old = path.as_os_str().to_owned();
        old.push(".1");
        lines(Path::new(&old), 0, &mut dumps)?;
    }
    let (end, reset) = lines(path, from, &mut dumps)?;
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
        assert!(!page.reset);
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        std::io::Write::write_all(&mut f, tail.as_bytes()).unwrap();
        let next = read(&p, page.end).unwrap();
        assert_eq!(next.dumps.len(), 1);
        assert_eq!(next.dumps[0].line, 3);
        assert_eq!(next.end, std::fs::metadata(&p).unwrap().len());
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
    fn an_offset_past_the_end_starts_over() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("shop.log");
        std::fs::write(&p, row(1)).unwrap();
        let page = read(&p, 10_000).unwrap();
        assert!(page.reset);
        assert_eq!(page.dumps.len(), 1);
    }

    #[test]
    fn on_needs_the_switch_var_dumper_and_a_php_app_with_a_version() {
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
        std::fs::remove_dir_all(dir.path().join("vendor")).unwrap();
        assert!(!on(&s));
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
