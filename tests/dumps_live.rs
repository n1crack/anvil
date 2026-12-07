//! Live check against real Laravel apps (needs the network and Anvil's PHP): the dump()
//! copy must leave pages as they were and log the right sources.
//! Run: cargo test --test dumps_live -- --ignored --nocapture
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

// Line numbers matter: the test expects dump sources at spike.php:5, :16 and :18.
const SPIKE: &str = r#"<?php
use Illuminate\Support\Facades\Route;
enum Suit: string { case Hearts = 'H'; case Spades = 'S'; }
Route::get('/d1', function () {
    dump('hello', 42, 3.14, true, null);
    dump(['a' => 1, 'b' => [1, 2, 3], 'nested' => ['deep' => ['deeper' => 'x']]]);
    $o = new stdClass; $o->name = 'Anvil'; $o->self = $o;
    dump($o);
    dump(new App\Models\User(['name' => 'Ada', 'email' => 'ada@example.com']));
    dump(collect([1, 2, 3]));
    dump(fn ($x) => $x * 2);
    dump(Suit::Hearts);
    dump(str_repeat('long ', 400));
    return 'after dumps';
});
Route::get('/dd', function () { dd(['x' => 1, 'y' => 'two']); });
// (spike's /req route was here)
Route::get('/col', function () { collect([1, 2])->dump(); return 'ok'; });
Route::get('/blade', fn () => view('spike'));
"#;
const BLADE: &str =
    "<html><head><title>s</title></head><body>\n@dump(['from' => 'blade'])\n</body></html>\n";
const EXPECTED: [(&str, &str, u32); 4] = [
    ("/d1", "spike.php", 5),
    ("/dd", "spike.php", 16),
    ("/col", "spike.php", 18),
    ("/blade", "spike.blade.php", 0),
];

/// Owns a `php -S` master and its workers (one process group); dropping ends the whole group.
struct Kill(Option<Child>);
impl Drop for Kill {
    fn drop(&mut self) {
        use nix::sys::signal::{Signal, killpg};
        use nix::unistd::Pid;
        let Some(mut c) = self.0.take() else { return };
        let g = Pid::from_raw(c.id() as i32);
        let _ = killpg(g, Signal::SIGTERM);
        let t = Instant::now();
        while killpg(g, None).is_ok() && t.elapsed() < Duration::from_secs(2) {
            let _ = c.try_wait(); // reap the master so the group can empty
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = killpg(g, Signal::SIGKILL);
        let _ = c.wait();
        let t = Instant::now();
        while killpg(g, None).is_ok() && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !std::thread::panicking() {
            assert!(killpg(g, None).is_err(), "php -S group {g} still alive");
        }
    }
}

fn run(cmd: &mut Command, what: &str) {
    let o = cmd.output().unwrap_or_else(|e| panic!("{what}: {e}"));
    assert!(
        o.status.success(),
        "{what} failed:\n{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn get(port: u16, path: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nSec-Fetch-Dest: document\r\nConnection: close\r\n\r\n").unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let status = raw[9..12].parse().unwrap();
    let body = raw.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("");
    // Chunked bodies: only the chunk sizes differ between runs; compare after dropping them.
    let body = if raw
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        unchunk(body)
    } else {
        body.to_string()
    };
    (status, body)
}

fn unchunk(mut b: &str) -> String {
    let mut out = String::new();
    while let Some((len, rest)) = b.split_once("\r\n") {
        let n = usize::from_str_radix(len.trim(), 16).unwrap_or(0);
        if n == 0 || rest.len() < n {
            break;
        }
        out.push_str(&rest[..n]);
        b = rest[n..].trim_start_matches("\r\n");
    }
    out
}

fn normalise(body: &str) -> String {
    let mut s = body.to_string();
    for (re, to) in [("sf-dump-", "sf-dump-X"), ("ref", "refX")] {
        s = digits_after(&s, re, to);
    }
    digits_after(&s, "#", "#X")
}

