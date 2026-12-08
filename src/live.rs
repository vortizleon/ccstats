//! What only the live status line sees, saved for the report.
//!
//! Claude Code sends the status line fields it never writes to the transcript: lines added and
//! removed, wall-clock and API time, its own cost figure, prompt-cache misses and their causes,
//! the effort level. The status line keeps the latest of these per session in
//! ~/.claude/cache/ccstats/live/<session>.json, so a report can show them after the session.

use crate::py::{self, get, get_truthy};
use crate::util::{self, dim, h, money, reset};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

pub const LIVE_VERSION: i64 = 1;

/// Top-level payload fields worth keeping. Paths and account-wide rate limits are left out.
const KEEP: &[&str] = &[
    "version",
    "session_name",
    "model",
    "effort",
    "fast_mode",
    "thinking",
    "output_style",
    "cost",
    "prompt_cache",
];

fn dir() -> PathBuf {
    PathBuf::from(util::join(&util::cache_dir(), "live"))
}

fn path_for(session: &str) -> PathBuf {
    dir().join(format!("{session}.json"))
}

pub fn read(session: &str) -> Option<Value> {
    let bytes = std::fs::read(path_for(session)).ok()?;
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(|v| v.is_object())
}

/// The snapshot to save: the kept fields, plus a count of cache-miss causes.
///
/// The payload only names the latest miss (`last_miss_cause`, `last_miss_at`). A new
/// `last_miss_at` means a new miss, so its cause is counted; otherwise the counts carry over.
#[cfg(test)]
pub fn snapshot(d: &Value, prev: Option<&Value>, now: f64) -> Value {
    snapshot_with(d, prev, now, Map::new())
}

