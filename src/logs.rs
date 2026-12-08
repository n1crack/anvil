//! Reading an app's log files without loading them: pages are read backwards
//! from the end, and Monolog entries (one header line plus any continuation
//! lines) are kept whole.

use crate::{Site, apps};
use anyhow::{Context, Result};
use serde::Serialize;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// How much one page reads.
pub const PAGE: u64 = 256 * 1024;
/// A window grows up to this to find the start of a long entry.
const MAX_WINDOW: u64 = 2 * 1024 * 1024;
/// Search gives up after this much of the file, or after `limit` matches.
pub const SEARCH_BYTES: u64 = 50 * 1024 * 1024;
const SEARCH_CHUNK: u64 = 1024 * 1024;

#[derive(Serialize, Debug, Clone)]
pub struct LogSource {
    pub id: String,
    pub label: String,
    pub path: String,
    pub bytes: u64,
    pub modified: u64,
}

#[derive(Serialize, Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub time: Option<String>,
    pub env: Option<String>,
    pub level: String,
    pub message: String,
    pub context: Option<String>,
    pub trace: Vec<String>,
}

#[derive(Serialize, Debug, Default)]
pub struct Page {
    /// Newest first.
    pub entries: Vec<Entry>,
    /// Pass as `before` to get older entries.
    pub start_offset: u64,
    /// Where new content will start; pass to `tail`.
    pub end_offset: u64,
    /// True when there is more before `start_offset`.
    pub truncated: bool,
}

/// A log file; a symlink is not one. A cloned project could point
/// `storage/logs/x.log` at any file, and Clear would empty it.
fn source(id: &str, label: &str, path: &Path) -> Option<LogSource> {
    let meta = fs::symlink_metadata(path).ok().filter(|m| m.is_file())?;
    Some(LogSource {
        id: id.into(),
        label: label.into(),
        path: path.display().to_string(),
        bytes: meta.len(),
        modified: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs()),
    })
}

/// Source id and log file of one of an app's processes, both by its id.
fn process_log(site: &str, p: &crate::processes::Process) -> (String, PathBuf) {
    (
        format!("proc:{}", p.id),
        crate::processes::log_file(site, &p.id),
    )
}

/// Source id and log file of a one-off script run once, by its name or id.
fn once_log(site: &str, script: &str) -> (String, PathBuf) {
    (
        format!("once:{}", crate::processes::process_id(script)),
        apps::log_file(&crate::processes::once_key(site, script)),
    )
}

/// What runs once: the app's scripts, and the Packages tab's Install and Update.
fn once_scripts(site: &Site) -> impl Iterator<Item = crate::processes::Script> {
    crate::processes::one_off_scripts(site)
        .into_iter()
        .chain(crate::packages::runs(&site.path))
}

/// The log files an app has, newest modified first, then Anvil's own.
pub fn sources(site: &Site) -> Vec<LogSource> {
    let dir = match site.kind.as_str() {
        "laravel" | "statamic" => Some(site.path.join("storage/logs")),
        "symfony" => Some(site.path.join("var/log")),
        _ => None,
    }
    // The log folder itself may be a link out of the project.
    .filter(|d| inside(d, &site.path));
    let mut out: Vec<LogSource> = dir
        .and_then(|d| fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.ends_with(".log")
                .then(|| source(&name, &name, &e.path()))
                .flatten()
        })
        .collect();
    // WordPress writes PHP's errors to one file, once WP_DEBUG_LOG is on.
    if site.kind == "wordpress" {
        let f = site.path.join("wp-content/debug.log");
        if inside(&f, &site.path) {
            out.extend(source("debug.log", "debug.log", &f));
        }
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.id.cmp(&b.id)));
    if apps::runs_process(&site.kind) {
        out.extend(source("app", "App output", &apps::log_file(&site.name)));
    }
    // The app's other processes, once they have written something.
    for p in crate::processes::detect(site) {
        let (id, path) = process_log(&site.name, &p);
        out.extend(source(&id, &p.name, &path));
    }
    // Commands run once, once they have written something.
    for script in once_scripts(site) {
        let (id, path) = once_log(&site.name, &script.id);
        let label = script.label();
        out.extend(source(&id, label, &path));
    }
    if let Some(v) = site.php.as_ref().filter(|_| apps::is_php(&site.kind)) {
        let path = crate::php_fpm_log(v);
        out.extend(source("php-fpm", &format!("PHP-FPM {v}"), &path));
    }
    out
}

fn inside(path: &Path, root: &Path) -> bool {
    match (
        crate::platform::canonicalize(path),
        crate::platform::canonicalize(root),
    ) {
        (Ok(p), Ok(r)) => p.starts_with(r),
        _ => false,
    }
}

/// The file of the app's own output (`app`) or a process's or script's (`proc:<id>`,
/// `once:<id>`), straight from its id when it has written something: the Dev tab polls each
/// row every 500 ms, and listing every source to find one costs 50× reading it (measured).
/// Ids are process ids, so the file stays the app's own in Anvil's log folder.
pub fn output_file(site: &Site, id: &str) -> Option<PathBuf> {
    let own = |x: &str| !x.is_empty() && crate::processes::process_id(x) == x;
    let path = match id.split_once(':') {
        None if id == "app" && apps::runs_process(&site.kind) => apps::log_file(&site.name),
        Some(("proc", p)) if own(p) => crate::processes::log_file(&site.name, p),
        Some(("once", x)) if own(x) => apps::log_file(&crate::processes::once_key(&site.name, x)),
        _ => return None,
    };
    source(id, id, &path).map(|_| path)
}

/// One of the app's sources by id or label; anything else is refused.
pub fn find(site: &Site, id: &str) -> Result<LogSource> {
    sources(site)
        .into_iter()
        // A process or command is found by its id only: its name could be another log's label.
        .find(|s| {
            s.id == id
                || (!s.id.starts_with("proc:")
                    && !s.id.starts_with("once:")
                    && s.label.eq_ignore_ascii_case(id))
        })
        .with_context(|| format!("{} has no log named {id}", site.name))
}

/// Empty a log file. Only the app's own sources can be cleared.
pub fn clear(site: &Site, id: &str) -> Result<()> {
    let src = find(site, id)?;
    fs::OpenOptions::new()
        .write(true)
        .open(&src.path)?
        .set_len(0)?;
    Ok(())
}

/// A page of entries ending at `before` (default: the end of the file).
pub fn read(path: &Path, before: Option<u64>, max_bytes: u64) -> Result<Page> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let end = before.unwrap_or(len).min(len);
    let (start, text) = window(&mut f, end, max_bytes, first_header)?;
    let mut entries: Vec<Entry> = split(&text).into_iter().map(entry).collect();
    entries.reverse();
    Ok(Page {
        entries,
        start_offset: start,
        end_offset: len,
        truncated: start > 0,
    })
}

/// The message of the newest non-empty line, from the file's last 8 KB only: a
/// process row's "last line" (a dev server's output has no entry headers to look for).
pub fn last_line(path: &Path) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(8 * 1024))).ok()?;
    let text = crate::read_lossy(f);
    text.lines()
        .rev()
        .map(|l| entry(l).message)
        .find(|m| !m.is_empty())
}

/// Entries appended since `from`. A file that shrank (cleared or rotated) starts over.
pub fn tail(path: &Path, from: u64) -> Result<Page> {
    let len = fs::metadata(path)?.len();
    let from = if from > len { 0 } else { from };
    if len - from > PAGE {
        return read(path, None, PAGE);
    }
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(from))?;
    let mut buf = Vec::new();
    f.take(len - from).read_to_end(&mut buf)?;
    // ponytail: content appended mid-entry shows as its own lines; Monolog writes whole entries at once.
    let mut entries: Vec<Entry> = split(&String::from_utf8_lossy(&buf))
        .into_iter()
        .map(entry)
        .collect();
    entries.reverse();
    Ok(Page {
        entries,
        start_offset: from,
        end_offset: len,
        truncated: false,
    })
}

/// A process's output as written, escape codes and all, for a terminal-like view.
#[derive(Serialize, Debug, Default)]
pub struct Text {
    pub text: String,
    /// Where new output will start; pass as `from` next time.
    pub end_offset: u64,
}

