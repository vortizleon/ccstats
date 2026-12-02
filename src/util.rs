//! Output, colours, table layout, counters, timestamps and paths shared by every mode.

use crate::py;
use chrono::{Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use indexmap::IndexMap;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

// ---- output ---------------------------------------------------------------------------

/// Write a line to stdout. A closed pipe (e.g. `ccstats | head`) ends the program quietly.
pub fn out(s: &str) {
    let mut stdout = std::io::stdout().lock();
    let res = stdout
        .write_all(s.as_bytes())
        .and_then(|()| stdout.write_all(b"\n"));
    if let Err(e) = res
        && e.kind() == ErrorKind::BrokenPipe
    {
        std::process::exit(0);
    }
}

pub fn flush() {
    if let Err(e) = std::io::stdout().flush()
        && e.kind() == ErrorKind::BrokenPipe
    {
        std::process::exit(0);
    }
}

// ---- colours --------------------------------------------------------------------------

static COLOR: AtomicBool = AtomicBool::new(false);

pub fn use_color(on: bool) {
    COLOR.store(on, Ordering::Relaxed);
}

/// `NO_COLOR` set to a non-empty value turns colours off.
pub fn no_color_env() -> bool {
    std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty())
}

fn code(c: &'static str) -> &'static str {
    if COLOR.load(Ordering::Relaxed) { c } else { "" }
}

pub fn bold() -> &'static str {
    code("\x1b[1m")
}
pub fn dim() -> &'static str {
    code("\x1b[2m")
}
pub fn reset() -> &'static str {
    code("\x1b[0m")
}
pub fn cyan() -> &'static str {
    code("\x1b[36m")
}
pub fn green() -> &'static str {
    code("\x1b[32m")
}
pub fn yellow() -> &'static str {
    code("\x1b[33m")
}
pub fn magenta() -> &'static str {
    code("\x1b[35m")
}

// ---- formatting -----------------------------------------------------------------------

pub fn est(n: usize) -> i64 {
    (n / 4) as i64
}

/// Human-readable count: 1.2k, 3.4M, 5.6B.
pub fn h(n: f64) -> String {
    for (unit, d) in [("B", 1e9), ("M", 1e6), ("k", 1e3)] {
        if n.abs() >= d {
            return format!("{:.1}{unit}", n / d);
        }
    }
    format!("{}", n.trunc() as i64)
}

pub fn money(x: Option<f64>) -> String {
    match x {
        None => "–".into(),
        Some(v) => format!("${}", py::commas_f2(v)),
    }
}

/// Session label: title, else first prompt, else "(no prompt)", cut to n code points.
pub fn title(t: Option<&str>, first: Option<&str>, n: usize) -> String {
    let raw = t
        .filter(|s| !s.is_empty())
        .or(first.filter(|s| !s.is_empty()))
        .unwrap_or("(no prompt)");
    let s = py::strip(&raw.replace('\n', " ")).to_string();
    if s.chars().count() > n {
        format!("{}…", py::take_chars(&s, n.saturating_sub(1)))
    } else {
        s
    }
}

pub fn clip_left(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("…{}", py::last_chars(s, n - 1))
    }
}

/// Visible width: code points without ANSI colour codes.
pub fn vis(s: &str) -> usize {
    let mut n = 0;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            // Matches \x1b\[[0-9;]*m only; anything else counts as text.
            let rest: String = chars.clone().skip(1).collect();
            let body: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == ';')
                .collect();
            if rest[body.len()..].starts_with('m') {
                for _ in 0..body.len() + 2 {
                    chars.next();
                }
                continue;
            }
        }
        n += 1;
    }
    n
}

pub fn cell(s: &str, w: usize, right: bool) -> String {
    let pad = " ".repeat(w.saturating_sub(vis(s)));
    if right {
        format!("{pad}{s}")
    } else {
        format!("{s}{pad}")
    }
}

pub fn bar(frac: f64, n: usize, colour: Option<&str>) -> String {
    let frac = if frac.is_nan() {
        0.0
    } else {
        frac.clamp(0.0, 1.0)
    };
    let k = ((frac * n as f64).round_ties_even() as usize).min(n);
    let colour = colour.unwrap_or(cyan());
    format!(
        "{colour}{}{}{}{}{}",
        "█".repeat(k),
        reset(),
        dim(),
        "░".repeat(n - k),
        reset()
    )
}