/// The snapshot, plus fields the status line worked out (the plan, the limit window).
pub fn snapshot_with(
    d: &Value,
    prev: Option<&Value>,
    now: f64,
    extra: Map<String, Value>,
) -> Value {
    let mut snap = Map::new();
    snap.insert("v".into(), json!(LIVE_VERSION));
    snap.insert("updated".into(), json!(now));
    for k in KEEP {
        if let Some(v) = get(d, k) {
            snap.insert((*k).into(), v.clone());
        }
    }
    if let Some(repo) = get_truthy(d, "workspace").and_then(|w| get_truthy(w, "repo")) {
        snap.insert("repo".into(), repo.clone());
    }
    let mut causes = prev
        .and_then(|p| get(p, "miss_causes"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let cache = get_truthy(d, "prompt_cache");
    let miss_at = cache
        .and_then(|c| get(c, "last_miss_at"))
        .filter(|v| !v.is_null());
    let seen_at = prev
        .and_then(|p| get(p, "last_miss_at"))
        .filter(|v| !v.is_null());
    if let Some(at) = miss_at {
        if seen_at != Some(at) {
            let cause = cache
                .and_then(|c| get_truthy(c, "last_miss_cause"))
                .map_or_else(|| "unknown".to_string(), py::py_str);
            let n = causes.get(&cause).map_or(0, py::int_of);
            causes.insert(cause, json!(n + 1));
        }
        snap.insert("last_miss_at".into(), at.clone());
    }
    snap.insert("miss_causes".into(), Value::Object(causes));
    snap.extend(extra);
    Value::Object(snap)
}

/// Save the snapshot for this payload's session. Written to a temporary file and renamed, so a
/// report never reads half a file.
pub fn save(d: &Value, prev: Option<&Value>, extra: Map<String, Value>) -> std::io::Result<()> {
    let Some(session) = get_truthy(d, "session_id").map(py::py_str) else {
        return Ok(());
    };
    if session.contains('/') || session.starts_with('.') {
        return Ok(());
    }
    std::fs::create_dir_all(dir())?;
    let snap = snapshot_with(d, prev, util::now(), extra);
    let path = path_for(&session);
    let tmp = path.with_extension(format!("json.{}", std::process::id()));
    std::fs::write(
        &tmp,
        serde_json::to_vec(&snap).map_err(std::io::Error::other)?,
    )?;
    std::fs::rename(tmp, path)
}

fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(py::num)
}

fn minutes(ms: f64) -> String {
    let m = (ms / 60000.0).round() as i64;
    if m >= 60 {
        format!("{}h{:02}m", m / 60, m % 60)
    } else {
        format!("{m}m")
    }
}

/// One line for the session breakdown, or None when the status line never saw the session.
pub fn line(session: &str) -> Option<String> {
    let snap = read(session)?;
    let cost = get_truthy(&snap, "cost");
    let field = |k: &str| num(cost.and_then(|c| get(c, k)));
    let mut parts = Vec::new();
    if let (Some(add), Some(del)) = (field("total_lines_added"), field("total_lines_removed")) {
        parts.push(format!(
            "+{} −{} lines",
            py::commas(add as i64),
            py::commas(del as i64)
        ));
    }
    // Wall time includes idle hours while a session stays open, so it is shown next to the
    // model time, not as a ratio of it.
    if let Some(api) = field("total_api_duration_ms").filter(|a| *a > 0.0) {
        let mut t = format!("model time {}", minutes(api));
        if let Some(wall) = field("total_duration_ms").filter(|w| *w > 0.0) {
            t.push_str(&format!(", open {}", minutes(wall)));
        }
        parts.push(t);
    }
    if let Some(c) = field("total_cost_usd") {
        parts.push(format!("Claude Code cost {}", money(Some(c))));
    }
    let pc = get_truthy(&snap, "prompt_cache");
    if let Some(req) = num(pc.and_then(|c| get(c, "requests"))) {
        let misses = num(pc.and_then(|c| get(c, "misses"))).unwrap_or(0.0);
        let mut t = format!("cache {} requests, {} misses", req as i64, misses as i64);
        if let Some(rt) = num(pc.and_then(|c| get(c, "miss_recache_tokens"))).filter(|x| *x > 0.0) {
            t.push_str(&format!(" ({} re-cached)", h(rt)));
        }
        let causes: Vec<String> = get(&snap, "miss_causes")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .map(|(k, v)| format!("{k} ×{}", py::int_of(v)))
                    .collect()
            })
            .unwrap_or_default();
        if !causes.is_empty() {
            t.push_str(&format!(": {}", causes.join(", ")));
        }
        parts.push(t);
    }
    if let Some(e) = get_truthy(&snap, "effort").and_then(|e| get_truthy(e, "level")) {
        parts.push(format!("effort {}", py::py_str(e)));
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!("{}live{} {}", dim(), reset(), parts.join(" · ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_session_fields_and_drops_paths() {
        let d = json!({"session_id": "s", "cwd": "/home/x", "transcript_path": "/t",
            "cost": {"total_lines_added": 3}, "effort": {"level": "high"},
            "workspace": {"current_dir": "/home/x", "repo": {"owner": "o", "name": "n"}},
            "rate_limits": {"five_hour": {"used_percentage": 9}}});
        let s = snapshot(&d, None, 1.0);
        assert_eq!(s["cost"]["total_lines_added"], 3);
        assert_eq!(s["effort"]["level"], "high");
        assert_eq!(s["repo"]["name"], "n");
        for gone in [
            "cwd",
            "transcript_path",
            "workspace",
            "rate_limits",
            "session_id",
        ] {
            assert!(s.get(gone).is_none(), "{gone}");
        }
    }

    #[test]
    fn counts_each_cache_miss_once() {
        let miss = |at: i64, cause: &str| json!({"prompt_cache": {"last_miss_at": at, "last_miss_cause": cause}});
        let a = snapshot(&miss(100, "ttl_expired"), None, 1.0);
        // the same miss on the next refresh is not counted again
        let b = snapshot(&miss(100, "ttl_expired"), Some(&a), 2.0);
        let c = snapshot(&miss(200, "ttl_expired"), Some(&b), 3.0);
        let d = snapshot(&miss(300, "model_switch"), Some(&c), 4.0);
        assert_eq!(b["miss_causes"], json!({"ttl_expired": 1}));
        assert_eq!(
            d["miss_causes"],
            json!({"ttl_expired": 2, "model_switch": 1})
        );
        // no miss yet: no causes
        let e = snapshot(&json!({"prompt_cache": {"last_miss_at": null}}), None, 1.0);
        assert_eq!(e["miss_causes"], json!({}));
    }

    #[test]
    fn minutes_format() {
        assert_eq!(minutes(59_000.0), "1m");
        assert_eq!(minutes(3_437_264.0), "57m");
        assert_eq!(minutes(7_260_000.0), "2h01m");
    }
}