/// Replaces `<prefix><digits>` with `to` (no regex dependency).
fn digits_after(s: &str, prefix: &str, to: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(prefix) {
        out.push_str(&rest[..i]);
        let after = &rest[i + prefix.len()..];
        let n = after.bytes().take_while(u8::is_ascii_digit).count();
        if n > 0 {
            out.push_str(to)
        } else {
            out.push_str(prefix)
        }
        rest = &after[n..];
    }
    out.push_str(rest);
    out
}

/// Distinct `name.php:123` labels outside <script>/<style>.
fn labels(body: &str) -> Vec<String> {
    let mut s = body.to_string();
    for tag in ["script", "style"] {
        while let Some(a) = s.find(&format!("<{tag}")) {
            let Some(b) = s[a..].find(&format!("</{tag}>")) else {
                break;
            };
            s.replace_range(a..a + b + tag.len() + 3, "");
        }
    }
    let mut out = Vec::new();
    for (i, _) in s.match_indices(".php:") {
        let start = s[..i]
            .rfind(|c: char| !(c.is_alphanumeric() || "_.-".contains(c)))
            .map_or(0, |p| p + 1);
        let end = i + 5 + s[i + 5..].bytes().take_while(u8::is_ascii_digit).count();
        if end > i + 5 && start < i {
            out.push(s[start..end].to_string());
        }
    }
    // Laravel 10 labels a Blade dump with the view path and no line: `// resources/views/x.blade.php`.
    for (i, _) in s.match_indices("// ") {
        let rest = &s[i + 3..];
        if let Some(end) = rest.find("</span>") {
            let path = &rest[..end];
            if path.ends_with(".php") && !path.contains(char::is_whitespace) {
                out.push(path.to_string());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn serve(php: &Path, app: &Path, prepend: Option<&Path>, log: Option<&Path>) -> (Kill, u16) {
    let port = free_port();
    let mut c = Command::new(php);
    if let Some(p) = prepend {
        c.arg("-d")
            .arg(format!("auto_prepend_file={}", p.display()));
    }
    c.args(["-S", &format!("127.0.0.1:{port}"), "-t", "public"])
        .current_dir(app);
    c.env("PHP_CLI_SERVER_WORKERS", "8");
    if let Some(l) = log {
        c.env("ANVIL_DUMPS", l);
    }
    use std::os::unix::process::CommandExt;
    let child = c
        .process_group(0)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut guard = Kill(Some(child));
    let t = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        let exited = guard.0.as_mut().unwrap().try_wait().unwrap();
        assert!(exited.is_none(), "php -S exited early: {exited:?}");
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "php -S did not start"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    (guard, port)
}

fn newest_php() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var("HOME").ok()?).join(".anvil/php");
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    v.sort_by_key(|p| {
        p.file_name()
            .unwrap()
            .to_string_lossy()
            .split('.')
            .filter_map(|x| x.parse::<u32>().ok())
            .collect::<Vec<_>>()
    });
    v.into_iter()
        .rev()
        .map(|p| p.join("php"))
        .find(|p| p.exists())
}

/// The tests here one at a time: one sets the process env its children inherit.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lines(log: &Path) -> Vec<String> {
    std::fs::read_to_string(log)
        .map(|s| s.lines().map(String::from).collect())
        .unwrap_or_default()
}

#[test]
#[ignore = "live: needs the network, Anvil's PHP and Composer"]
fn dumps_live() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(php) = newest_php() else {
        println!("skipped: no PHP under ~/.anvil/php");
        return;
    };
    let composer = PathBuf::from(std::env::var("HOME").unwrap()).join(".anvil/bin/composer.phar");
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    // Anvil's home and the XDG ones, for this process and every child (PHP, Composer).
    for (k, v) in [
        ("ANVIL_HOME", home.clone()),
        ("XDG_DATA_HOME", tmp.path().join("xdg-data")),
        ("XDG_CONFIG_HOME", tmp.path().join("xdg-config")),
    ] {
        std::fs::create_dir_all(&v).unwrap();
        // SAFETY: the tests here run one at a time (`ONE`), and nothing else of this binary runs.
        unsafe { std::env::set_var(k, v) };
    }
    anvil::browser::write_files().unwrap();
    let wrap = tmp.path().join("wrap.php");
    let log = home.join("log/dumps/t.log");
    std::fs::write(
        &wrap,
        format!("<?php $_SERVER['ANVIL_DUMPS'] = getenv('ANVIL_DUMPS'); require '{}/inject/prepend.php';", home.display()),
    )
    .unwrap();

    for (ver, label) in [
        ("^10", "laravel 10"),
        ("^11", "laravel 11"),
        ("^13", "laravel 13"),
    ] {
        let t0 = Instant::now();
        let dir = tmp.path().join(label.replace(' ', "-"));
        std::fs::create_dir_all(&dir).unwrap();
        let app = dir.join("app");
        let create = |php: &Path| {
            let mut c = Command::new(php);
            c.arg(&composer)
                .args([
                    "create-project",
                    &format!("laravel/laravel:{ver}"),
                    "app",
                    "--prefer-dist",
                    "--no-scripts",
                    "-q",
                    "--no-interaction",
                ])
                .current_dir(&dir)
                .env("COMPOSER_HOME", dir.join("ch"))
                .env("COMPOSER_CACHE_DIR", dir.join("cc"))
                // Old Laravel majors carry security advisories; this is a throwaway app.
                .env("COMPOSER_NO_SECURITY_BLOCKING", "1");
            c.output().unwrap()
        };
        let o = create(&php);
        assert!(
            o.status.success(),
            "create-project {ver}:\n{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        let artisan = |args: &[&str]| {
            run(
                Command::new(&php)
                    .arg("artisan")
                    .args(args)
                    .current_dir(&app),
                "artisan",
            )
        };
        let env = std::fs::read_to_string(app.join(".env.example")).unwrap_or_default();
        let env: String = env
            .lines()
            .filter(|l| {
                !l.starts_with("SESSION_DRIVER")
                    && !l.starts_with("CACHE_STORE")
                    && !l.starts_with("CACHE_DRIVER")
            })
            .map(|l| format!("{l}\n"))
            .collect::<String>()
            + "SESSION_DRIVER=file\nCACHE_STORE=file\nCACHE_DRIVER=file\n";
        std::fs::write(app.join(".env"), env).unwrap();
        artisan(&["key:generate"]);
        std::fs::write(app.join("routes/spike.php"), SPIKE).unwrap();
        let web = app.join("routes/web.php");
        let w = std::fs::read_to_string(&web).unwrap() + "\nrequire __DIR__.'/spike.php';\n";
        std::fs::write(web, w).unwrap();
        std::fs::write(app.join("resources/views/spike.blade.php"), BLADE).unwrap();
        let setup = t0.elapsed();

        let without: Vec<_> = {
            let (g, p) = serve(&php, &app, None, None);
            let r: Vec<_> = EXPECTED.iter().map(|e| get(p, e.0)).collect();
            drop(g);
            r
        };
        let _ = std::fs::remove_file(&log);
        let (g, p) = serve(&php, &app, Some(&wrap), Some(&log));
        let with: Vec<_> = EXPECTED.iter().map(|e| get(p, e.0)).collect();
        for (i, (path, _, _)) in EXPECTED.iter().enumerate() {
            assert_eq!(without[i].0, with[i].0, "{label} {path}: status");
            assert_eq!(
                normalise(&without[i].1),
                normalise(&with[i].1),
                "{label} {path}: body differs"
            );
            assert_eq!(
                labels(&without[i].1),
                labels(&with[i].1),
                "{label} {path}: labels differ"
            );
            if *path == "/d1" || *path == "/blade" {
                assert!(
                    !labels(&without[i].1).is_empty(),
                    "{label} {path}: no labels to compare"
                );
            }
        }
        // Sources in the log.
        let rows: Vec<serde_json::Value> = lines(&log)
            .iter()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let sources: std::collections::BTreeSet<(String, u64)> = rows
            .iter()
            .map(|r| {
                (
                    Path::new(r["file"].as_str().unwrap())
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    r["line"].as_u64().unwrap(),
                )
            })
            .collect();
        for (path, file, line) in EXPECTED {
            // Laravel 10's Collection::dump() calls VarDumper::dump() directly, not dump(), so
            // Anvil's copy never sees it (reported as a product limitation, not hidden).
            if ver == "^10" && path == "/col" {
                assert!(
                    !sources.contains(&(file.to_string(), line as u64)),
                    "{label}: /col is now captured, drop this exception"
                );
                continue;
            }
            assert!(
                sources.contains(&(file.to_string(), line as u64)),
                "{label} {path}: no {file}:{line} in {sources:?}"
            );
        }

        // k: lines one sequential /d1 adds.
        let before = lines(&log).len();
        get(p, "/d1");
        let k = lines(&log).len() - before;
        assert_eq!(k, 8, "{label}: lines per /d1 (one per dump() call)");
        let row5 = rows
            .iter()
            .find(|r| r["line"] == 5 && r["url"] == "/d1")
            .expect("line-5 row");
        let t5 = row5["text"].as_str().unwrap();
        assert!(
            t5.contains("\"hello\"") && t5.contains("42"),
            "{label}: line-5 text: {t5}"
        );
        let before = lines(&log).len();
        let hs: Vec<_> = (0..20)
            .map(|_| std::thread::spawn(move || get(p, "/d1").0))
            .collect();
        for h in hs {
            assert_eq!(h.join().unwrap(), 200);
        }
        let all = lines(&log);
        assert_eq!(all.len() - before, 20 * k, "{label}: parallel lines");
        for l in &all {
            serde_json::from_str::<serde_json::Value>(l)
                .unwrap_or_else(|e| panic!("{label}: torn line {l:?}: {e}"));
        }
        drop(g);
        println!(
            "{label}: PASS statuses={:?} sources={sources:?} k={k} parallel={} setup={setup:.1?} total={:.1?}",
            with.iter().map(|r| r.0).collect::<Vec<_>>(),
            20 * k,
            t0.elapsed()
        );
    }
}