/// `f"{share:>4.0%}"`.
pub fn pct4(share: f64) -> String {
    format!("{:>4}", format!("{:.0}%", share * 100.0))
}

/// Print a table; `aligns` holds 'l' or 'r' per column. Cells may hold colour codes.
pub fn table(headers: &[&str], rows: &[Vec<String>], aligns: &str) {
    let aligns: Vec<bool> = aligns.chars().map(|a| a == 'r').collect();
    let mut widths: Vec<usize> = headers.iter().map(|x| vis(x)).collect();
    for r in rows {
        widths = widths
            .iter()
            .zip(r)
            .map(|(w, c)| (*w).max(vis(c)))
            .collect();
    }
    let line = |cells: Vec<String>| cells.join("  ");
    let head: Vec<String> = headers
        .iter()
        .zip(&widths)
        .zip(&aligns)
        .map(|((x, w), a)| cell(x, *w, *a))
        .collect();
    out(&format!("{}{}{}", dim(), line(head), reset()));
    let total: usize = widths.iter().sum::<usize>() + 2 * widths.len().saturating_sub(1);
    out(&format!("{}{}{}", dim(), "─".repeat(total), reset()));
    for r in rows {
        let cells: Vec<String> = r
            .iter()
            .zip(&widths)
            .zip(&aligns)
            .map(|((x, w), a)| cell(x, *w, *a))
            .collect();
        out(&line(cells));
    }
}

// ---- counters -------------------------------------------------------------------------

/// `collections.Counter` with insertion order, as `most_common` depends on it for ties.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Counter(pub IndexMap<String, i64>);

impl Counter {
    pub fn add(&mut self, key: &str, n: i64) {
        *self.0.entry(key.to_string()).or_insert(0) += n;
    }

    pub fn get(&self, key: &str) -> i64 {
        self.0.get(key).copied().unwrap_or(0)
    }

    pub fn total(&self) -> i64 {
        self.0.values().sum()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Largest counts first; ties keep insertion order. n <= 0 gives nothing.
    pub fn most_common(&self, n: i64) -> Vec<(String, i64)> {
        if n <= 0 {
            return Vec::new();
        }
        let mut items: Vec<(String, i64)> = self.0.iter().map(|(k, v)| (k.clone(), *v)).collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.1));
        items.truncate(n as usize);
        items
    }

    /// First key with the largest count (Python `max(..., key=...)`).
    pub fn top(&self) -> Option<(String, i64)> {
        let mut best: Option<(&String, i64)> = None;
        for (k, v) in &self.0 {
            if best.is_none_or(|(_, b)| *v > b) {
                best = Some((k, *v));
            }
        }
        best.map(|(k, v)| (k.clone(), v))
    }
}

// ---- time -----------------------------------------------------------------------------

pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn mtime(p: &Path) -> Option<f64> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    let d = m.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(d.as_secs_f64())
}

pub fn mtime_ns(p: &Path) -> Option<i128> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    let d = m.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(d.as_nanos() as i128)
}

/// `datetime.fromisoformat(s.replace("Z", "+00:00")).timestamp()`, or None.
pub fn ts(v: Option<&serde_json::Value>) -> Option<f64> {
    match v {
        Some(serde_json::Value::String(s)) if !s.is_empty() => parse_iso(&s.replace('Z', "+00:00")),
        _ => None,
    }
}

fn digits(s: &str, n: usize) -> Option<u32> {
    if s.len() == n && s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse().ok()
    } else {
        None
    }
}

