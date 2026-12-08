//! Rebuild on save: a plain Rust or Go app restarts when one of its sources changes, as
//! `laravel dev`'s watchers (nodemon, air) do for Laravel Rust and Go apps.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Quiet time after the last change before the restart: a burst (a `git checkout` of 200
/// files) is one restart.
const QUIET: Duration = Duration::from_millis(300);

/// Whether a change at `rel`, inside the app's folder, rebuilds an app on `runtime`
/// (`rust` or `go`): its sources, manifests and .env, not build output, dependencies,
/// hidden folders or editors' temp files.
pub fn relevant(runtime: &str, rel: &Path) -> bool {
    let parts = parts(rel);
    let Some((name, dirs)) = parts.split_last() else {
        return false;
    };
    let name = name.as_str();
    let temp = name.ends_with('~')
        || name.starts_with(".#")
        || name.ends_with(".swp")
        || name.ends_with(".swx")
        || name == "4913";
    if temp || skipped(runtime, dirs) {
        return false;
    }
    let (ext, files) = match runtime {
        "rust" => (".rs", ["Cargo.toml", "Cargo.lock", ".env"]),
        "go" => (".go", ["go.mod", "go.sum", ".env"]),
        _ => return false,
    };
    name.ends_with(ext) || files.contains(&name)
}

fn parts(rel: &Path) -> Vec<String> {
    rel.iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// Whether the folder `dirs`, inside the app's, holds none of its sources: build output,
/// dependencies, hidden folders. A Rust app's `target` is cargo's output at any depth (a
/// nested crate's), unless it's a module inside `src/`; `vendor` is only the project's own.
fn skipped(runtime: &str, dirs: &[String]) -> bool {
    dirs.iter().enumerate().any(|(i, d)| {
        d.starts_with('.')
            || d == "node_modules"
            || (i == 0 && (d == "target" || d == "vendor"))
            || (runtime == "rust" && d == "target" && !dirs[..i].iter().any(|a| a == "src"))
    })
}

/// When the restart is due: `QUIET` after the last relevant change.
#[derive(Default)]
struct Debounce(Option<Instant>);

impl Debounce {
    fn change(&mut self, now: Instant) {
        self.0 = Some(now + QUIET);
    }

    /// How long to wait for the next change: until the restart is due, or (`None`) for
    /// ever when none is pending.
    fn wait(&self, now: Instant) -> Option<Duration> {
        self.0.map(|due| due.saturating_duration_since(now))
    }

    /// Whether the restart is due now; it then no longer is.
    fn due(&mut self, now: Instant) -> bool {
        let due = self.0.is_some_and(|d| now >= d);
        if due {
            self.0 = None;
        }
        due
    }
}

/// Whether `e`, under one of `roots`, rebuilds: a relevant file's contents, name or
/// existence changed (not only its metadata: a chmod, `touch`, a Finder tag), or events were
/// dropped where sources may be (not in target/ under a build's load).
/// ponytail: FSEvents repeats a file's "created" for ~30 s, so a chmod of a file that new
/// still rebuilds; compare contents if that ever matters.
fn counts(e: &notify::Event, roots: &[PathBuf], runtime: &str) -> bool {
    use notify::event::{EventKind, ModifyKind};
    let under = |p: &PathBuf| {
        roots
            .iter()
            .find_map(|r| p.strip_prefix(r).ok().map(Path::to_path_buf))
    };
    if e.need_rescan() {
        // inotify's overflow names no folder.
        return e.paths.is_empty()
            || e.paths
                .iter()
                .filter_map(under)
                .any(|rel| !skipped(runtime, &parts(&rel)));
    }
    !matches!(
        e.kind,
        EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(_))
    ) && e
        .paths
        .iter()
        .filter_map(under)
        .any(|rel| relevant(runtime, &rel))
}

/// An app's folder being watched; dropping it stops, a restart pending included.
pub struct Watcher {
    _watcher: notify::RecommendedWatcher,
}

