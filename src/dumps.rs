//! Dumps: Laravel's and Symfony's `dump()` and `dd()` keep their output on the page, and a
//! text copy goes to the app's dump log. PHP gets its own `dump.php` through the prepend
//! (`browser::write_files`); the log is read by the same collectors as the browser's.

use crate::{Site, apps};
use std::path::PathBuf;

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