/// Output appended since `from`: at most the newest `PAGE`, from a line's start.
/// A file that shrank (cleared) starts over.
pub fn tail_text(path: &Path, from: u64) -> Result<Text> {
    let len = fs::metadata(path)?.len();
    let from = if from > len { 0 } else { from };
    let start = from.max(len.saturating_sub(PAGE));
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.take(len - start).read_to_end(&mut buf)?;
    if start > from {
        let line = buf.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
        buf.drain(..line);
    }
    Ok(Text {
        text: String::from_utf8_lossy(&buf).into_owned(),
        end_offset: len,
    })
}

/// Entries matching `query` (case-insensitive) and a level group, newest first,
/// scanning backwards from `before` until `limit` matches or `SEARCH_BYTES`.
pub fn search(
    path: &Path,
    query: &str,
    level: Option<&str>,
    before: Option<u64>,
    limit: usize,
) -> Result<Page> {
    let len = fs::metadata(path)?.len();
    let (found, more) = entries(path, query, level, before, limit)?;
    Ok(Page {
        entries: found.into_iter().map(|(_, e)| e).collect(),
        start_offset: more.unwrap_or(0),
        end_offset: len,
        truncated: more.is_some(),
    })
}

/// An entry and the offset it starts at.
pub type Placed = (u64, Entry);

/// `search`'s matches, each with the offset it starts at, and where to go on from:
/// the oldest match's start when `limit` cut the scan, `None` at the file's start.
/// ponytail: invalid UTF-8 before an entry shifts its offset by the replacement's extra bytes.
pub fn entries(
    path: &Path,
    query: &str,
    level: Option<&str>,
    before: Option<u64>,
    limit: usize,
) -> Result<(Vec<Placed>, Option<u64>)> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let q = query.trim().to_lowercase();
    let level = level.filter(|l| !l.is_empty() && *l != "all");
    let mut end = before.unwrap_or(len).min(len);
    let stop = end.saturating_sub(SEARCH_BYTES);
    let limit = limit.max(1);
    let mut found = Vec::new();
    while end > 0 && end > stop {
        let (start, text) = window(&mut f, end, SEARCH_CHUNK, first_header)?;
        let base = text.as_ptr() as usize;
        let hits = split(&text)
            .into_iter()
            .rev()
            .filter(|raw| level.is_none_or(|l| group(&level_of(raw)) == l))
            .filter(|raw| q.is_empty() || raw.to_lowercase().contains(&q));
        for raw in hits {
            if found.len() == limit {
                let at = found.last().map_or(end, |(at, _)| *at);
                return Ok((found, Some(at)));
            }
            found.push((start + (raw.as_ptr() as usize - base) as u64, entry(raw)));
        }
        if start >= end {
            break;
        }
        end = start;
    }
    Ok((found, (end > 0).then_some(end)))
}

/// Bytes `[start, end)` where `start` is the beginning of an entry (or of the
/// file) as `starts` finds it in a buffer, widened up to `MAX_WINDOW` to find one.
pub(crate) fn window(
    f: &mut File,
    end: u64,
    size: u64,
    starts: fn(&[u8]) -> Option<usize>,
) -> Result<(u64, String)> {
    let mut size = size.max(1);
    loop {
        let start = end.saturating_sub(size);
        let mut buf = vec![0; (end - start) as usize];
        f.seek(SeekFrom::Start(start))?;
        f.read_exact(&mut buf)?;
        if start == 0 {
            return Ok((0, String::from_utf8_lossy(&buf).into_owned()));
        }
        let aligned = starts(&buf).or_else(|| {
            (size * 2 > MAX_WINDOW).then(|| {
                buf.iter()
                    .position(|&b| b == b'\n')
                    .map_or(buf.len(), |i| i + 1)
            })
        });
        if let Some(i) = aligned {
            return Ok((
                start + i as u64,
                String::from_utf8_lossy(&buf[i..]).into_owned(),
            ));
        }
        size *= 2;
    }
}

/// Offset of the first line in `buf` (not counting a possibly cut first line) that starts an entry.
fn first_header(buf: &[u8]) -> Option<usize> {
    let mut i = 0;
    while let Some(n) = buf[i..].iter().position(|&b| b == b'\n') {
        i += n + 1;
        let line_end = buf[i..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(buf.len(), |n| i + n);
        if header(&String::from_utf8_lossy(&buf[i..line_end.min(i + 200)])).is_some() {
            return Some(i);
        }
    }
    None
}

struct Header<'a> {
    time: String,
    env: Option<&'a str>,
    level: &'a str,
    rest: &'a str,
}

/// `[2026-05-30 15:12:42] local.DEBUG: message`, or PHP-FPM's `[30-May-2026 15:12:42] NOTICE: message`.
fn header(line: &str) -> Option<Header<'_>> {
    tagged(line).or_else(|| wordpress(line))
}

/// WordPress's debug.log stamps every line `[07-Dec-2026 10:00:00 UTC]`, whatever follows
/// (a database error, a plugin's own error_log): each starts an entry, its level guessed.
fn wordpress(line: &str) -> Option<Header<'_>> {
    let inner_end = line.strip_prefix('[')?.find(']')? + 1;
    let inner = line[1..inner_end].strip_suffix(" UTC")?;
    let time = fpm_time(inner)?;
    let rest = line[inner_end + 1..].strip_prefix(' ')?;
    // Xdebug's stack, a stamped line per frame, stays with the error above it.
    let frame = rest.strip_prefix("PHP ").is_some_and(|r| {
        let n = r.trim_start();
        n.starts_with("Stack trace:")
            || (n.len() < r.len()
                && n.split_once(". ")
                    .is_some_and(|(d, _)| d.bytes().all(|b| b.is_ascii_digit()) && !d.is_empty()))
    });
    if frame {
        return None;
    }
    let level = guess_level(rest).to_ascii_uppercase();
    // The level is a word out of `guess_level`: static, so the header can borrow it.
    let level = ["ERROR", "WARNING", "DEBUG", "INFO"]
        .into_iter()
        .find(|l| *l == level)?;
    Some(Header {
        time: format!("{time} UTC"),
        env: None,
        level,
        rest,
    })
}

fn tagged(line: &str) -> Option<Header<'_>> {
    let inner_end = line.strip_prefix('[')?.find(']')? + 1;
    let inner = &line[1..inner_end];
    if inner.len() > 40 || !inner.starts_with(|c: char| c.is_ascii_digit()) || !inner.contains(':')
    {
        return None;
    }
    let after = line[inner_end + 1..].strip_prefix(' ')?;
    let colon = after
        .find(": ")
        .or_else(|| after.ends_with(':').then(|| after.len() - 1))?;
    let tag = &after[..colon];
    // PHP's own error log, as WordPress's debug.log has it: `PHP Fatal error:  message`.
    if let Some(php) = tag.strip_prefix("PHP ") {
        let level = match php {
            "Fatal error" | "Parse error" | "Recoverable fatal error" => "FATAL",
            "Warning" => "WARNING",
            "Notice" => "NOTICE",
            "Deprecated" => "DEPRECATED",
            _ => return None,
        };
        return Some(Header {
            time: fpm_time(inner).unwrap_or_else(|| inner.to_string()),
            env: None,
            level,
            rest: after.get(colon + 2..).unwrap_or(""),
        });
    }
    if tag.len() > 60 || tag.contains(' ') {
        return None;
    }
    let (env, level) = match tag.rsplit_once('.') {
        Some((e, l)) => (Some(e), l),
        None => (None, tag),
    };
    if level.is_empty() || !level.chars().all(|c| c.is_ascii_uppercase()) {
        return None;
    }
    Some(Header {
        time: fpm_time(inner).unwrap_or_else(|| inner.to_string()),
        env,
        level,
        rest: after.get(colon + 2..).unwrap_or(""),
    })
}

/// `30-May-2026 15:12:42` as `2026-05-30 15:12:42`.
fn fpm_time(s: &str) -> Option<String> {
    let (date, time) = s.split_once(' ')?;
    let mut p = date.split('-');
    let (d, m, y) = (p.next()?, p.next()?, p.next()?);
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let m = months.iter().position(|x| *x == m)? + 1;
    Some(format!("{y}-{m:02}-{d:0>2} {time}"))
}