/// What the differential runs: `php calls.php <log or -> <Anvil's dump.php> <handler> <case>`.
/// With a log, Anvil's file comes first, as the prepend loads it. Each call prints what it
/// showed, then what it returned or threw.
const CALLS: &str = r#"<?php
if ($argv[1] !== '-') { $_SERVER['ANVIL_DUMPS'] = $argv[1]; require $argv[2]; }
require __DIR__ . '/vendor/autoload.php';
use Symfony\Component\VarDumper\Cloner\VarCloner;
use Symfony\Component\VarDumper\Dumper\CliDumper;
use Symfony\Component\VarDumper\Dumper\ContextProvider\SourceContextProvider;
use Symfony\Component\VarDumper\VarDumper;
if ($argv[3] === 'listener') { // as http-kernel's DumpListener: the source and label before the value
    $c = new VarCloner(); $d = new CliDumper(); $p = new SourceContextProvider();
    VarDumper::setHandler(function ($var, ?string $label = null) use ($c, $d, $p) {
        $s = $p->getContext();
        echo basename($s['file']), ':', $s['line'], ' ', $label === null ? '' : "$label ", rtrim($d->dump($c->cloneVar($var), true)), "\n";
    });
}
$try = function (callable $f) { try { echo '= ', json_encode($f()), "\n"; } catch (\Throwable $e) { echo get_class($e), ': ', $e->getMessage(), "\n"; } };
switch ($argv[4]) {
    case 'dump':
        $try(fn () => dump('x'));
        $try(fn () => dump('a', 'b'));
        $try(fn () => dump(foo: 42));
        $try(fn () => dump(1, foo: 2));
        $try(fn () => dump());
        break;
    case 'dd': dd('a', 'b');
    case 'dd-one': dd('x');
    case 'dd-label': dd(foo: 42);
    case 'dd-none': dd();
    case 'roll': // over 1 MiB in one request
        VarDumper::setHandler(fn () => null);
        for ($i = 0; $i < 300; $i++) dump(str_repeat('x', 5000));
}
"#;