/// The subset of ISO 8601 that Python's `fromisoformat` accepts and transcripts use.
pub fn parse_iso(s: &str) -> Option<f64> {
    let extended = s.as_bytes().get(4) == Some(&b'-');
    let n = if extended { 10 } else { 8 };
    if s.len() < n || !s.is_char_boundary(n) {
        return None;
    }
    let (date_part, rest) = s.split_at(n);
    if !date_part.is_ascii() {
        return None;
    }
    let date = if date_part.len() == 10 {
        let b = date_part.as_bytes();
        if b[7] != b'-' {
            return None;
        }
        NaiveDate::from_ymd_opt(
            digits(&date_part[0..4], 4)? as i32,
            digits(&date_part[5..7], 2)?,
            digits(&date_part[8..10], 2)?,
        )?
    } else {
        NaiveDate::from_ymd_opt(
            digits(&date_part[0..4], 4)? as i32,
            digits(&date_part[4..6], 2)?,
            digits(&date_part[6..8], 2)?,
        )?
    };
    let mut time = NaiveTime::MIN;
    let mut micros = 0u32;
    let mut offset: Option<i64> = None;
    if !rest.is_empty() {
        // Any single separator character, then the time.
        let mut chars = rest.chars();
        chars.next()?;
        let t = chars.as_str();
        if !t.is_ascii() {
            return None;
        }
        let tz_at = t.find(['+', '-']);
        let (clock, tz) = match tz_at {
            Some(i) => (&t[..i], Some(&t[i..])),
            None => (t, None),
        };
        let (hms, frac) = match clock.find(['.', ',']) {
            Some(i) => (&clock[..i], Some(&clock[i + 1..])),
            None => (clock, None),
        };
        let parts: Vec<u32> = if hms.contains(':') {
            hms.split(':')
                .map(|p| digits(p, 2))
                .collect::<Option<_>>()?
        } else {
            if hms.len() % 2 != 0 || hms.is_empty() || hms.len() > 6 {
                return None;
            }
            (0..hms.len() / 2)
                .map(|i| digits(&hms[i * 2..i * 2 + 2], 2))
                .collect::<Option<_>>()?
        };
        if parts.is_empty() || parts.len() > 3 {
            return None;
        }
        if let Some(f) = frac {
            if parts.len() != 3 || f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let f6: String = f.chars().chain(std::iter::repeat('0')).take(6).collect();
            micros = f6.parse().ok()?;
        }
        time = NaiveTime::from_hms_opt(
            parts[0],
            *parts.get(1).unwrap_or(&0),
            *parts.get(2).unwrap_or(&0),
        )?;
        if let Some(tz) = tz {
            let sign = if tz.starts_with('-') { -1 } else { 1 };
            let body = &tz[1..];
            // Python allows fractional seconds in an offset; they never occur in transcripts.
            let body = body.split_once('.').map_or(body, |(a, _)| a);
            let nums: Vec<u32> = if body.contains(':') {
                body.split(':')
                    .map(|p| digits(p, 2))
                    .collect::<Option<_>>()?
            } else {
                if body.len() % 2 != 0 || body.is_empty() || body.len() > 6 {
                    return None;
                }
                (0..body.len() / 2)
                    .map(|i| digits(&body[i * 2..i * 2 + 2], 2))
                    .collect::<Option<_>>()?
            };
            if nums.is_empty()
                || nums.len() > 3
                || nums[0] > 23
                || nums.get(1).is_some_and(|m| *m > 59)
            {
                return None;
            }
            let secs = i64::from(nums[0]) * 3600
                + i64::from(*nums.get(1).unwrap_or(&0)) * 60
                + i64::from(*nums.get(2).unwrap_or(&0));
            offset = Some(sign * secs);
        }
    }
    let naive = NaiveDateTime::new(date, time);
    let base = match offset {
        Some(off) => naive.and_utc().timestamp() - off,
        None => Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|d| d.timestamp())
            .unwrap_or_else(|| naive.and_utc().timestamp()),
    };
    Some(((base as i128) * 1_000_000 + i128::from(micros)) as f64 / 1e6)
}

// ---- paths ----------------------------------------------------------------------------

/// `os.path.expanduser("~")`.
pub fn home() -> String {
    let h = match std::env::var("HOME") {
        Ok(h) => h,
        Err(_) => return "/".into(),
    };
    let t = h.trim_end_matches('/');
    if t.is_empty() {
        "/".into()
    } else {
        t.to_string()
    }
}

/// `os.path.expanduser` for "~" and "~/...".
pub fn expanduser(p: &str) -> String {
    if p == "~" {
        home()
    } else if let Some(rest) = p.strip_prefix("~/") {
        let h = home();
        if h == "/" {
            format!("/{rest}")
        } else {
            format!("{h}/{rest}")
        }
    } else {
        p.to_string()
    }
}

pub fn join(a: &str, b: &str) -> String {
    if a.ends_with('/') {
        format!("{a}{b}")
    } else {
        format!("{a}/{b}")
    }
}

pub fn cache_dir() -> String {
    join(&join(&join(&home(), ".claude"), "cache"), "ccstats")
}