/// Raw entries in file order: a header line with what follows it, or single
/// lines when the text has no headers at all.
pub fn split(text: &str) -> Vec<&str> {
    let monolog = text.lines().any(|l| header(l).is_some());
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    // A rustc diagnostic in plain output: its start, until a line that isn't part of it.
    // A panic, or anyhow's `Error:`, goes on the same way, with its backtrace.
    let mut diag: Option<usize> = None;
    let mut panic_msg = false;
    let mut panic_head = false;
    // Only where anyhow printed one (Node's `Error:` has no such block).
    let anyhow = text.contains("Stack backtrace:\n") || text.contains("Caused by:\n");
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        let here = pos;
        pos += line.len();
        if !monolog {
            let plain = strip_ansi(line);
            if let Some(d) = diag {
                // A panic's message is the line after it, whatever it says; more of it
                // (`assert_eq!`'s `  left:` and ` right:`) is indented, until a blank line,
                // its `stack backtrace:` or its `note:`. Elsewhere indented lines (cargo's
                // `Finished`, tracing's pretty format) are no part of it.
                let first = std::mem::take(&mut panic_msg);
                let bt = backtrace_line(&plain);
                let head = panic_head && plain.starts_with([' ', '\t']);
                if bt || plain.trim().is_empty() || plain.starts_with("note:") {
                    panic_head = false;
                }
                if first || rustc_continues(&plain) || bt || head {
                    continue;
                }
                out.push(text[d..here].trim_end_matches(['\r', '\n']));
                diag = None;
            }
            if rustc_starts(&plain)
                || panic_starts(&plain)
                || (anyhow && plain.starts_with("Error: "))
            {
                diag = Some(here);
                panic_msg = panic_starts(&plain);
                panic_head = panic_msg;
                continue;
            }
        }
        if monolog && header(line).is_none() {
            if start.is_none() && !line.trim().is_empty() {
                out.push(line);
            }
            continue;
        }
        if let Some(s) = start.take() {
            out.push(&text[s..here]);
        }
        if monolog {
            start = Some(here);
        } else if !strip_ansi(line).trim().is_empty() {
            out.push(line);
        }
    }
    if let Some(s) = start {
        out.push(&text[s..]);
    }
    if let Some(d) = diag {
        out.push(&text[d..]);
    }
    out
}

/// First line of a rustc or cargo diagnostic: `error[E0425]: ...`, `warning: ...`.
fn rustc_starts(plain: &str) -> bool {
    ["error[", "error:", "warning[", "warning:"]
        .iter()
        .any(|p| plain.starts_with(p))
}

/// `thread 'main' panicked at src/main.rs:5:9:`, a Rust panic.
fn panic_starts(plain: &str) -> bool {
    plain.starts_with("thread '") && plain.contains(" panicked at ")
}

/// A line of the backtrace under a panic or an anyhow error: `stack backtrace:`, a frame
/// (`   3: core::option::unwrap_failed`), its `at /rustc/…:80:14`, rust's `note:` hints
/// about it, and anyhow's `Caused by:`.
pub(crate) fn backtrace_line(plain: &str) -> bool {
    let t = plain.trim_start();
    let indented = t.len() < plain.len();
    let digits = t.trim_start_matches(|c: char| c.is_ascii_digit());
    t.eq_ignore_ascii_case("stack backtrace:")
        || t == "Caused by:"
        || t.starts_with("note: Some details are omitted")
        || t.starts_with("note: run with `RUST_BACKTRACE")
        || (indented
            && (t.starts_with("at ") || (digits.len() < t.len() && digits.starts_with(": "))))
}

/// A line that belongs to the diagnostic above it: ` --> file:l:c`, the source
/// snippet (`  |`, `3 |  code`, `  = help: ...`) or a blank line.
fn rustc_continues(plain: &str) -> bool {
    let t = plain.trim_start();
    let rest = t.trim_start_matches(|c: char| c.is_ascii_digit());
    t.is_empty()
        || t.starts_with("--> ")
        || t.starts_with(['|', '='])
        || (rest.len() < t.len() && rest.trim_start().starts_with('|'))
}

/// `./main.go:4:2: undefined: y`, a Go compiler error.
pub(crate) fn go_error(plain: &str) -> bool {
    let Some((file, rest)) = plain.split_once(".go:") else {
        return false;
    };
    let mut n = rest.splitn(3, ':');
    let num =
        |s: Option<&str>| s.is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
    !file.contains(char::is_whitespace)
        && num(n.next())
        && num(n.next())
        && n.next().is_some_and(|r| r.starts_with(' '))
}

/// Lowercase level of a raw entry, guessed from keywords when it has no header.
fn level_of(raw: &str) -> String {
    let first = raw.lines().next().unwrap_or("");
    if let Some(h) = header(first) {
        return h.level.to_ascii_lowercase();
    }
    let plain = strip_ansi(first);
    if go_error(&plain) {
        return "error".into();
    }
    if plain.starts_with("For more information about this error") {
        return "info".into();
    }
    guess_level(first).into()
}

/// The level a line's keywords suggest: error, warning, debug, else info.
fn guess_level(first: &str) -> &'static str {
    let l = strip_ansi(first).to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| l.contains(w));
    if has(&[
        "error",
        "fatal",
        "panic",
        "exception",
        "failed",
        "err!",
        "\u{2a2f}",
    ]) {
        "error"
    } else if has(&["warn", "\u{26a0}"]) {
        "warning"
    } else if has(&["debug"]) {
        "debug"
    } else {
        "info"
    }
}

/// The filter a level falls under: error, warning, info or debug.
pub fn group(level: &str) -> &'static str {
    match level {
        "emergency" | "alert" | "critical" | "error" | "fatal" => "error",
        "warning" | "warn" => "warning",
        "debug" => "debug",
        _ => "info",
    }
}

pub fn entry(raw: &str) -> Entry {
    let raw = raw.trim_end();
    let Some(h) = header(raw.lines().next().unwrap_or("")) else {
        // Per line: strip_ansi keeps only the last `\r` part of what it is given.
        let line = raw.lines().map(strip_ansi).collect::<Vec<_>>().join("\n");
        let (time, message) = iso_time(&line);
        return Entry {
            time,
            level: level_of(raw),
            message,
            ..Entry::default()
        };
    };
    let more = raw.find('\n').map_or("", |i| &raw[i..]);
    let mut text = format!("{}{more}", h.rest);
    // Monolog appends the extra data last, usually empty.
    if let Some(t) = text.strip_suffix(" []") {
        text = t.trim_end().to_string();
    }
    let mut e = Entry {
        time: Some(h.time),
        env: h.env.map(str::to_string),
        level: h.level.to_ascii_lowercase(),
        ..Entry::default()
    };
    if let Some((msg, mut ctx)) = context(&text) {
        if let Some(ex) = ctx.get("exception").and_then(|v| v.as_str())
            && let Some((head, trace)) = ex.split_once("[stacktrace]")
        {
            e.trace = trace
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect();
            ctx["exception"] = head.trim().into();
        }
        e.context = Some(ctx.to_string());
        text = msg.to_string();
    }
    let mut lines = Vec::new();
    for line in text.lines() {
        let t = line.trim_start();
        let frame = t.starts_with('#') && t[1..].starts_with(|c: char| c.is_ascii_digit());
        if frame || t == "[stacktrace]" || t == "Stack trace:" {
            if t.starts_with('#') {
                e.trace.push(t.to_string());
            }
        } else {
            lines.push(line);
        }
    }
    e.message = lines.join("\n").trim().to_string();
    e
}

/// Split `message {"json":"context"}` at the earliest ` {` whose rest is valid JSON.
fn context(text: &str) -> Option<(&str, serde_json::Value)> {
    if !text.ends_with('}') {
        return None;
    }
    for (i, _) in text.match_indices(" {").take(50) {
        let json = &text[i + 1..];
        // Laravel writes stack traces with real newlines inside the JSON string.
        let parsed = serde_json::from_str::<serde_json::Value>(json)
            .or_else(|_| serde_json::from_str(&json.replace('\n', "\\n")));
        if let Ok(v @ serde_json::Value::Object(_)) = parsed {
            return Some((&text[..i], v));
        }
    }
    None
}

