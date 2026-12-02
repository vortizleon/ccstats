//! pi sessions: JSONL files under <agent dir>/sessions, one file per session.

use crate::claude::{self, Load, Stats, Usage, apply_loads, rsize, sig};
use crate::cli::ReportArgs;
use crate::py::{self, get, get_truthy, truthy};
use crate::util::{self, est, out};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const PI_FOOTER_NAME: &str = "ccstats-footer.ts";

pub fn pi_agent_dir() -> PathBuf {
    let dir = std::env::var("PI_CODING_AGENT_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "~/.pi/agent".into());
    PathBuf::from(util::expanduser(&dir))
}

fn pi_tool_key(name: &str, args: &Value) -> String {
    if name == "bash" {
        let cmd = get(args, "command").and_then(Value::as_str).unwrap_or("");
        return format!("Bash: {}", sig(cmd));
    }
    name.to_string()
}

fn add_usage(s: &mut Stats, key: String, u: &Value, model: Option<&Value>) {
    s.usage.insert(
        key,
        Usage {
            inp: py::get_int(u, "input"),
            cw: py::get_int(u, "cacheWrite"),
            cr: py::get_int(u, "cacheRead"),
            out: py::get_int(u, "output"),
            model: model
                .filter(|m| truthy(m))
                .map(py::py_str)
                .unwrap_or_default(),
        },
    );
}

/// Read one pi session into the same shape as the Claude parser, so the tables are shared.
/// Usage is keyed by response id (or entry id).
pub fn parse_pi(path: &Path, since: f64) -> std::io::Result<Stats> {
    let mut s = Stats {
        id: path
            .file_stem()
            .map(|x| x.to_string_lossy().into_owned())
            .unwrap_or_default(),
        ..Stats::default()
    };
    let mut id2tool: std::collections::HashMap<String, String> = Default::default();
    let mut loads: Vec<Load> = Vec::new();
    let text = util::read_lossy(path)?;
    let empty = json!({});
    for line in util::text_lines(&text) {
        let Ok(r) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if !r.is_object() {
            continue;
        }
        let kind = get(&r, "type").and_then(Value::as_str).unwrap_or("");
        if kind == "session" {
            if let Some(id) = get_truthy(&r, "id") {
                s.id = py::py_str(id);
            }
            s.project = py::path_name(&py::get_str(&r, "cwd"));
            continue;
        }
        let m = get_truthy(&r, "message").unwrap_or(&empty);
        if kind == "usage" {
            // cache warm-ups and similar records: tokens and cost, not a conversation turn
            if util::ts(get(&r, "timestamp")).is_some_and(|tt| tt >= since) {
                let u = get_truthy(&r, "usage").unwrap_or(&empty);
                add_usage(&mut s, py::value_key(get(&r, "id")), u, get(&r, "model"));
            }
            continue;
        }
        if kind != "message" {
            continue;
        }
        let tt = match get(m, "timestamp") {
            Some(Value::Number(n)) => n.as_f64().map(|v| v / 1000.0),
            _ => util::ts(get(&r, "timestamp")),
        };
        let Some(tt) = tt.filter(|t| *t >= since) else {
            continue;
        };
        if s.start.is_none_or(|x| x == 0.0) {
            s.start = Some(tt);
        }
        s.end = Some(tt);
        let mut i = s.usage.len();
        match get(m, "role").and_then(Value::as_str) {
            Some("system") => {
                // prompt sections and tool declarations are sent with every call
                if let Some(sections) = get_truthy(m, "sections").and_then(Value::as_object) {
                    for (name, text) in sections {
                        let n = if truthy(text) { py::py_len(text) } else { 0 };
                        loads.push((i, true, format!("(pi {name})"), est(n)));
                    }
                }
                if let Some(tools) = get_truthy(m, "toolsAdded") {
                    loads.push((
                        i,
                        true,
                        "(pi tool definitions)".into(),
                        est(py::dumps_len(tools)),
                    ));
                }
            }
            Some("user") => {
                let texts: Vec<String> = match get(m, "content") {
                    Some(Value::String(c)) => vec![c.clone()],
                    Some(Value::Array(blocks)) => blocks
                        .iter()
                        .filter(|b| get(b, "type").and_then(Value::as_str) == Some("text"))
                        .map(|b| {
                            get(b, "text")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string()
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let text = texts
                    .iter()
                    .find(|t| !py::strip(t).is_empty())
                    .cloned()
                    .unwrap_or_default();
                if s.first.is_none()
                    && !py::strip(&text).is_empty()
                    && !py::lstrip(&text).starts_with('<')
                {
                    s.first = Some(text);
                }
            }
            Some("assistant") => {
                let u = get_truthy(m, "usage").unwrap_or(&empty);
                let key = get_truthy(m, "responseId").or(get_truthy(&r, "id"));
                let has = ["input", "output", "cacheRead", "cacheWrite"]
                    .iter()
                    .any(|k| py::truthy_opt(get(u, k)));
                if let Some(key) = key.filter(|_| has) {
                    add_usage(&mut s, py::value_key(Some(key)), u, get(m, "model"));
                    i = s.usage.len();
                }
                let content = get_truthy(m, "content").and_then(Value::as_array);
                for b in content.into_iter().flatten() {
                    if get(b, "type").and_then(Value::as_str) != Some("toolCall") {
                        continue;
                    }
                    let args = get_truthy(b, "arguments").cloned().unwrap_or(json!({}));
                    let name = get(b, "name").map_or_else(|| "?".to_string(), py::py_str);
                    let k = pi_tool_key(&name, &args);
                    id2tool.insert(py::value_key(get(b, "id")), k.clone());
                    s.ntools += 1;
                    s.tools.add(&k, 1);
                    let n = est(py::dumps_len(&args));
                    s.tool_tok.add(&k, n);
                    loads.push((i, false, k, n));
                }
            }
            Some("toolResult") => {
                let k = id2tool
                    .get(&py::value_key(get(m, "toolCallId")))
                    .cloned()
                    .unwrap_or_else(|| {
                        get_truthy(m, "toolName").map_or_else(|| "?".to_string(), py::py_str)
                    });
                let default = json!("");
                let n = rsize(get(m, "content").unwrap_or(&default));
                s.tool_tok.add(&k, n);
                loads.push((i, false, k, n));
            }
            _ => {}
        }
    }
    apply_loads(&mut s, &loads);
    Ok(s)
}

pub fn pi_report(a: &ReportArgs) {
    let (since, span) = claude::since_and_span(a);
    let dir = pi_agent_dir().join("sessions");
    let files: Vec<PathBuf> = if dir.exists() {
        util::rglob(&dir, &|n| n.ends_with(".jsonl"))
            .into_iter()
            .filter(|f| util::mtime(f).is_some_and(|m| m >= since))
            .collect()
    } else {
        Vec::new()
    };
    let mut sessions = Vec::new();
    for f in files {
        let Ok(mut s) = parse_pi(&f, since) else {
            continue;
        };
        let filtered = a
            .session
            .as_deref()
            .is_some_and(|p| !p.is_empty() && !s.id.starts_with(p));
        if s.usage.is_empty() || filtered {
            continue;
        }
        s.u = claude::tok(&s);
        s.au = claude::agents_total(&s);
        (s.cost, s.unpriced) = claude::session_cost(&s);
        sessions.push(s);
    }
    if sessions.is_empty() {
        out(&format!(
            "ccstats  pi · no sessions with model calls in the last {span}"
        ));
        return;
    }
    claude::show_sessions(sessions, a, &span, "pi · ", " --source pi");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_pi_session() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("2026_abc.jsonl");
        let lines = [
            json!({"type": "session", "id": "abc-123", "cwd": "/work/proj"}),
            json!({"type": "message", "timestamp": "2026-01-01T10:00:00Z", "message": {"role": "system",
                "sections": {"base": "x".repeat(40)}, "toolsAdded": [{"name": "bash"}]}}),
            json!({"type": "message", "message": {"role": "user", "timestamp": 1767261600000i64, "content": [{"type": "text", "text": "  "}, {"type": "text", "text": "do it"}]}}),
            json!({"type": "message", "id": "e1", "timestamp": "2026-01-01T10:00:01Z", "message": {"role": "assistant", "model": "claude-opus-4-5",
                "usage": {"input": 10, "output": 5, "cacheRead": 100, "cacheWrite": 0},
                "content": [{"type": "toolCall", "id": "c1", "name": "bash", "arguments": {"command": "git status"}}]}}),
            json!({"type": "message", "timestamp": "2026-01-01T10:00:02Z", "message": {"role": "toolResult", "toolCallId": "c1", "content": [{"type": "text", "text": "ok"}]}}),
            json!({"type": "usage", "id": "u1", "timestamp": "2026-01-01T10:00:03Z", "model": "claude-opus-4-5", "usage": {"input": 1, "output": 1}}),
        ];
        let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, body).unwrap();
        let s = parse_pi(&path, 0.0).unwrap();
        assert_eq!(s.id, "abc-123");
        assert_eq!(s.project, "proj");
        assert_eq!(s.first.as_deref(), Some("do it"));
        assert_eq!(s.usage.len(), 2);
        assert_eq!(s.tools.get("Bash: git status"), 1);
        assert_eq!(s.ctx.get("(pi base)"), 10);
        // the call's own tool load comes after the call, so only the usage record re-reads it
        assert_eq!(
            s.tool_carry.get("Bash: git status"),
            est(py::dumps_len(&json!({"command": "git status"})))
                + rsize(&json!([{"type": "text", "text": "ok"}]))
        );
    }
}