/// Anvil's dump() and dd() against var-dumper's own, version by version: the same output,
/// status and return values (or errors) for plain, labelled, several and no arguments, with
/// the default handler and with a DumpListener-like one.
/// Run: cargo test --test dumps_live var_dumper -- --ignored --nocapture
#[test]
#[ignore = "live: needs the network, Anvil's PHP and Composer"]
fn var_dumper_differential() {
    use std::os::unix::fs::PermissionsExt;
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(php) = newest_php() else {
        println!("skipped: no PHP under ~/.anvil/php");
        return;
    };
    let composer = PathBuf::from(std::env::var("HOME").unwrap()).join(".anvil/bin/composer.phar");
    let tmp = tempfile::tempdir().unwrap();
    // Every child gets temp homes of its own.
    let homes: Vec<(&str, PathBuf)> = [
        "ANVIL_HOME",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "COMPOSER_HOME",
        "COMPOSER_CACHE_DIR",
    ]
    .into_iter()
    .map(|k| (k, tmp.path().join(k.to_lowercase())))
    .collect();
    let cmd = |dir: &Path| {
        let mut c = Command::new(&php);
        c.current_dir(dir).envs(homes.iter().map(|(k, v)| (k, v)));
        c
    };
    // Anvil's file at a path that ends as Symfony's, as `browser::write_files` puts it.
    let anvil = tmp
        .path()
        .join("inject/symfony/var-dumper/Resources/functions/dump.php");
    std::fs::create_dir_all(anvil.parent().unwrap()).unwrap();
    std::fs::write(&anvil, anvil::dumps::PHP).unwrap();
    let cases = ["dump", "dd", "dd-one", "dd-label", "dd-none"];
    let mut table = vec![format!("| var-dumper | handler | {} |", cases.join(" | "))];
    let mut failed = vec![];
    for ver in ["5.4.*", "6.0.*", "6.2.*", "6.4.*", "7.0.*", "7.*", "8.*"] {
        let dir = tmp.path().join(ver.replace('*', "x"));
        std::fs::create_dir_all(&dir).unwrap();
        run(
            cmd(&dir).arg(&composer).args([
                "require",
                "-q",
                "--no-interaction",
                &format!("symfony/var-dumper:{ver}"),
            ]),
            "composer require",
        );
        let installed: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("vendor/composer/installed.json")).unwrap(),
        )
        .unwrap();
        let version = installed["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "symfony/var-dumper")
            .unwrap()["version"]
            .as_str()
            .unwrap()
            .to_string();
        std::fs::write(dir.join("calls.php"), CALLS).unwrap();
        let log = dir.join("dumps.log");
        for handler in ["default", "listener"] {
            let mut row = vec![];
            for case in cases {
                let go = |log: Option<&Path>| {
                    let o = cmd(&dir)
                        .arg("calls.php")
                        .arg(log.map_or("-".as_ref(), |l| l.as_os_str()))
                        .arg(&anvil)
                        .args([handler, case])
                        .output()
                        .unwrap();
                    (
                        o.status.code(),
                        normalise(&String::from_utf8_lossy(&o.stdout)),
                        normalise(&String::from_utf8_lossy(&o.stderr)),
                    )
                };
                let (without, with) = (go(None), go(Some(&log)));
                if version.starts_with("v6.4") && handler == "listener" && case == "dump" {
                    println!("{version} listener dump, without Anvil:\n{}", without.1);
                }
                row.push(if without == with { "same" } else { "DIFF" });
                if without != with {
                    failed.push(format!(
                        "{version} {handler} {case}:\n  without: {without:?}\n  with:    {with:?}"
                    ));
                }
            }
            table.push(format!("| {version} | {handler} | {} |", row.join(" | ")));
        }
        assert!(!lines(&log).is_empty(), "{version}: nothing copied");
        // A loop of dumps in one request rolls the log, and both files are the owner's alone.
        let _ = std::fs::remove_file(&log);
        let o = cmd(&dir)
            .arg("calls.php")
            .arg(&log)
            .arg(&anvil)
            .args(["quiet", "roll"])
            .output()
            .unwrap();
        assert!(o.status.success(), "{version} roll: {o:?}");
        let mode = |p: &Path| {
            std::fs::metadata(p)
                .map(|m| m.permissions().mode() & 0o777)
                .ok()
        };
        let modes = (mode(&log), mode(&dir.join("dumps.log.1")));
        if modes != (Some(0o600), Some(0o600)) {
            failed.push(format!(
                "{version} roll: modes of the log and .1: {modes:?}"
            ));
        }
    }
    println!("{}", table.join("\n"));
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