/// A leading ISO timestamp (`2026-05-30T15:12:42.123Z` or with a space), split off.
fn iso_time(line: &str) -> (Option<String>, String) {
    let s = line.trim_start_matches('[');
    let b = s.as_bytes();
    let shape = b.len() >= 19
        && b[4] == b'-'
        && b[7] == b'-'
        && (b[10] == b'T' || b[10] == b' ')
        && b[13] == b':'
        && b[16] == b':'
        // Digits where they go, so byte 19 starts a char (`15:40:… waiting` isn't a time).
        && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
            .iter()
            .all(|&i| b[i].is_ascii_digit());
    if !shape {
        return (None, line.trim_end().to_string());
    }
    let end = s[19..].find([' ', ']']).map_or(s.len(), |i| i + 19);
    let rest = s[end..].trim_start_matches(']').trim();
    (Some(s[..end].to_string()), rest.to_string())
}

/// Drop terminal colour and cursor codes; keep what follows the last carriage return.
pub fn strip_ansi(s: &str) -> String {
    let s = s.trim_end_matches(['\n', '\r']);
    let s = s.rsplit('\r').find(|p| !p.is_empty()).unwrap_or("");
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The command that opens `file` at `line` in `editor` (an app name from Settings):
/// the editor's own CLI where it takes a line, `open -a` otherwise. On Linux the
/// program is the one Settings found for the name (`zeditor`, a Flatpak id), and an
/// editor that takes no line gets the file alone.
pub fn editor_command(editor: &str, file: &Path, line: u32) -> (String, Vec<String>) {
    let user = crate::user_home().join("Applications");
    let dirs = [
        Path::new("/Applications"),
        user.as_path(),
        Path::new("/Applications/Utilities"),
    ];
    editor_command_in(editor, file, line, &dirs)
}

/// `editor_command` with the folders the macOS apps are looked for in.
fn editor_command_in(
    editor: &str,
    file: &Path,
    line: u32,
    dirs: &[&Path],
) -> (String, Vec<String>) {
    let f = file.display().to_string();
    let at = format!("{f}:{line}");
    if cfg!(target_os = "macos")
        && let Some(c) = bundle_command(editor, file, line, dirs)
    {
        return c;
    }
    let (cli, args) = match editor {
        "Zed" => ("zed", vec![at]),
        "Visual Studio Code" => ("code", vec!["-g".into(), at]),
        "PhpStorm" => ("phpstorm", vec!["--line".into(), line.to_string(), f]),
        _ if cfg!(target_os = "macos") => {
            return ("open".into(), vec!["-a".into(), editor.into(), f]);
        }
        "VSCodium" | "Cursor" | "Windsurf" => ("", vec!["-g".into(), at]),
        "Sublime Text" => ("", vec![at]),
        "WebStorm" | "IntelliJ IDEA" | "RustRover" | "GoLand" => {
            ("", vec!["--line".into(), line.to_string(), f])
        }
        "Kate" => ("", vec!["-l".into(), line.to_string(), f]),
        "Text Editor" => ("", vec![format!("+{line}"), f]),
        _ => ("", vec![f]),
    };
    #[cfg(not(target_os = "macos"))]
    if let Some(p) = crate::platform::desktop_program(editor) {
        return (p.display().to_string(), args);
    }
    let cli = if cli.is_empty() { editor } else { cli };
    (cli.into(), args)
}

/// macOS: the editor's own CLI inside its app (it needs no shell command installed), or
/// for JetBrains IDEs their launcher form, with the line. `dirs` are the app folders.
fn bundle_command(
    editor: &str,
    file: &Path,
    line: u32,
    dirs: &[&Path],
) -> Option<(String, Vec<String>)> {
    let f = file.display().to_string();
    let at = format!("{f}:{line}");
    let app = dirs
        .iter()
        .map(|d| d.join(format!("{editor}.app")))
        .find(|a| a.exists())?;
    let (cli, args) = match editor {
        "Visual Studio Code" => (
            &["Contents/Resources/app/bin/code"][..],
            vec!["-g".into(), at],
        ),
        // Cursor's own "Install 'cursor' command" links to bin/code.
        "Cursor" => (
            &[
                "Contents/Resources/app/bin/cursor",
                "Contents/Resources/app/bin/code",
            ][..],
            vec!["-g".into(), at],
        ),
        "Windsurf" => (
            &["Contents/Resources/app/bin/windsurf"][..],
            vec!["-g".into(), at],
        ),
        "VSCodium" => (
            &["Contents/Resources/app/bin/codium"][..],
            vec!["-g".into(), at],
        ),
        "Sublime Text" => (&["Contents/SharedSupport/bin/subl"][..], vec![at]),
        "Zed" => (&["Contents/MacOS/cli"][..], vec![at]),
        "PhpStorm" | "WebStorm" | "IntelliJ IDEA" | "RustRover" | "GoLand" => {
            let mut args = vec!["-na".into(), app.display().to_string()];
            args.extend(["--args".into(), "--line".into(), line.to_string(), f]);
            return Some(("open".into(), args));
        }
        _ => return None,
    };
    let cli = cli.iter().map(|c| app.join(c)).find(|c| c.exists())?;
    Some((cli.display().to_string(), args))
}

/* ---------- Retention: logs don't grow without end ---------- */

const MB: u64 = 1024 * 1024;
const DAY: u64 = 86400;

/// A plain file over `over` bytes keeps its last `keep`, from the start of a line. In
/// place, so a process appending to it keeps writing at its end. A symlink is left alone.
pub fn trim(path: &Path, over: u64, keep: u64) -> Result<bool> {
    use std::io::Write;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() <= over {
        return Ok(false);
    }
    let mut f = fs::OpenOptions::new().read(true).write(true).open(path)?;
    f.seek(SeekFrom::Start(meta.len() - keep))?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    let line = buf
        .iter()
        .position(|&b| b == b'\n')
        .map_or(buf.len(), |i| i + 1);
    f.set_len(0)?;
    f.seek(SeekFrom::Start(0))?;
    f.write_all(&buf[line..])?;
    Ok(true)
}

/// Anvil's own logs (apps' and processes' output, services, Caddy, PHP-FPM): over 5 MB
/// keeps the last 1 MB.
pub fn trim_anvil_logs(home: &Path) {
    let Ok(dir) = fs::read_dir(home.join("log")) else {
        return;
    };
    for e in dir.flatten() {
        if e.file_name().to_string_lossy().ends_with(".log") {
            let _ = trim(&e.path(), 5 * MB, MB);
        }
    }
}

/// `laravel-2026-10-17.log`, Laravel's daily channel.
fn daily(name: &str) -> bool {
    name.strip_prefix("laravel-")
        .and_then(|n| n.strip_suffix(".log"))
        .is_some_and(|d| {
            d.len() == 10
                && d.bytes().enumerate().all(|(i, b)| {
                    if i == 4 || i == 7 {
                        b == b'-'
                    } else {
                        b.is_ascii_digit()
                    }
                })
        })
}

/// An app's `storage/logs/*.log`: over 10 MB keeps the last 1 MB, and daily logs last
/// written more than 14 days before `now` are deleted. Only files right in that folder;
/// a symlink, there or on the way, is never followed.
pub fn trim_app_logs(site: &Path, now: std::time::SystemTime) {
    let plain_dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    let dir = site.join("storage/logs");
    if !plain_dir(&site.join("storage")) || !plain_dir(&dir) {
        return;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // The entry's own type: a symlink is not a file here.
        if !name.ends_with(".log") || !e.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let age = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .map_or(0, |d| d.as_secs());
        if daily(&name) && age > 14 * DAY {
            let _ = fs::remove_file(e.path());
        } else {
            let _ = trim(&e.path(), 10 * MB, MB);
        }
    }
}

/// When apps' logs were last trimmed (Unix seconds), in Anvil's state.
fn trimmed_file(home: &Path) -> PathBuf {
    home.join("run").join("logs-trimmed")
}

/// What runs at Anvil's start and hourly: Anvil's logs every time, apps' logs (`sites`,
/// their folders) once a week when `apps` is on. The last apps' run is recorded.
pub fn retention(home: &Path, apps: bool, sites: &[PathBuf], now: std::time::SystemTime) {
    trim_anvil_logs(home);
    let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let last: u64 = fs::read_to_string(trimmed_file(home))
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0);
    if !apps || secs.saturating_sub(last) < 7 * DAY {
        return;
    }
    for s in sites {
        trim_app_logs(s, now);
    }
    if crate::state_dirs_in(home).is_ok() {
        let _ = fs::write(trimmed_file(home), secs.to_string());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_line_shaped_almost_like_a_time_is_plain_text() {
        let (time, text) = super::iso_time("2026-12-06 15:40:… waiting");
        assert_eq!((time, text.as_str()), (None, "2026-12-06 15:40:… waiting"));
        let (time, text) = super::iso_time("[2026-12-06T15:40:12.5Z] up");
        assert_eq!(
            (time.as_deref(), text.as_str()),
            (Some("2026-12-06T15:40:12.5Z"), "up")
        );
    }

    #[test]
    fn last_line_reads_only_the_tail() {
        let f = std::env::temp_dir().join(format!("anvil-last-{}.log", std::process::id()));
        let mut body = "x".repeat(3 * 1024 * 1024);
        body.push_str("\n\x1b[32mready\x1b[0m in 80 ms\n\n");
        std::fs::write(&f, body).unwrap();
        assert_eq!(super::last_line(&f).as_deref(), Some("ready in 80 ms"));
        std::fs::remove_file(&f).unwrap();
        assert_eq!(super::last_line(&f), None);
    }

    use super::*;
    use std::io::Write;

    #[test]
    fn trim_keeps_the_last_lines() {
        let dir = std::env::temp_dir().join(format!("anvil-trim-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.log");
        // 30 lines of 10 bytes; over 100 keeps the last 45, cut to the line: 4 lines.
        let text: String = (0..30).map(|i| format!("line {i:04}\n")).collect();
        fs::write(&f, &text).unwrap();
        assert!(!trim(&f, 1000, 45).unwrap());
        assert!(trim(&f, 100, 45).unwrap());
        assert_eq!(
            fs::read_to_string(&f).unwrap(),
            "line 0026\nline 0027\nline 0028\nline 0029\n"
        );
        // A symlink to a big file is left alone, and so is its target.
        let big = dir.join("big.txt");
        fs::write(&big, &text).unwrap();
        let link = dir.join("link.log");
        std::os::unix::fs::symlink(&big, &link).unwrap();
        assert!(!trim(&link, 100, 45).unwrap());
        assert_eq!(fs::read_to_string(&big).unwrap(), text);
        // Anvil's log folder: only *.log files.
        let home = dir.join("home");
        fs::create_dir_all(home.join("log")).unwrap();
        let big_log = vec![b'x'; (6 * MB) as usize];
        fs::write(home.join("log/caddy.log"), &big_log).unwrap();
        fs::write(home.join("log/notes.txt"), &big_log).unwrap();
        trim_anvil_logs(&home);
        // No line break in the last 1 MB: nothing of it is kept.
        assert_eq!(fs::metadata(home.join("log/caddy.log")).unwrap().len(), 0);
        assert_eq!(
            fs::metadata(home.join("log/notes.txt")).unwrap().len(),
            6 * MB
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn app_logs_trim_only_their_own_folder_weekly() {
        let root = std::env::temp_dir().join(format!("anvil-applogs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let site = root.join("shop");
        let logs = site.join("storage/logs");
        fs::create_dir_all(&logs).unwrap();
        let now = std::time::SystemTime::now();
        let ago = |days: u64| now - std::time::Duration::from_secs(days * DAY);
        let write = |name: &str, bytes: usize, days: u64| {
            let p = logs.join(name);
            let mut line = vec![b'x'; 99];
            line.push(b'\n');
            fs::write(&p, line.repeat(bytes / 100)).unwrap();
            File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(ago(days))
                .unwrap();
        };
        write("laravel.log", (11 * MB) as usize, 0);
        write("worker.log", (2 * MB) as usize, 0);
        write("laravel-2026-01-01.log", 100, 20);
        write("laravel-2026-10-10.log", 100, 7);
        write("laravel-old.log", 100, 30);
        // Outside the folder or behind a symlink: never touched.
        let outside = root.join("outside.log");
        fs::write(&outside, vec![b'y'; (11 * MB) as usize]).unwrap();
        std::os::unix::fs::symlink(&outside, logs.join("evil.log")).unwrap();
        fs::create_dir_all(logs.join("sub")).unwrap();
        fs::write(logs.join("sub/deep.log"), vec![b'z'; (11 * MB) as usize]).unwrap();

        let home = root.join("home");
        retention(&home, true, std::slice::from_ref(&site), now);
        let len = |p: PathBuf| fs::metadata(p).map(|m| m.len()).ok();
        let kept = len(logs.join("laravel.log")).unwrap();
        assert!(kept <= MB && kept > MB - 100, "{kept}");
        assert_eq!(len(logs.join("worker.log")), Some(2 * MB / 100 * 100));
        assert_eq!(len(logs.join("laravel-2026-01-01.log")), None);
        assert_eq!(len(logs.join("laravel-2026-10-10.log")), Some(100));
        assert_eq!(len(logs.join("laravel-old.log")), Some(100));
        assert_eq!(len(outside.clone()), Some(11 * MB));
        assert_eq!(len(logs.join("sub/deep.log")), Some(11 * MB));
        let last = fs::read_to_string(trimmed_file(&home)).unwrap();
        assert_eq!(
            last,
            now.duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                .to_string()
        );

        // Within the week nothing more happens; off, never.
        write("laravel.log", (11 * MB) as usize, 0);
        retention(&home, true, std::slice::from_ref(&site), now);
        assert_eq!(len(logs.join("laravel.log")), Some(11 * MB / 100 * 100));
        fs::remove_file(trimmed_file(&home)).unwrap();
        retention(&home, false, std::slice::from_ref(&site), now);
        assert_eq!(len(logs.join("laravel.log")), Some(11 * MB / 100 * 100));

        // A storage/logs that is a symlink is not followed.
        let other = root.join("other");
        fs::create_dir_all(other.join("storage")).unwrap();
        std::os::unix::fs::symlink(&logs, other.join("storage/logs")).unwrap();
        trim_app_logs(&other, now);
        assert_eq!(len(logs.join("laravel.log")), Some(11 * MB / 100 * 100));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn editor_commands_take_the_line() {
        let f = Path::new("/a/app/X.php");
        // The program is the one found here on Linux; the arguments are the same.
        assert_eq!(editor_command_in("Zed", f, 7, &[]).1, ["/a/app/X.php:7"]);
        assert_eq!(
            editor_command_in("Visual Studio Code", f, 7, &[]).1,
            ["-g", "/a/app/X.php:7"]
        );
        assert_eq!(
            editor_command_in("PhpStorm", f, 7, &[]).1,
            ["--line", "7", "/a/app/X.php"]
        );
        if cfg!(target_os = "linux") {
            assert_eq!(
                editor_command_in("Kate", f, 7, &[]).1,
                ["-l", "7", "/a/app/X.php"]
            );
            assert_eq!(
                editor_command_in("Cursor", f, 7, &[]).1,
                ["-g", "/a/app/X.php:7"]
            );
            assert_eq!(editor_command_in("Nova", f, 7, &[]).1, ["/a/app/X.php"]);
        } else {
            assert_eq!(
                editor_command_in("Nova", f, 7, &[]),
                (
                    "open".into(),
                    vec!["-a".into(), "Nova".into(), "/a/app/X.php".into()]
                )
            );
        }
    }

    #[test]
    fn installed_apps_change_the_editor_command_only_on_a_mac() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("PhpStorm.app")).unwrap();
        let f = Path::new("/a/app/X.php");
        let (bin, args) = editor_command_in("PhpStorm", f, 7, &[dir.path()]);
        if cfg!(target_os = "macos") {
            assert_eq!(bin, "open");
            assert_eq!(args[0], "-na");
        } else {
            assert_eq!(args, ["--line", "7", "/a/app/X.php"]);
        }
    }

    #[test]
    fn mac_editors_use_the_cli_inside_their_app() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let touch = |p: &str| {
            let p = root.join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "").unwrap();
        };
        touch("Cursor.app/Contents/Resources/app/bin/code");
        touch("Sublime Text.app/Contents/SharedSupport/bin/subl");
        touch("Zed.app/Contents/MacOS/cli");
        fs::create_dir_all(root.join("GoLand.app")).unwrap();
        fs::create_dir_all(root.join("Windsurf.app")).unwrap(); // its CLI is missing
        let (none, f) = (root.join("nowhere"), Path::new("/a/X.php"));
        let dirs = [none.as_path(), root];
        let cmd = |e| bundle_command(e, f, 7, &dirs);
        let app = |p: &str| root.join(p).display().to_string();
        assert_eq!(
            cmd("Cursor"),
            Some((
                app("Cursor.app/Contents/Resources/app/bin/code"),
                vec!["-g".into(), "/a/X.php:7".into()]
            ))
        );
        assert_eq!(
            cmd("Sublime Text"),
            Some((
                app("Sublime Text.app/Contents/SharedSupport/bin/subl"),
                vec!["/a/X.php:7".into()]
            ))
        );
        assert_eq!(
            cmd("Zed"),
            Some((app("Zed.app/Contents/MacOS/cli"), vec!["/a/X.php:7".into()]))
        );
        let (bin, args) = cmd("GoLand").unwrap();
        assert_eq!(bin, "open");
        assert_eq!(
            args,
            [
                "-na",
                &app("GoLand.app"),
                "--args",
                "--line",
                "7",
                "/a/X.php"
            ]
        );
        // Not installed, no CLI inside, or not known: today's behaviour.
        assert_eq!(cmd("PhpStorm"), None);
        assert_eq!(cmd("Windsurf"), None);
        assert_eq!(cmd("Nova"), None);
    }

    const LARAVEL: &str = "[2026-05-30 15:12:40] local.INFO: Started {\"user\":1} []
[2026-05-30 15:12:42] local.ERROR: Boom {\"userId\":7,\"exception\":\"[object] (RuntimeException(code: 0): Boom at /app/Foo.php:3)
[stacktrace]
#0 /app/vendor/x.php(1): a()
#1 {main}
\"}
[2026-05-30 15:12:43] testing.WARNING: The width(-1) of chart,
       please check the style {\"url\":\"http://x\"}
";

    #[test]
    fn process_log_is_named_by_id() {
        let p = crate::processes::Process {
            id: "docs-dev".into(),
            name: "docs:dev".into(),
            command: String::new(),
            source: "package.json",
            server: true,
            port: None,
            ..Default::default()
        };
        let (id, path) = process_log("shop", &p);
        assert_eq!(id, "proc:docs-dev");
        assert_eq!(path.file_name().unwrap(), "app-shop@docs-dev.log");
    }

    #[test]
    fn output_files_come_straight_from_their_ids() {
        let _env = crate::lock(&crate::ENV_LOCK);
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: every test that sets ANVIL_HOME holds ENV_LOCK.
        unsafe { std::env::set_var("ANVIL_HOME", dir.path()) };
        let site = Site {
            name: "shop".into(),
            host: String::new(),
            secure: false,
            path: dir.path().into(),
            root: dir.path().into(),
            root_custom: None,
            root_detected: ".".into(),
            php: None,
            php_pinned: false,
            ext: vec![],
            own_master: false,
            octane_ports: None,
            ini: Default::default(),
            linked: false,
            parked_in: None,
            modified: 0,
            kind: "laravel-go".into(),
            kind_detected: "laravel-go".into(),
            command: None,
            command_custom: false,
            port: None,
            autostart: false,
            runtime_version: None,
            runtime_pinned: false,
            browser: false,
            dumps: false,
            can_dump: false,
            packages_pinned: None,
            shared_deps: None,
            rebuild: false,
            worktree_of: None,
            branch: None,
            aliases: vec![],
        };
        let (_, path) = once_log("shop", "docs:dev");
        let found = |id: &str| output_file(&site, id);
        // Nothing written yet: nothing to read.
        assert_eq!(found("once:docs-dev"), None);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "x").unwrap();
        assert_eq!(found("once:docs-dev"), Some(path.clone()));
        // Only ids: no way out of the app's own files.
        for id in [
            "once:../x",
            "proc:a/b",
            "proc:",
            "storage.log",
            "once:docs:dev",
        ] {
            assert_eq!(found(id), None, "{id}");
        }
        assert_eq!(found("app"), None, "no output yet");
        unsafe { std::env::remove_var("ANVIL_HOME") };
    }

    #[test]
    fn once_log_is_named_by_id() {
        let (id, path) = once_log("shop", "docs:dev");
        assert_eq!(id, "once:docs-dev");
        assert_eq!(path.file_name().unwrap(), "app-shop#docs-dev.log");
    }

    #[test]
    fn parses_monolog() {
        let e: Vec<Entry> = split(LARAVEL).into_iter().map(entry).collect();
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].message, "Started");
        assert_eq!(e[0].context.as_deref(), Some("{\"user\":1}"));
        assert_eq!(e[1].level, "error");
        assert_eq!(e[1].env.as_deref(), Some("local"));
        assert_eq!(e[1].time.as_deref(), Some("2026-05-30 15:12:42"));
        assert_eq!(e[1].message, "Boom");
        assert_eq!(e[1].trace, ["#0 /app/vendor/x.php(1): a()", "#1 {main}"]);
        let ctx: serde_json::Value = serde_json::from_str(e[1].context.as_ref().unwrap()).unwrap();
        assert_eq!(ctx["userId"], 7);
        assert!(ctx["exception"].as_str().unwrap().ends_with("Foo.php:3)"));
        assert_eq!(e[2].level, "warning");
        assert_eq!(
            e[2].message,
            "The width(-1) of chart,\n       please check the style"
        );
        assert_eq!(group("critical"), "error");
        assert_eq!(group("notice"), "info");
    }

    #[test]
    fn plain_trace_without_json() {
        let raw = "[2026-05-30 15:12:42] production.CRITICAL: Oops\nStack trace:\n#0 /a.php(2): b()\n#1 {main}\n";
        let e = entry(split(raw)[0]);
        assert_eq!(e.message, "Oops");
        assert_eq!(e.trace.len(), 2);
    }

    #[test]
    fn fpm_and_plain_lines() {
        let e = entry("[17-Oct-2026 09:05:35] NOTICE: ready to handle connections");
        assert_eq!(e.time.as_deref(), Some("2026-10-17 09:05:35"));
        assert_eq!(e.level, "notice");
        assert_eq!(group(&e.level), "info");

        let text = "\x1b[32m\u{2713}\x1b[39m Ready in 1.2s\n\n2026-05-30T15:12:42.120Z WARN slow query\nError: listen EADDRINUSE\n debug: cache hit\n";
        let e: Vec<Entry> = split(text).into_iter().map(entry).collect();
        assert_eq!(e.len(), 4);
        assert_eq!(e[0].message, "\u{2713} Ready in 1.2s");
        assert_eq!(e[0].level, "info");
        assert_eq!(e[1].time.as_deref(), Some("2026-05-30T15:12:42.120Z"));
        assert_eq!(e[1].message, "WARN slow query");
        assert_eq!(e[1].level, "warning");
        assert_eq!(e[2].level, "error");
        assert_eq!(e[3].level, "debug");
    }

    #[test]
    fn wordpress_debug_log_is_a_source_when_it_exists() {
        let dir = tempfile::tempdir().unwrap();
        let mut site = crate::tests::site("blog", dir.path().to_str().unwrap(), None);
        site.kind = "wordpress".into();
        assert!(sources(&site).is_empty());
        fs::create_dir_all(dir.path().join("wp-content")).unwrap();
        let text = "[07-Dec-2026 10:00:00 UTC] PHP Fatal error:  Uncaught Error: Call to undefined function x() in /app/wp-content/themes/t/f.php:3\nStack trace:\n#0 {main}\n  thrown in /app/f.php on line 3\n[07-Dec-2026 10:00:01 UTC] PHP Warning:  Undefined variable $error in /app/f.php on line 9\n[07-Dec-2026 10:00:02 UTC] PHP Notice:  Undefined index in /app/f.php on line 10\n[07-Dec-2026 10:00:03 UTC] WordPress database error Table 'wp.wp_x' doesn't exist for query SELECT 1 made by require('wp-blog-header.php')\n[07-Dec-2026 10:00:04 UTC] my-plugin: cache warmed\n[07-Dec-2026 10:00:05 UTC] PHP Recoverable fatal error:  Object of class X could not be converted to string in /app/f.php on line 4\n[07-Dec-2026 10:00:06 UTC] PHP Warning:  Undefined variable $x in /app/f.php on line 9\n[07-Dec-2026 10:00:06 UTC] PHP Stack trace:\n[07-Dec-2026 10:00:06 UTC] PHP   1. {main}() /app/index.php:0\n[07-Dec-2026 10:00:06 UTC] PHP   2. require() /app/index.php:17\n[07-Dec-2026 10:00:06 UTC] PHP   3. t_render($message = 'Failed to load') /app/f.php:9\n";
        fs::write(dir.path().join("wp-content/debug.log"), text).unwrap();
        let ids: Vec<String> = sources(&site).into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["debug.log"]);
        site.kind = "laravel".into();
        assert!(sources(&site).is_empty());
        let e: Vec<Entry> = split(text).into_iter().map(entry).collect();
        let shown: Vec<_> = e
            .iter()
            .map(|e| (e.level.as_str(), e.time.as_deref()))
            .collect();
        assert_eq!(
            shown,
            [
                ("fatal", Some("2026-12-07 10:00:00 UTC")),
                ("warning", Some("2026-12-07 10:00:01 UTC")),
                ("notice", Some("2026-12-07 10:00:02 UTC")),
                ("error", Some("2026-12-07 10:00:03 UTC")),
                ("info", Some("2026-12-07 10:00:04 UTC")),
                ("fatal", Some("2026-12-07 10:00:05 UTC")),
                ("warning", Some("2026-12-07 10:00:06 UTC")),
            ]
        );
        assert_eq!(group(&e[0].level), "error");
        assert_eq!(group(&e[1].level), "warning");
        assert_eq!(group(&e[2].level), "info");
        assert_eq!(e[0].trace, ["#0 {main}"]);
    }

    #[test]
    fn a_line_of_many_stamps_does_not_overflow_the_stack() {
        let line = format!(
            "{}PHP Warning: x",
            "[07-Dec-2026 10:00:00 UTC] ".repeat(100_000)
        );
        std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || {
                assert_eq!(entry(&line).level, "warning");
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn clear_only_touches_own_sources() {
        let dir = std::env::temp_dir().join(format!("anvil-logs-site-{}", std::process::id()));
        fs::create_dir_all(dir.join("storage/logs")).unwrap();
        fs::write(
            dir.join("storage/logs/laravel.log"),
            "[2026-05-30 15:00:00] local.INFO: x\n",
        )
        .unwrap();
        fs::write(dir.join("other.log"), "keep").unwrap();
        // A link to a file outside the logs is not a log.
        std::os::unix::fs::symlink(dir.join("other.log"), dir.join("storage/logs/evil.log"))
            .unwrap();
        let site = Site {
            name: "shop".into(),
            host: String::new(),
            secure: false,
            path: dir.clone(),
            root: dir.clone(),
            root_custom: None,
            root_detected: ".".into(),
            php: None,
            php_pinned: false,
            ext: vec![],
            own_master: false,
            octane_ports: None,
            ini: Default::default(),
            linked: false,
            parked_in: None,
            modified: 0,
            kind: "laravel".into(),
            kind_detected: "laravel".into(),
            command: None,
            command_custom: false,
            port: None,
            autostart: false,
            runtime_version: None,
            runtime_pinned: false,
            browser: false,
            dumps: false,
            can_dump: false,
            packages_pinned: None,
            shared_deps: None,
            rebuild: false,
            worktree_of: None,
            branch: None,
            aliases: vec![],
        };
        let ids: Vec<String> = sources(&site).into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["laravel.log"]);
        // Install and Update from the Packages tab have their output read too.
        fs::write(dir.join("composer.json"), "{}").unwrap();
        let once: Vec<String> = once_scripts(&site).map(|s| s.id).collect();
        assert_eq!(once, ["pkg-composer-install", "pkg-composer-update"]);
        fs::remove_file(dir.join("composer.json")).unwrap();
        assert!(clear(&site, "evil.log").is_err());
        assert!(clear(&site, "../../other.log").is_err());
        assert!(clear(&site, dir.join("other.log").to_str().unwrap()).is_err());
        clear(&site, "laravel.log").unwrap();
        assert_eq!(
            fs::metadata(dir.join("storage/logs/laravel.log"))
                .unwrap()
                .len(),
            0
        );
        assert_eq!(fs::read_to_string(dir.join("other.log")).unwrap(), "keep");

        // A log folder that links out of the project is not read at all.
        let elsewhere = dir.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join("secret.log"), "keep").unwrap();
        let linked = dir.join("linked");
        fs::create_dir_all(linked.join("storage")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, linked.join("storage/logs")).unwrap();
        let other = Site {
            path: linked,
            ..site
        };
        assert!(sources(&other).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    fn temp(name: &str, body: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("anvil-logs-{}-{name}", std::process::id()));
        File::create(&p)
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
        p
    }

    #[test]
    fn search_pages_back_without_skipping_matches() {
        let body: String = (0..40)
            .map(|i| format!("[2026-05-30 15:00:00] local.ERROR: entry {i}\n"))
            .collect();
        let p = temp("search-pages", &body);
        let mut seen = Vec::new();
        let mut before = None;
        loop {
            let page = search(&p, "entry", None, before, 7).unwrap();
            seen.extend(page.entries.into_iter().map(|e| e.message));
            if !page.truncated {
                break;
            }
            before = Some(page.start_offset);
        }
        let want: Vec<String> = (0..40).rev().map(|i| format!("entry {i}")).collect();
        assert_eq!(seen, want);
        // Each entry's own start: where a page past it begins.
        let (got, more) = entries(&p, "", None, None, 2).unwrap();
        let at = |i: u32| body.find(&format!("ERROR: entry {i}\n")).unwrap() as u64 - 28;
        assert_eq!(got[0].0, at(39));
        assert_eq!(got[1].0, at(38));
        assert_eq!(got[1].1.message, "entry 38");
        assert_eq!(more, Some(at(38)));
        let (all, more) = entries(&p, "", None, Some(at(1)), 5).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(more, None);
        fs::remove_file(p).unwrap();
    }

    #[test]
    fn reads_backwards_without_cutting_entries() {
        let mut body = String::new();
        for i in 0..300 {
            body += &format!(
                "[2026-05-30 15:00:00] local.ERROR: entry {i}\n#0 /app/a.php(1): x()\n#1 {{main}}\n"
            );
        }
        let p = temp("back", &body);
        // A small window forces entries to straddle chunk boundaries.
        let mut seen = Vec::new();
        let mut before = None;
        loop {
            let page = read(&p, before, 500).unwrap();
            for e in &page.entries {
                assert_eq!(e.trace.len(), 2, "{}", e.message);
                seen.push(e.message.clone());
            }
            if !page.truncated {
                break;
            }
            before = Some(page.start_offset);
        }
        let want: Vec<String> = (0..300).rev().map(|i| format!("entry {i}")).collect();
        assert_eq!(seen, want);

        let page = search(&p, "ENTRY 29", Some("error"), None, 5).unwrap();
        let got: Vec<&str> = page.entries.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(
            got,
            [
                "entry 299",
                "entry 298",
                "entry 297",
                "entry 296",
                "entry 295"
            ]
        );
        assert!(
            search(&p, "", Some("debug"), None, 5)
                .unwrap()
                .entries
                .is_empty()
        );

        let end = read(&p, None, PAGE).unwrap().end_offset;
        fs::OpenOptions::new()
            .append(true)
            .open(&p)
            .unwrap()
            .write_all(b"[2026-05-30 15:00:01] local.INFO: new one\n")
            .unwrap();
        let t = tail(&p, end).unwrap();
        assert_eq!(t.entries.len(), 1);
        assert_eq!(t.entries[0].message, "new one");
        fs::remove_file(p).unwrap();
    }

    #[test]
    fn text_keeps_colors_and_starts_on_a_line() {
        let p = temp("text", "\x1b[32mok\x1b[39m\r\n");
        let t = tail_text(&p, 0).unwrap();
        assert_eq!(t.text, "\x1b[32mok\x1b[39m\r\n");
        assert_eq!(t.end_offset, 14);
        assert_eq!(tail_text(&p, 14).unwrap().text, "");
        // Shrunk (cleared): from the start again.
        assert_eq!(tail_text(&p, 99).unwrap().end_offset, 14);
        assert_eq!(tail_text(&p, 99).unwrap().text.len(), 14);
        // More than a page behind: the newest page, from a line's start.
        let long = format!("{}\nlast\n", "x".repeat(PAGE as usize));
        fs::write(&p, &long).unwrap();
        assert_eq!(tail_text(&p, 0).unwrap().text, "last\n");
        fs::remove_file(p).unwrap();
    }

    fn levels(text: &str) -> Vec<(String, String)> {
        split(text)
            .into_iter()
            .map(|r| {
                let e = entry(r);
                (group(&e.level).to_string(), e.message)
            })
            .collect()
    }

    #[test]
    fn a_go_compile_error_is_an_error() {
        let e = levels("# t\n./main.go:4:7: undefined: y\n\x1b[31m./a/b.go:1:2: x\x1b[0m\n");
        assert_eq!(e[0].0, "info");
        assert_eq!(e[1], ("error".into(), "./main.go:4:7: undefined: y".into()));
        assert_eq!(e[2].0, "error");
        assert_eq!(levels("see main.go:4 now\n")[0].0, "info");
    }

    #[test]
    fn a_rust_panic_is_one_error_entry_with_or_without_its_backtrace() {
        // Real output of a program that panics in a thread and then in main.
        let plain = "thread '<unnamed>' (7461880) panicked at p.rs:1:33:\ncalled `Option::unwrap()` on a `None` value\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\nthread 'main' (7461862) panicked at p.rs:2:76:\nboom 1\n";
        let traced = "\nthread '<unnamed>' (7461885) panicked at p.rs:1:33:\ncalled `Option::unwrap()` on a `None` value\nstack backtrace:\n   0: __rustc::rust_begin_unwind\n             at /rustc/b940084d/library/std/src/panicking.rs:679:5\n   1: core::panicking::panic_fmt\n             at /rustc/b940084d/library/core/src/panicking.rs:80:14\n   2: core::option::unwrap_failed\n             at /rustc/b940084d/library/core/src/option.rs:2248:5\n   3: p::f\n             at ./p.rs:1:33\nnote: Some details are omitted, run with `RUST_BACKTRACE=full` for a verbose backtrace.\n\nthread 'main' (7461882) panicked at p.rs:2:76:\nboom 1\nstack backtrace:\n   0: __rustc::rust_begin_unwind\n             at /rustc/b940084d/library/std/src/panicking.rs:679:5\nnote: Some details are omitted, run with `RUST_BACKTRACE=full` for a verbose backtrace.\nserver listening\n";
        for (text, n) in [(plain, 2), (traced, 3)] {
            let entries: Vec<_> = split(text).into_iter().map(entry).collect();
            assert_eq!(entries.len(), n, "{entries:#?}");
            assert!(entries.iter().take(2).all(|e| group(&e.level) == "error"));
            assert!(entries[0].message.contains("panicked at p.rs:1:33"));
        }
        let entries = split(traced);
        assert!(entries[0].contains("p::f") && entries[0].contains("RUST_BACKTRACE=full"));
        assert!(entries[1].starts_with("thread 'main'") && !entries[1].contains("server"));
        assert_eq!(entries[2].trim_end(), "server listening");
    }

    #[test]
    fn a_failed_assert_eq_is_one_error_entry_with_or_without_its_backtrace() {
        // Real libtest output of one failing `assert_eq!(1 + 1, 3)`.
        let head = "thread 'tests::adds' (7499214) panicked at t.rs:4:17:\nassertion `left == right` failed\n  left: 2\n right: 3\n";
        let traced = format!(
            "{head}stack backtrace:\n   0: __rustc::rust_begin_unwind\n             at /rustc/b940084d/library/std/src/panicking.rs:679:5\n   1: core::panicking::panic_fmt\n             at /rustc/b940084d/library/core/src/panicking.rs:80:14\n   2: core::panicking::assert_failed_inner\n   3: core::panicking::assert_failed::<i32, i32>\n             at /rustc/b940084d/library/core/src/panicking.rs:407:5\n   4: t::tests::adds\n             at ./t.rs:4:17\nnote: Some details are omitted, run with `RUST_BACKTRACE=full` for a verbose backtrace.\n"
        );
        let plain = format!(
            "{head}note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n"
        );
        for text in [head.to_string(), plain, traced] {
            let entries = split(&text);
            assert_eq!(entries.len(), 1, "{entries:#?}");
            assert_eq!(group(&level_of(entries[0])), "error");
        }
    }

    #[test]
    fn indented_output_after_a_warning_or_a_panic_is_not_part_of_it() {
        // Cargo's own indented lines, then tracing's pretty format: the ERROR is an entry.
        let cargo = "warning: unused variable: `z`\n --> src/main.rs:3:9\n  |\n3 |     let z = 1;\n  |         ^ help\n\n    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.2s\n     Running `target/debug/app`\n  2026-12-08T09:00:01Z  INFO app: listening\n    at src/main.rs:9\n  2026-12-08T09:00:02Z ERROR app: db down\n    at src/db.rs:4\n";
        let levels: Vec<_> = split(cargo)
            .into_iter()
            .map(|e| group(&level_of(e)))
            .collect();
        assert_eq!(
            levels.iter().filter(|l| **l == "error").count(),
            1,
            "{levels:?}"
        );
        assert_eq!(levels[0], "warning");
        // A panic, a blank line, then a pretty-format ERROR: two errors.
        let panic = "thread 'main' panicked at p.rs:2:76:\nboom 1\n\n  2026-12-08T09:00:02Z ERROR app: db down\n";
        let errors = split(panic)
            .into_iter()
            .filter(|e| group(&level_of(e)) == "error")
            .count();
        assert_eq!(errors, 2);
    }

    #[test]
    fn an_anyhow_error_folds_with_its_causes_and_backtrace() {
        let text = "Error: could not load config\n\nCaused by:\n    0: reading app.toml\n    1: No such file or directory (os error 2)\n\nStack backtrace:\n   0: anyhow::error::<impl anyhow::Error>::msg\n             at /Users/x/.cargo/registry/src/idx/anyhow-1.0.0/src/error.rs:27:14\n   1: app::main\n             at ./src/main.rs:9:5\nlistening on 127.0.0.1:8080\n";
        let entries = split(text);
        assert_eq!(entries.len(), 2, "{entries:#?}");
        assert!(entries[0].contains("app::main") && entries[0].contains("Caused by:"));
        assert_eq!(group(&level_of(entries[0])), "error");
    }

    #[test]
    fn a_rustc_diagnostic_is_one_entry_with_its_location() {
        let text = "   Compiling t v0.1.0\nerror[E0425]: cannot find value `y` in this scope\n --> src/main.rs:3:5\n  |\n3 |     let x = y;\n  |         ^ not found\n  = help: try\n\nFor more information about this error, try `rustc --explain E0425`.\nerror: could not compile `t` (bin \"t\") due to 1 previous error\n";
        let e = levels(text);
        assert_eq!(e.len(), 4);
        assert_eq!(e[1].0, "error");
        assert!(e[1].1.contains("src/main.rs:3:5") && e[1].1.contains("let x = y;"));
        assert_eq!(e[2].0, "info");
        assert_eq!(e[3].0, "error");
        assert!(e[3].1.starts_with("error: could not compile"));
    }

    #[test]
    fn a_rustc_warning_folds_at_warning_level() {
        let e = levels(
            "warning: unused variable: `z`\n --> src/main.rs:3:9\n  |\n3 |     let z = 1;\n  |         ^ help\nwarning: `t` (bin \"t\") generated 1 warning\n",
        );
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].0, "warning");
        assert!(e[0].1.contains("src/main.rs:3:9"));
        assert_eq!(e[1].0, "warning");
    }

    #[test]
    fn plain_node_output_is_unchanged() {
        let e = levels("Error: boom\n  at x (a.js:1:1)\nlistening\n");
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].0, "error");
        assert_eq!(e[2].0, "info");
    }
}