/// Watch `dir` and call `restart` after relevant changes (`relevant`), one at a time:
/// changes during a restart make one more, never a pile.
/// ponytail: on Linux inotify watches every folder, target/ too; watch only the sources'
/// folders if that ever hits the watch limit.
pub fn watch(
    dir: &Path,
    runtime: &'static str,
    restart: impl Fn() + Send + 'static,
) -> notify::Result<Watcher> {
    use notify::Watcher as _;
    let (tx, rx) = mpsc::channel::<notify::Result<notify::Event>>();
    let mut w = notify::recommended_watcher(tx)?;
    w.watch(dir, notify::RecursiveMode::Recursive)?;
    // FSEvents names the real path (/private/tmp for /tmp).
    let roots: Vec<PathBuf> = [
        Some(dir.to_path_buf()),
        crate::platform::canonicalize(dir).ok(),
    ]
    .into_iter()
    .flatten()
    .collect();
    std::thread::spawn(move || {
        let mut d = Debounce::default();
        loop {
            let got = match d.wait(Instant::now()) {
                Some(t) => rx.recv_timeout(t),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match got {
                Ok(Ok(e)) if counts(&e, &roots, runtime) => d.change(Instant::now()),
                Err(RecvTimeoutError::Disconnected) => return,
                _ => {}
            }
            if d.due(Instant::now()) {
                restart();
            }
        }
    });
    Ok(Watcher { _watcher: w })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sources_manifests_and_env_rebuild() {
        let yes = |rt, p: &str| relevant(rt, Path::new(p));
        for p in [
            "src/main.rs",
            "build.rs",
            "crates/db/src/lib.rs",
            "Cargo.toml",
            "Cargo.lock",
            ".env",
            "crates/db/Cargo.toml",
        ] {
            assert!(yes("rust", p), "{p}");
        }
        for p in ["main.go", "cmd/api/main.go", "go.mod", "go.sum", ".env"] {
            assert!(yes("go", p), "{p}");
        }
        for (rt, p) in [
            ("rust", "target/debug/build/x/out/gen.rs"),
            ("rust", ".git/index"),
            ("rust", "src/.hidden/a.rs"),
            ("rust", "web/node_modules/x/index.rs"),
            ("rust", "vendor/x/src/lib.rs"),
            ("rust", "src/main.rs~"),
            ("rust", "src/.#main.rs"),
            ("rust", "src/.main.rs.swp"),
            ("rust", "src/.main.rs.swx"),
            ("rust", "src/4913"),
            ("rust", "README.md"),
            ("rust", "main.go"),
            ("go", "vendor/github.com/x/y.go"),
            ("go", "main_test.go~"),
            ("go", "src/main.rs"),
            ("go", ".env.example"),
            ("node", "index.js"),
            ("rust", ""),
        ] {
            assert!(!yes(rt, p), "{rt} {p}");
        }
        // A nested crate's target/ is build output; a `target` module in src/ isn't.
        assert!(!yes("rust", "tools/gen/target/debug/build/x/out/gen.rs"));
        assert!(yes("rust", "src/target/mod.rs"));
        assert!(yes("rust", "crates/db/src/target/mod.rs"));
        assert!(yes("go", "internal/vendor/x.go"));
        // Go builds nothing into target/: a package may be named so.
        assert!(yes("go", "internal/target/deploy.go"));
        assert!(!yes("go", "target/x.go"));
    }

    #[test]
    fn contents_names_and_dropped_events_count_metadata_doesnt() {
        use notify::event::{
            CreateKind, DataChange, EventKind, Flag, MetadataKind, ModifyKind, RenameMode,
        };
        let roots = [PathBuf::from("/app")];
        let at = |kind, p: &str| notify::Event::new(kind).add_path(PathBuf::from(p));
        let data = EventKind::Modify(ModifyKind::Data(DataChange::Content));
        assert!(counts(&at(data, "/app/src/main.rs"), &roots, "rust"));
        let made = EventKind::Create(CreateKind::File);
        assert!(counts(&at(made, "/app/src/new.rs"), &roots, "rust"));
        let renamed = EventKind::Modify(ModifyKind::Name(RenameMode::Any));
        assert!(counts(&at(renamed, "/app/main.go"), &roots, "go"));
        for meta in [
            MetadataKind::Any,
            MetadataKind::Other,
            MetadataKind::Ownership,
            MetadataKind::Extended,
        ] {
            let e = at(
                EventKind::Modify(ModifyKind::Metadata(meta)),
                "/app/src/main.rs",
            );
            assert!(!counts(&e, &roots, "rust"), "{meta:?}");
        }
        assert!(!counts(&at(data, "/app/README.md"), &roots, "rust"));
        assert!(!counts(&at(data, "/elsewhere/src/main.rs"), &roots, "rust"));
        let dropped = |p: &str| at(EventKind::Other, p).set_flag(Flag::Rescan);
        assert!(counts(&dropped("/app"), &roots, "rust"));
        assert!(counts(&dropped("/app/src/db"), &roots, "rust"));
        let overflow = notify::Event::new(EventKind::Other).set_flag(Flag::Rescan);
        assert!(counts(&overflow, &roots, "rust"));
        // Where a build writes thousands of files, or out of the app: no restart.
        assert!(!counts(&dropped("/app/target/debug/deps"), &roots, "rust"));
        assert!(!counts(&dropped("/app/.git"), &roots, "rust"));
        assert!(!counts(&dropped("/elsewhere"), &roots, "rust"));
    }

    #[test]
    fn a_burst_is_one_restart_once_quiet() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut d = Debounce::default();
        assert_eq!(d.wait(t0), None, "nothing pending: wait for a change");
        assert!(!d.due(t0));
        // 200 files over 150 ms: each change moves the restart on.
        for i in 0..200 {
            d.change(ms(i * 3 / 4));
        }
        assert_eq!(d.wait(ms(149)), Some(Duration::from_millis(300)));
        assert!(!d.due(ms(400)));
        assert!(d.due(ms(449)));
        assert!(!d.due(ms(450)), "once");
        assert_eq!(d.wait(ms(450)), None);
    }

    /// A real watcher: a burst of saves is one restart, a file of no interest none, and
    /// dropping it ends its thread.
    #[test]
    fn saves_restart_once_and_a_dropped_watcher_ends() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join("target")).unwrap();
        let (tx, rx) = mpsc::channel();
        let w = watch(dir.path(), "rust", move || tx.send(()).unwrap()).unwrap();
        // FSEvents starts reporting a moment after the stream is set up.
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(dir.path().join("target/out.rs"), "").unwrap();
        std::fs::write(dir.path().join("README.md"), "").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(1500)).is_err());
        for i in 0..20 {
            std::fs::write(dir.path().join(format!("src/m{i}.rs")), "").unwrap();
        }
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            rx.recv_timeout(Duration::from_millis(1500)).is_err(),
            "one restart"
        );
        drop(w);
        // The thread's end drops `restart`, and with it the sender.
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    /// Saves while the app restarts are one more restart after it, never a pile.
    #[test]
    fn saves_during_a_restart_are_one_more() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let (tx, rx) = mpsc::channel();
        let _w = watch(dir.path(), "rust", move || {
            tx.send(Instant::now()).unwrap();
            std::thread::sleep(Duration::from_secs(1));
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(src.join("a.rs"), "").unwrap();
        let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        for i in 0..5 {
            std::fs::write(src.join(format!("b{i}.rs")), "").unwrap();
            std::thread::sleep(Duration::from_millis(100));
        }
        let second = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(second >= first + Duration::from_secs(1), "after the first");
        assert!(rx.recv_timeout(Duration::from_secs(2)).is_err(), "one more");
    }
}