/// Entries of a directory in `readdir` order (the order Python's glob returns).
pub fn list_dir(dir: &Path) -> Vec<(String, PathBuf)> {
    match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(Result::ok)
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// `glob.glob(dir + "/*" + suffix)`: hidden names are skipped.
pub fn glob_suffix(dir: &str, suffix: &str) -> Vec<String> {
    list_dir(Path::new(dir))
        .into_iter()
        .filter(|(n, _)| !n.starts_with('.') && n.ends_with(suffix))
        .map(|(n, _)| join(dir, &n))
        .collect()
}

/// `glob.glob(root + "/*/*" + suffix)`.
pub fn glob_two_level(root: &str, suffix: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (name, path) in list_dir(Path::new(root)) {
        if name.starts_with('.') || !path.is_dir() {
            continue;
        }
        found.extend(glob_suffix(&join(root, &name), suffix));
    }
    found
}

/// `Path(root).rglob(pattern)` in the order Python 3.13+ yields it. `matches` tests the name.
pub fn rglob(root: &Path, matches: &dyn Fn(&str) -> bool) -> Vec<PathBuf> {
    let files_in = |dir: &Path| -> Vec<PathBuf> {
        list_dir(dir)
            .into_iter()
            .filter(|(n, _)| matches(n))
            .map(|(_, p)| p)
            .collect()
    };
    let mut found = files_in(root);
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for (_, path) in list_dir(&dir) {
            let is_dir = std::fs::symlink_metadata(&path)
                .map(|m| m.is_dir())
                .unwrap_or(false);
            if is_dir {
                found.extend(files_in(&path));
                stack.push(path);
            }
        }
    }
    found
}

/// Read a file as text, replacing invalid UTF-8 like `errors="replace"`.
pub fn read_lossy(p: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(p)?;
    Ok(match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    })
}

/// Lines like Python's `for line in fh` in text mode (universal newlines: \n, \r\n, \r).
pub fn text_lines(s: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\n' => {
                lines.push(&s[start..i]);
                start = i + 1;
            }
            b'\r' => {
                lines.push(&s[start..i]);
                if b.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < b.len() {
        lines.push(&s[start..]);
    }
    lines
}

/// Directory holding the running binary, symlinks resolved (where the price file lives).
pub fn exe_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let real = std::fs::canonicalize(&exe).unwrap_or(exe);
    real.parent().map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_timestamps() {
        assert_eq!(
            parse_iso("2026-01-01T10:00:00.123456789+00:00"),
            Some(1767261600.123456)
        );
        assert_eq!(parse_iso("2026-01-01T10:00:00.1+00:00"), Some(1767261600.1));
        assert_eq!(parse_iso("2026-01-01 10:00:00+00:00"), Some(1767261600.0));
        assert_eq!(parse_iso("2026-01-01T10:00+00:00"), Some(1767261600.0));
        assert_eq!(parse_iso("20260101T100000+00:00"), Some(1767261600.0));
        assert_eq!(parse_iso("2026-01-01T10:00:00+0530"), Some(1767241800.0));
        assert_eq!(parse_iso("2026-01-01T10:00:00,5+00:00"), Some(1767261600.5));
        assert_eq!(parse_iso("2026-01-01T10+00:00"), Some(1767261600.0));
        assert_eq!(parse_iso("not a date"), None);
        assert_eq!(parse_iso("2026-13-01T10:00:00+00:00"), None);
    }

    #[test]
    fn human_counts() {
        assert_eq!(h(999.0), "999");
        assert_eq!(h(1250.0), "1.2k");
        assert_eq!(h(1_500_000.0), "1.5M");
        assert_eq!(h(2e9), "2.0B");
        assert_eq!(money(Some(1234.5)), "$1,234.50");
        assert_eq!(money(None), "–");
        assert_eq!(pct4(0.5), " 50%");
        assert_eq!(pct4(0.005), "  0%");
    }

    #[test]
    fn counter_order() {
        let mut c = Counter::default();
        c.add("a", 1);
        c.add("b", 2);
        c.add("c", 2);
        assert_eq!(c.most_common(2), vec![("b".into(), 2), ("c".into(), 2)]);
        assert_eq!(c.top(), Some(("b".into(), 2)));
        assert!(c.most_common(0).is_empty());
    }

    #[test]
    fn visible_width() {
        assert_eq!(vis("\x1b[2mabc\x1b[0m"), 3);
        assert_eq!(vis("█░"), 2);
    }

    #[test]
    fn titles() {
        assert_eq!(title(None, Some(""), 12), "(no prompt)");
        assert_eq!(title(Some("abcdefghijk"), None, 5), "abcd…");
        assert_eq!(clip_left("abcdef", 4), "…def");
    }
}
