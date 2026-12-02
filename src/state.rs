//! Incremental per-session state for the statusline and guard.
//!
//! Each session keeps a byte offset and running totals in ~/.claude/cache/ccstats/<session>.json,
//! in the same JSON layout the Python script writes:
//! `{"v": 2, "main": {"off": N, "usage": {id: [in, cw, cr, out, model]}, "tools": {key: n}}, "subs": {...}}`

use crate::claude::tool_key;
use crate::py::{self, get, get_truthy};
use crate::util;
use serde_json::{Map, Value, json};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub const STATE_VERSION: i64 = 2; // bump when the per-session state layout changes

fn obj_mut<'a>(
    rec: &'a mut Map<String, Value>,
    key: &str,
    default: Value,
) -> &'a mut Map<String, Value> {
    let slot = rec.entry(key.to_string()).or_insert(default);
    if !slot.is_object() {
        *slot = Value::Object(Map::new());
    }
    slot.as_object_mut().expect("object")
}

/// Split bytes like Python's `bytes.splitlines()`.
fn split_lines(data: &[u8]) -> Vec<&[u8]> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'\n' || data[i] == b'\r' {
            lines.push(&data[start..i]);
            if data[i] == b'\r' && data.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
            start = i + 1;
        }
        i += 1;
    }
    if start < data.len() {
        lines.push(&data[start..]);
    }
    lines
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Fold only the bytes appended since rec["off"] into rec (transcripts are append-only).
pub fn scan(path: &Path, rec: Value) -> std::io::Result<Value> {
    let size = std::fs::metadata(path)?.len();
    let mut rec = match rec {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    let off = rec.get("off").map_or(0, py::int_of);
    if off > size as i64 {
        rec = Map::new(); // file was replaced or truncated: start over
    }
    let off = rec.entry("off").or_insert(json!(0));
    let off = py::int_of(off).max(0) as u64;
    obj_mut(&mut rec, "usage", json!({}));
    obj_mut(&mut rec, "tools", json!({}));

    let mut fh = std::fs::File::open(path)?;
    fh.seek(SeekFrom::Start(off))?;
    let mut data = Vec::new();
    fh.take(size.saturating_sub(off)).read_to_end(&mut data)?;
    let end = data.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1); // a partial line waits
    for line in split_lines(&data[..end]) {
        if !contains(line, b"\"assistant\"") {
            continue;
        }
        let Ok(r) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if get(&r, "type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let empty = json!({});
        let m = get_truthy(&r, "message").unwrap_or(&empty);
        if let (Some(u), Some(id)) = (get_truthy(m, "usage"), get_truthy(m, "id")) {
            let field = |k: &str| {
                get_truthy(u, k)
                    .filter(|v| v.is_number())
                    .cloned()
                    .unwrap_or(json!(0))
            };
            let model = get_truthy(m, "model").cloned().unwrap_or(json!(""));
            let entry = json!([
                field("input_tokens"),
                field("cache_creation_input_tokens"),
                field("cache_read_input_tokens"),
                field("output_tokens"),
                model
            ]);
            obj_mut(&mut rec, "usage", json!({})).insert(py::value_key(Some(id)), entry);
        }
        let content = get_truthy(m, "content").and_then(Value::as_array);
        for b in content.into_iter().flatten() {
            if get(b, "type").and_then(Value::as_str) == Some("tool_use") {
                let name = get(b, "name").map_or_else(|| "?".to_string(), py::py_str);
                let inp = get_truthy(b, "input").cloned().unwrap_or(json!({}));
                let k = tool_key(&name, &inp);
                let tools = obj_mut(&mut rec, "tools", json!({}));
                let n = tools.get(&k).map_or(0, py::int_of);
                tools.insert(k, json!(n + 1));
            }
        }
    }
    rec.insert("off".into(), json!(off + end as u64));
    Ok(Value::Object(rec))
}

/// Load the per-session state, scan what is new, save it. Subagent files are scanned if `subs`.
pub fn state_for(sid: &str, transcript: &str, subs: bool) -> std::io::Result<Value> {
    state_for_in(&util::cache_dir(), sid, transcript, subs)
}

pub fn state_for_in(
    cache: &str,
    sid: &str,
    transcript: &str,
    subs: bool,
) -> std::io::Result<Value> {
    std::fs::create_dir_all(cache)?;
    let sf = util::join(cache, &format!("{sid}.json"));
    let mut st = std::fs::read(&sf)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default();
    if st.get("v").and_then(py::num) != Some(STATE_VERSION as f64)
        || st.get("v").is_some_and(Value::is_boolean)
    {
        st = Map::new(); // old layout (no model per call): rebuild from the transcript
    }
    st.insert("v".into(), json!(STATE_VERSION));
    let main = st.get("main").cloned().unwrap_or(json!({}));
    st.insert("main".into(), scan(Path::new(transcript), main)?);
    if subs {
        let mut allsubs = st
            .get("subs")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let dir = format!("{}/subagents", py::drop_last_chars(transcript, 6));
        let mut files = util::glob_suffix(&dir, ".jsonl");
        files.sort();
        for f in files {
            let k = py::basename(&f).to_string();
            let prev = allsubs.get(&k).cloned().unwrap_or(json!({}));
            allsubs.insert(k, scan(Path::new(&f), prev)?);
        }
        st.insert("subs".into(), Value::Object(allsubs));
    }
    let st = Value::Object(st);
    let tmp = format!("{sf}.{}.tmp", std::process::id());
    std::fs::write(&tmp, py::dumps(&st, true))?;
    std::fs::rename(&tmp, &sf)?;
    Ok(st)
}

/// One cached call: [in, cache_w, cache_r, out, model].
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub inp: f64,
    pub cw: f64,
    pub cr: f64,
    pub out: f64,
    pub model: String,
}

pub fn calls(rec: &Value) -> Vec<Call> {
    let n = |v: &Value, i: usize| v.get(i).and_then(py::num).unwrap_or(0.0);
    get(rec, "usage")
        .and_then(Value::as_object)
        .map(|m| {
            m.values()
                .map(|v| Call {
                    inp: n(v, 0),
                    cw: n(v, 1),
                    cr: n(v, 2),
                    out: n(v, 3),
                    model: v.get(4).and_then(Value::as_str).unwrap_or("").to_string(),
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn tools(rec: &Value) -> util::Counter {
    let mut c = util::Counter::default();
    if let Some(m) = get(rec, "tools").and_then(Value::as_object) {
        for (k, v) in m {
            c.add(k, py::int_of(v));
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn assistant(id: &str, out: i64, tool: Option<&str>) -> String {
        let content = tool.map_or(
            json!([]),
            |c| json!([{"type": "tool_use", "id": "t", "name": "Bash", "input": {"command": c}}]),
        );
        format!(
            "{}\n",
            json!({"type": "assistant", "message": {"id": id, "model": "claude-opus-4-5",
                "usage": {"input_tokens": 1, "cache_creation_input_tokens": 2, "cache_read_input_tokens": 3, "output_tokens": out},
                "content": content}})
        )
    }

    #[test]
    fn offsets_advance_and_partial_lines_wait() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let first = assistant("a", 5, Some("git status"));
        std::fs::write(&p, &first).unwrap();
        let rec = scan(&p, json!({})).unwrap();
        assert_eq!(rec["off"], json!(first.len()));
        assert_eq!(rec["usage"]["a"], json!([1, 2, 3, 5, "claude-opus-4-5"]));
        assert_eq!(rec["tools"]["Bash: git status"], json!(1));

        // a line without its newline yet is left for the next run
        let second = assistant("b", 9, Some("git status"));
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(second.trim_end().as_bytes()).unwrap();
        let rec = scan(&p, rec).unwrap();
        assert_eq!(rec["off"], json!(first.len()));
        assert!(rec["usage"].get("b").is_none());

        f.write_all(b"\n").unwrap();
        let rec = scan(&p, rec).unwrap();
        assert_eq!(rec["off"], json!(first.len() + second.len()));
        assert_eq!(rec["tools"]["Bash: git status"], json!(2));
        assert_eq!(calls(&rec).len(), 2);

        // a truncated file starts over
        std::fs::write(&p, assistant("c", 1, None)).unwrap();
        let rec = scan(&p, rec).unwrap();
        assert_eq!(rec["usage"].as_object().unwrap().len(), 1);
        assert!(rec["tools"].as_object().unwrap().is_empty());
    }

    #[test]
    fn cache_file_layout_matches_python() {
        let home = tempfile::tempdir().unwrap();
        let p = home.path().join("s.jsonl");
        std::fs::write(&p, assistant("a", 5, None)).unwrap();
        let cache = home.path().join(".claude/cache/ccstats");
        let cache = cache.to_str().unwrap();
        let st = state_for_in(cache, "sess", p.to_str().unwrap(), true).unwrap();
        let written =
            std::fs::read_to_string(home.path().join(".claude/cache/ccstats/sess.json")).unwrap();
        let len = assistant("a", 5, None).len();
        assert_eq!(
            written,
            format!(
                "{{\"v\": 2, \"main\": {{\"off\": {len}, \"usage\": {{\"a\": [1, 2, 3, 5, \"claude-opus-4-5\"]}}, \"tools\": {{}}}}, \"subs\": {{}}}}"
            )
        );
        assert_eq!(st["v"], json!(2));
        // an old layout is rebuilt
        std::fs::write(
            home.path().join(".claude/cache/ccstats/sess.json"),
            r#"{"v": 1, "main": {"off": 999}}"#,
        )
        .unwrap();
        let st = state_for_in(cache, "sess", p.to_str().unwrap(), false).unwrap();
        assert_eq!(st["main"]["off"], json!(len));
    }
}
