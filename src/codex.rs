//! Codex history from rollout JSONL files under CODEX_HOME (default ~/.codex).
//! Input includes cache reads and writes. Reasoning tokens are a subset of output.

use crate::claude::{Stats, detail_tables, sig};
use crate::cli::ReportArgs;
use crate::plan::{self, Plan, RESET_TIME_FROM, SEVEN_DAY_FROM, Window};
use crate::prices;
use crate::py::{self, get, get_truthy, truthy};
use crate::util::{
    self, Counter, bar, bold, cyan, dim, est, green, h, money, out, pct4, reset, table, title,
    yellow,
};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

/// Rollout usage keys and their labels, in display order.
const CODEX_TOKENS: [(&str, &str); 5] = [
    ("input_tokens", "input"),
    ("cached_input_tokens", "cache read"),
    ("cache_write_input_tokens", "cache write"),
    ("output_tokens", "output"),
    ("reasoning_output_tokens", "reasoning"),
];
pub const CODEX_FOOTER_URI: &str = "ui://ccstats/footer";
const CODEX_TOOL_CALLS: [&str; 3] = ["function_call", "custom_tool_call", "web_search_call"];
const CODEX_TOOL_RESULTS: [&str; 2] = ["function_call_output", "custom_tool_call_output"];

fn context_tag(tag: &str) -> Option<&'static str> {
    Some(match tag {
        "environment_context" => "(environment context)",
        "permissions" => "(permissions)",
        "skills_instructions" => "(skill list: names + descriptions)",
        "tools" => "(tool instructions)",
        "user_instructions" => "(user instructions)",
        _ => return None,
    })
}

fn exec_tool(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "exec_command" => "shell",
        "write_stdin" => "shell session",
        "apply_patch" => "edit",
        "web__run" => "web",
        "view_image" => "view image",
        "create_goal" => "create goal",
        "get_goal" => "get goal",
        "update_goal" => "update goal",
        _ => return None,
    })
}

#[derive(Debug, Clone, Default)]
pub struct CodexSession {
    pub id: String,
    pub project: String,
    pub model: String,
    pub parent: Option<String>,
    pub started: f64,
    pub usage: Counter,
    pub tools: Counter,
    pub calls: i64,
    pub context: Option<f64>,
    pub cache_hits: i64,
    pub last_cache: Option<Value>,
    pub spawned: BTreeSet<String>,
    // details
    pub title: Option<String>,
    pub first: Option<String>,
    pub ctx: Counter,
    pub ctx_carry: Counter,
    pub tool_tok: Counter,
    pub tool_carry: Counter,
    pub cost: f64,
    pub unpriced: i64,
}

impl CodexSession {
    fn volume(&self) -> i64 {
        self.usage.get("input") + self.usage.get("output")
    }

    /// The fields the shared detail tables read.
    fn as_stats(&self) -> Stats {
        Stats {
            tools: self.tools.clone(),
            tool_tok: self.tool_tok.clone(),
            tool_carry: self.tool_carry.clone(),
            ctx: self.ctx.clone(),
            ctx_carry: self.ctx_carry.clone(),
            ..Stats::default()
        }
    }
}

pub fn codex_home() -> PathBuf {
    let dir = std::env::var("CODEX_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "~/.codex".into());
    PathBuf::from(util::expanduser(&dir))
}

fn codex_files() -> Vec<PathBuf> {
    let home = codex_home();
    let mut files = Vec::new();
    for folder in ["sessions", "archived_sessions"] {
        files.extend(util::rglob(&home.join(folder), &|n| {
            n.len() >= 14 && n.starts_with("rollout-") && n.ends_with(".jsonl")
        }));
    }
    files
}

fn truthy_str(v: Option<&Value>) -> Option<String> {
    v.filter(|x| truthy(x)).map(py::py_str)
}

fn codex_parent(meta: &Value) -> Option<String> {
    let spawn = get(meta, "source")
        .filter(|s| s.is_object())
        .and_then(|s| get(s, "subagent"))
        .filter(|s| s.is_object())
        .and_then(|s| get(s, "thread_spawn"))
        .filter(|s| s.is_object());
    if let Some(spawn) = spawn {
        return truthy_str(get(spawn, "parent_thread_id"))
            .or_else(|| truthy_str(get(meta, "parent_thread_id")));
    }
    if get(meta, "thread_source").and_then(Value::as_str) == Some("subagent") {
        return truthy_str(get(meta, "parent_thread_id"));
    }
    None
}

fn codex_tool_key(payload: &Value, arguments: &Value) -> String {
    let ptype = get(payload, "type").map(py::py_str).unwrap_or_default();
    let name = truthy_str(get(payload, "name")).unwrap_or_else(|| ptype.clone());
    if name == "exec_command" {
        let command = arguments
            .as_str()
            .and_then(|a| serde_json::from_str::<Value>(a).ok())
            .and_then(|v| get(&v, "cmd").cloned());
        if let Some(Value::String(command)) = command {
            return format!("exec_command: {}", sig(&command));
        }
    }
    if name == "exec"
        && ptype == "custom_tool_call"
        && let Some(arguments) = arguments.as_str()
    {
        // A wrapper call is still one model tool call, even when it invokes multiple tools.
        static CALL: OnceLock<Regex> = OnceLock::new();
        let call =
            CALL.get_or_init(|| Regex::new(r"\btools\.([a-zA-Z_]\w*)\s*\(").expect("valid regex"));
        let names: BTreeSet<String> = call
            .captures_iter(arguments)
            .map(|c| c[1].to_string())
            .filter(|t| exec_tool(t).is_some() || t.contains("__"))
            .map(|t| exec_tool(&t).map_or(t, str::to_string))
            .collect();
        if !names.is_empty() {
            return format!(
                "exec: {}",
                names.into_iter().collect::<Vec<_>>().join(" + ")
            );
        }
    }
    name
}

fn codex_size(value: &Value) -> i64 {
    match value {
        Value::String(s) => est(s.chars().count()),
        Value::Array(parts) => parts
            .iter()
            .map(|part| {
                let kind = get(part, "type").and_then(Value::as_str);
                if part.is_object() && matches!(kind, Some("image" | "input_image")) {
                    1600
                } else if part.is_object() {
                    codex_size(get(part, "text").unwrap_or(part))
                } else {
                    codex_size(part)
                }
            })
            .sum(),
        other => crate::claude::rsize(other),
    }
}

fn codex_message(session: &mut CodexSession, payload: &Value) -> Option<(String, i64)> {
    let role = get(payload, "role").and_then(Value::as_str)?;
    if !matches!(role, "system" | "developer" | "user") {
        return None;
    }
    let parts: Vec<&str> = get_truthy(payload, "content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| get(p, "text").and_then(Value::as_str))
        .collect();
    let joined = parts.join("\n");
    let text = py::strip(&joined);
    if text.is_empty() {
        return None;
    }
    static TAG: OnceLock<Regex> = OnceLock::new();
    let tag = TAG.get_or_init(|| Regex::new(r"^<([\w-]+)(?:\s|>)").expect("valid regex"));
    let key = tag.captures(text).and_then(|c| context_tag(&c[1]));
    let size = est(text.chars().count());
    if role != "user" {
        return Some((
            key.map_or_else(|| format!("({role} instructions)"), str::to_string),
            size,
        ));
    }
    if let Some(key) = key {
        return Some((key.to_string(), size));
    }
    if session.first.is_none() && !text.starts_with("<image") {
        session.first = Some(text.to_string());
    }
    None
}

fn codex_new_input(usage: &Counter) -> i64 {
    (usage.get("input") - usage.get("cache read") - usage.get("cache write")).max(0)
}

/// Python ordering for `ordinal < history_start` (numbers or strings).
fn less_than(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(x), Value::String(y)) => x < y,
        _ => match (py::num(a), py::num(b)) {
            (Some(x), Some(y)) => x < y,
            _ => false,
        },
    }
}

pub fn parse_codex(path: &Path, since: f64, details: bool) -> std::io::Result<CodexSession> {
    let mut s = CodexSession::default();
    let mut loads: Vec<(i64, bool, String, i64)> = Vec::new();
    let mut responses: HashSet<String> = HashSet::new();
    let mut tool_calls: HashMap<String, String> = HashMap::new();
    let mut previous_total: Option<Value> = None;
    let mut has_usage_records = false;
    let mut history_start: Option<Value> = None;
    let empty_obj = json!({});
    let text = util::read_lossy(path)?;
    for line in util::text_lines(&text) {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(payload) = get(&record, "payload").filter(|p| p.is_object()) else {
            continue;
        };
        let kind = get(&record, "type").and_then(Value::as_str).unwrap_or("");
        let timestamp = util::ts(get(&record, "timestamp")).unwrap_or(0.0);
        let in_window = timestamp >= since;
        if kind == "session_meta" {
            if s.id.is_empty() {
                s.id = truthy_str(get(payload, "id"))
                    .or_else(|| truthy_str(get(payload, "session_id")))
                    .unwrap_or_default();
                s.project = py::path_name(&py::get_str(payload, "cwd"));
                s.parent = codex_parent(payload);
                s.started = timestamp;
                history_start = get(payload, "subagent_history_start_ordinal")
                    .filter(|v| !v.is_null())
                    .cloned();
                if details {
                    s.title = truthy_str(get(payload, "agent_nickname"));
                    let mut instructions = get(payload, "base_instructions");
                    if let Some(i) = instructions.filter(|i| i.is_object()) {
                        instructions = get(i, "text");
                    }
                    if let Some(Value::String(i)) = instructions
                        && !i.is_empty()
                    {
                        loads.push((
                            0,
                            true,
                            "(base instructions)".into(),
                            est(i.chars().count()),
                        ));
                    }
                }
            }
            continue;
        }
        if let (Some(start), Some(ordinal)) = (
            &history_start,
            get(&record, "ordinal").filter(|o| !o.is_null()),
        ) && less_than(ordinal, start)
        {
            continue;
        }
        if kind == "turn_context"
            && let Some(m) = truthy_str(get(payload, "model"))
        {
            s.model = m;
        }
        if kind == "response_item" {
            let item = get(payload, "type").and_then(Value::as_str).unwrap_or("");
            let call_id = get_truthy(payload, "call_id")
                .or(get_truthy(payload, "id"))
                .map(|v| py::value_key(Some(v)));
            if CODEX_TOOL_CALLS.contains(&item)
                && call_id.as_ref().is_none_or(|c| !tool_calls.contains_key(c))
            {
                let default = json!("");
                let arguments = get(payload, "arguments")
                    .or(get(payload, "input"))
                    .or(get(payload, "action"))
                    .unwrap_or(&default);
                let key = if details {
                    codex_tool_key(payload, arguments)
                } else {
                    truthy_str(get(payload, "name")).unwrap_or_else(|| item.to_string())
                };
                if let Some(c) = &call_id {
                    tool_calls.insert(c.clone(), key.clone());
                }
                if in_window {
                    s.tools.add(&key, 1);
                    if details {
                        loads.push((s.calls + 1, false, key, codex_size(arguments)));
                    }
                }
            } else if details && CODEX_TOOL_RESULTS.contains(&item) && in_window {
                if let Some(key) = call_id.as_ref().and_then(|c| tool_calls.get(c)) {
                    let default = json!("");
                    let output = get(payload, "output").unwrap_or(&default);
                    loads.push((s.calls, false, key.clone(), codex_size(output)));
                }
            } else if details && item == "message" {
                let context = codex_message(&mut s, payload);
                if let Some((key, size)) = context.filter(|_| in_window) {
                    loads.push((s.calls, true, key, size));
                }
            }
        }
        let ptype = get(payload, "type").and_then(Value::as_str);
        if kind == "event_msg"
            && in_window
            && ptype == Some("collab_agent_spawn_end")
            && let Some(child) = truthy_str(get(payload, "new_thread_id"))
        {
            s.spawned.insert(child);
        }

        let usage: &Value;
        if kind == "token_usage_record" {
            match get(payload, "usage") {
                Some(u) if u.as_object().is_some_and(|o| !o.is_empty()) => usage = u,
                _ => continue,
            }
            let thread = get(payload, "thread_id").filter(|t| !t.is_null());
            if !s.id.is_empty() && thread.is_some_and(|t| !py::py_eq(t, &json!(s.id))) {
                continue;
            }
            has_usage_records = true;
            if let Some(rid) = get_truthy(payload, "response_id")
                && !responses.insert(py::value_key(Some(rid)))
            {
                continue;
            }
        } else if kind == "event_msg" && ptype == Some("token_count") && !has_usage_records {
            // Older logs use snapshots. Once per-request records appear, they
            // also generate token_count events, which would count them twice.
            let info = get_truthy(payload, "info").unwrap_or(&empty_obj);
            let total = get(info, "total_token_usage").filter(|t| !t.is_null());
            match get(info, "last_token_usage") {
                Some(u) if u.as_object().is_some_and(|o| !o.is_empty()) => usage = u,
                _ => continue,
            }
            if let (Some(t), Some(prev)) = (total, &previous_total)
                && py::py_eq(t, prev)
            {
                continue;
            }
            previous_total = total.cloned();
        } else {
            continue;
        }
        if in_window {
            let mut counts = Counter::default();
            for (key, label) in CODEX_TOKENS {
                counts.add(label, py::get_int(usage, key));
            }
            for (label, n) in &counts.0 {
                s.usage.add(label, *n);
            }
            s.calls += 1;
            s.context = get(usage, "input_tokens").and_then(py::num);
            s.last_cache = get(usage, "cached_input_tokens")
                .filter(|v| !v.is_null())
                .cloned();
            s.cache_hits += i64::from(s.last_cache.as_ref().is_some_and(truthy));
            if details {
                let model = truthy_str(get(payload, "model")).unwrap_or_else(|| s.model.clone());
                let cost = prices::entry_cost(
                    &model,
                    codex_new_input(&counts) as f64,
                    counts.get("cache write") as f64,
                    counts.get("cache read") as f64,
                    counts.get("output") as f64,
                );
                match cost {
                    Some(c) => s.cost += c,
                    None => s.unpriced += 1,
                }
            }
        }
    }
    for (index, is_ctx, key, size) in loads {
        if is_ctx {
            s.ctx.add(&key, size);
            s.ctx_carry.add(&key, size * (s.calls - index).max(0));
        } else {
            s.tool_tok.add(&key, size);
            s.tool_carry.add(&key, size * (s.calls - index).max(0));
        }
    }
    Ok(s)
}

fn codex_usage_line(usage: &Counter) -> String {
    CODEX_TOKENS
        .iter()
        .filter(|(_, label)| usage.0.contains_key(*label))
        .map(|(_, label)| format!("{label} {}", h(usage.get(label) as f64)))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Latest rollout per thread id, modified at or after `since`.
fn codex_rollouts(since: f64) -> IndexMap<String, (PathBuf, i128)> {
    let mut files: IndexMap<String, (PathBuf, i128)> = IndexMap::new();
    for path in codex_files() {
        let Some(modified) = util::mtime_ns(&path) else {
            continue;
        };
        let thread_id = py::last_chars(&stem(&path), 36);
        let newer = files.get(&thread_id).is_none_or(|(_, m)| modified > *m);
        if modified as f64 >= since * 1e9 && newer {
            files.insert(thread_id, (path, modified));
        }
    }
    files
}

fn codex_descendants(
    thread_id: &str,
    children: &HashMap<String, BTreeSet<String>>,
) -> BTreeSet<String> {
    let mut remaining: Vec<String> = children
        .get(thread_id)
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let mut visited: BTreeSet<String> = BTreeSet::from([thread_id.to_string()]);
    while let Some(child) = remaining.pop() {
        if visited.insert(child.clone()) {
            remaining.extend(children.get(&child).into_iter().flatten().cloned());
        }
    }
    visited.remove(thread_id);
    visited
}

fn codex_top_tool(tools: &Counter) -> String {
    tools
        .top()
        .map_or_else(|| "–".to_string(), |(k, v)| format!("{k} ({v}×)"))
}

fn codex_titles() -> HashMap<String, String> {
    let mut titles = HashMap::new();
    if let Ok(text) = util::read_lossy(&codex_home().join("session_index.jsonl")) {
        for line in util::text_lines(&text) {
            let Ok(record) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let (Some(Value::String(id)), Some(Value::String(name))) =
                (get(&record, "id"), get(&record, "thread_name"))
            else {
                continue;
            };
            if !py::strip(name).is_empty() {
                titles.insert(id.clone(), name.clone());
            }
        }
    }
    titles
}

fn clean_label(label: &str) -> String {
    let replaced: String = label
        .chars()
        .map(|c| {
            if (c as u32) < 0x20 || (0x7f..=0x9f).contains(&(c as u32)) {
                ' '
            } else {
                c
            }
        })
        .collect();
    py::split_ws(&replaced).join(" ")
}

fn session_rows<'a>(
    s: &'a CodexSession,
    sessions: &'a IndexMap<String, CodexSession>,
    children: &HashMap<String, BTreeSet<String>>,
    seen: &mut HashSet<String>,
    depth: usize,
    rows: &mut Vec<(&'a CodexSession, usize)>,
) {
    seen.insert(s.id.clone());
    rows.push((s, depth));
    let mut kids: Vec<&String> = children.get(&s.id).into_iter().flatten().collect();
    kids.sort_by_key(|k| (-sessions[k.as_str()].volume(), (*k).clone()));
    for child in kids {
        if !seen.contains(child) {
            session_rows(
                &sessions[child.as_str()],
                sessions,
                children,
                seen,
                depth + 1,
                rows,
            );
        }
    }
}

pub fn codex_report(a: &ReportArgs) {
    let (since, span) = crate::claude::since_and_span(a);
    let mut sessions: IndexMap<String, CodexSession> = IndexMap::new();
    let mut parents: IndexMap<String, String> = IndexMap::new();
    let mut spawned_by: IndexMap<String, String> = IndexMap::new();
    let titles = codex_titles();
    for (path, _) in codex_rollouts(since).into_values() {
        // Codex can move a transcript when archiving it
        let Ok(mut s) = parse_codex(&path, since, true) else {
            continue;
        };
        let thread_id = if s.id.is_empty() {
            py::last_chars(&stem(&path), 36)
        } else {
            s.id.clone()
        };
        s.id = thread_id.clone();
        let active = s.calls != 0 || !s.tools.is_empty() || !s.spawned.is_empty();
        if let Some(parent) = &s.parent
            && (s.started >= since || active)
        {
            parents.insert(thread_id.clone(), parent.clone());
        }
        for child in &s.spawned {
            spawned_by.insert(child.clone(), thread_id.clone());
        }
        if active {
            let label = titles
                .get(&thread_id)
                .filter(|t| !t.is_empty())
                .cloned()
                .or_else(|| s.title.clone().filter(|t| !t.is_empty()))
                .or_else(|| s.first.clone().filter(|t| !t.is_empty()))
                .or_else(|| Some(s.project.clone()).filter(|t| !t.is_empty()))
                .unwrap_or_else(|| "(no prompt)".into());
            s.title = Some(clean_label(&label));
            sessions.insert(thread_id, s);
        }
    }
    let mut merged = spawned_by;
    for (k, v) in parents {
        merged.insert(k, v);
    }
    let parents = merged;
    let mut children: HashMap<String, BTreeSet<String>> = HashMap::new();
    for (child, parent) in &parents {
        children
            .entry(parent.clone())
            .or_default()
            .insert(child.clone());
    }
    let mut subagent_ids: BTreeSet<String> = parents.keys().cloned().collect();
    if let Some(prefix) = a.session.as_deref().filter(|p| !p.is_empty()) {
        let mut selected: BTreeSet<String> = sessions
            .keys()
            .chain(children.keys())
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect();
        let extra: Vec<String> = selected
            .iter()
            .flat_map(|k| codex_descendants(k, &children))
            .collect();
        selected.extend(extra);
        sessions.retain(|k, _| selected.contains(k));
        subagent_ids.retain(|k| selected.contains(k));
    }

    let active_children: HashMap<String, BTreeSet<String>> = children
        .iter()
        .map(|(k, ids)| {
            (
                k.clone(),
                ids.iter()
                    .filter(|i| sessions.contains_key(*i))
                    .cloned()
                    .collect(),
            )
        })
        .collect();
    let mut roots: Vec<String> = sessions
        .keys()
        .filter(|k| parents.get(*k).is_none_or(|p| !sessions.contains_key(p)))
        .cloned()
        .collect();
    let tree_volume = |key: &str| -> i64 {
        let mut ids = codex_descendants(key, &active_children);
        ids.insert(key.to_string());
        ids.iter().map(|x| sessions[x.as_str()].volume()).sum()
    };
    roots.sort_by_cached_key(|k| (-tree_volume(k), k.clone()));

    let mut totals = Counter::default();
    for s in sessions.values() {
        for (k, v) in &s.usage.0 {
            totals.add(k, *v);
        }
    }
    let calls: i64 = sessions.values().map(|s| s.calls).sum();
    let gcost = py::fsum(sessions.values().map(|s| s.cost));
    let unpriced: i64 = sessions.values().map(|s| s.unpriced).sum();
    let priced = calls > unpriced;
    let hits: i64 = sessions.values().map(|s| s.cache_hits).sum();
    let mut cards: Vec<(&str, String)> = Vec::new();
    if priced {
        cards.push((
            "COST~",
            format!("{}{}{}{}", green(), bold(), money(Some(gcost)), reset()),
        ));
    }
    cards.push(("INPUT", h(codex_new_input(&totals) as f64)));
    if totals.get("cache write") != 0 {
        cards.push(("CACHE WRITE", h(totals.get("cache write") as f64)));
    }
    cards.push(("CACHE READ", h(totals.get("cache read") as f64)));
    cards.push(("OUTPUT", h(totals.get("output") as f64)));
    cards.push(("REASONING", h(totals.get("reasoning") as f64)));
    cards.push(("MODEL CALLS", py::commas(calls)));
    let tool_calls: i64 = sessions.values().map(|s| s.tools.total()).sum();
    cards.push(("TOOL CALLS", py::commas(tool_calls)));

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut detail_ids: Vec<String> = Vec::new();
    let volume = totals.get("input") + totals.get("output");
    // The fallback also keeps transcripts visible if their parent metadata contains a cycle.
    let root_set: HashSet<&String> = roots.iter().collect();
    let mut rest: Vec<String> = sessions
        .keys()
        .filter(|k| !root_set.contains(k))
        .cloned()
        .collect();
    rest.sort_by_key(|k| (-sessions[k.as_str()].volume(), k.clone()));
    for root in roots.iter().chain(rest.iter()) {
        if seen.contains(root) {
            continue;
        }
        detail_ids.push(root.clone());
        let mut tree = Vec::new();
        session_rows(
            &sessions[root.as_str()],
            &sessions,
            &active_children,
            &mut seen,
            0,
            &mut tree,
        );
        for (s, depth) in tree {
            let share = if volume != 0 {
                s.volume() as f64 / volume as f64
            } else {
                0.0
            };
            let indent = if depth > 0 {
                format!("{}↳ ", "  ".repeat(depth.min(3)))
            } else {
                String::new()
            };
            let width = 36 - indent.chars().count();
            let mut row = vec![format!(
                "{indent}{}",
                title(s.title.as_deref(), s.first.as_deref(), width)
            )];
            if priced {
                row.push(money((s.calls > s.unpriced).then_some(s.cost)));
            }
            let colour = if depth > 0 {
                dim()
            } else if share > 0.3 {
                yellow()
            } else {
                cyan()
            };
            row.extend([
                bar(share, 10, Some(colour)),
                pct4(share),
                py::commas(s.calls),
                py::commas(s.tools.total()),
                h(s.usage.get("cache read") as f64),
                h(s.usage.get("output") as f64),
                s.id.clone(),
            ]);
            if depth > 0 {
                row = row
                    .into_iter()
                    .map(|v| format!("{}{v}{}", dim(), reset()))
                    .collect();
            }
            rows.push(row);
        }
    }

    let session_label = if detail_ids.len() == 1 {
        "session"
    } else {
        "sessions"
    };
    let subagent_label = if subagent_ids.len() == 1 {
        "subagent thread"
    } else {
        "subagent threads"
    };
    out(&format!(
        "{}ccstats{}  {}Codex · last {span} · {} {session_label} · {} {subagent_label}{}\n",
        bold(),
        reset(),
        dim(),
        detail_ids.len(),
        subagent_ids.len(),
        reset()
    ));
    let cards: Vec<String> = cards
        .iter()
        .map(|(k, v)| format!("{}{k}{} {v}", dim(), reset()))
        .collect();
    out(&cards.join("   "));
    if calls != 0 {
        out(&format!(
            "{}CACHE HITS {}/{}{}",
            dim(),
            py::commas(hits),
            py::commas(calls),
            reset()
        ));
    }
    out("");
    if rows.is_empty() {
        out("No matching Codex activity.");
        return;
    }
    let mut headers = vec!["SESSION"];
    if priced {
        headers.push("COST~");
    }
    headers.extend([
        "TOKEN SHARE",
        "",
        "CALLS",
        "TOOLS",
        "CACHE READ",
        "OUTPUT",
        "ID",
    ]);
    let aligns = format!("l{}lrrrrrl", if priced { "r" } else { "" });
    table(&headers, &rows, &aligns);
    if unpriced != 0 {
        out(&format!(
            "\n{}Model calls without a configured price in ccstats-prices.toml  {}{}",
            dim(),
            py::commas(unpriced),
            reset()
        ));
    }
    if priced {
        let stale = prices::prices_age_days();
        if stale.is_none_or(|d| d > 60) {
            let age = stale.map_or_else(|| "missing".to_string(), |d| format!("{d} days old"));
            out(&format!(
                "{}price table: last_verified is {age} in ccstats-prices.toml.{}",
                dim(),
                reset()
            ));
        }
    }
    out(&format!(
        "{}details: ccstats --source codex --session <id-or-prefix> · tool and context breakdown per session{}",
        dim(),
        reset()
    ));

    for key in py::slice_head(&detail_ids, a.top) {
        let s = &sessions[key.as_str()];
        let subagents = codex_descendants(key, &children);
        let tokens: i64 = subagents
            .iter()
            .filter_map(|c| sessions.get(c))
            .map(CodexSession::volume)
            .sum();
        let project = if s.project.is_empty() {
            "–"
        } else {
            &s.project
        };
        let model = if s.model.is_empty() {
            "Codex"
        } else {
            &s.model
        };
        let mut fields = vec![
            format!("{}project{} {project}", dim(), reset()),
            format!("{}model{} {model}", dim(), reset()),
        ];
        if s.calls > s.unpriced {
            fields.push(format!(
                "{}cost{} {}{}{} (est.)",
                dim(),
                reset(),
                green(),
                money(Some(s.cost)),
                reset()
            ));
        }
        fields.push(format!(
            "{}subagents{} {} ({} tokens)",
            dim(),
            reset(),
            subagents.len(),
            h(tokens as f64)
        ));
        out(&format!(
            "\n\n{}{}{}  {}{key}{}\n{}\n",
            bold(),
            title(s.title.as_deref(), s.first.as_deref(), 80),
            reset(),
            dim(),
            reset(),
            fields.join("   ")
        ));
        detail_tables(&s.as_stats(), a);
    }
}

// ---- live thread activity (statusline and footer) ------------------------------------

#[derive(Debug, Clone)]
pub struct Activity {
    pub session: CodexSession,
    pub subagents: usize,
    pub subagent_tokens: i64,
}

fn rollout_parent(path: &Path) -> Option<Option<String>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<String>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(hit) = cache.lock().ok()?.get(path) {
        return Some(hit.clone());
    }
    let text = util::read_lossy(path).ok()?;
    let first = util::text_lines(&text).first().copied().unwrap_or("");
    let header: Value = serde_json::from_str(first).ok()?;
    let header = header.as_object()?;
    let parent = if header.get("type").and_then(Value::as_str) == Some("session_meta") {
        let payload = header
            .get("payload")
            .filter(|p| truthy(p))
            .cloned()
            .unwrap_or(json!({}));
        if !payload.is_object() {
            return None;
        }
        codex_parent(&payload)
    } else {
        None
    };
    if let Ok(mut c) = cache.lock() {
        if c.len() >= 4096 {
            c.clear();
        }
        c.insert(path.to_path_buf(), parent.clone());
    }
    Some(parent)
}

fn cached_rollout(path: &Path, modified: i128) -> std::io::Result<CodexSession> {
    static CACHE: OnceLock<Mutex<HashMap<(PathBuf, i128), CodexSession>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = (path.to_path_buf(), modified);
    if let Some(hit) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return Ok(hit);
    }
    let s = parse_codex(path, 0.0, false)?;
    if let Ok(mut c) = cache.lock() {
        if c.len() >= 32 {
            c.clear();
        }
        c.insert(key, s.clone());
    }
    Ok(s)
}

pub fn codex_thread_activity(session_id: Option<&str>, exact: bool) -> Option<Activity> {
    let files = codex_rollouts(0.0);
    let thread_id = if exact {
        session_id
            .filter(|id| files.contains_key(*id))
            .map(str::to_string)
    } else {
        let prefix = session_id.unwrap_or("");
        let mut best: Option<(&String, i128)> = None;
        for (tid, (_, m)) in &files {
            if tid.starts_with(prefix) && best.is_none_or(|(_, b)| *m > b) {
                best = Some((tid, *m));
            }
        }
        best.map(|(t, _)| t.clone())
    }?;
    let (path, modified) = &files[&thread_id];
    let session = cached_rollout(path, *modified).ok()?;
    let mut children: HashMap<String, BTreeSet<String>> = HashMap::new();
    children
        .entry(thread_id.clone())
        .or_default()
        .extend(session.spawned.iter().cloned());
    for (key, (path, _)) in &files {
        if let Some(Some(parent)) = rollout_parent(path) {
            children.entry(parent).or_default().insert(key.clone());
        }
    }
    let mut descendants: HashSet<String> = HashSet::new();
    let mut remaining: Vec<String> = children
        .get(&thread_id)
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let mut subagent_tokens = 0;
    while let Some(child) = remaining.pop() {
        if child == thread_id || descendants.contains(&child) {
            continue;
        }
        descendants.insert(child.clone());
        remaining.extend(children.get(&child).into_iter().flatten().cloned());
        if let Some((path, modified)) = files.get(&child) {
            let Ok(stats) = cached_rollout(path, *modified) else {
                continue;
            };
            subagent_tokens += stats.volume();
            remaining.extend(stats.spawned.iter().cloned());
        }
    }
    Some(Activity {
        session,
        subagents: descendants.len(),
        subagent_tokens,
    })
}

fn codex_activity_fields(a: &Activity) -> Vec<String> {
    // The last request's cached input records a hit or miss. The rollout has no expiry time.
    let cache = match &a.session.last_cache {
        None => "cache unknown",
        Some(v) if truthy(v) => "cache warm (last hit)",
        Some(_) => "cache miss (last request)",
    };
    let tools = &a.session.tools;
    let mut fields = vec![
        format!("{cache}, TTL unknown"),
        format!("{} tool calls / {} tools", tools.total(), tools.len()),
    ];
    if !tools.is_empty() {
        fields.push(format!("top tool {}", codex_top_tool(tools)));
    }
    fields.push(format!(
        "{} subagents ({} tokens)",
        a.subagents,
        h(a.subagent_tokens as f64)
    ));
    fields
}

pub fn codex_statusline(a: &ReportArgs) {
    let env_id = std::env::var("CODEX_THREAD_ID").ok();
    let id = a
        .session
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(env_id.as_deref());
    let Some(act) = codex_thread_activity(id, false) else {
        out("ccstats: no matching local Codex transcript");
        return;
    };
    let s = &act.session;
    let mut parts = vec![format!("Codex ({})", py::take_chars(&s.id, 8))];
    if let Some(context) = s.context {
        parts.push(format!("last input {}", h(context)));
        parts.push(codex_usage_line(&s.usage));
    }
    parts.push(format!("{} model calls", s.calls));
    parts.extend(codex_activity_fields(&act));
    out(&parts.join(" · "));
}

// ---- footer over MCP ------------------------------------------------------------------

#[derive(Debug, PartialEq)]
pub enum McpError {
    NotFound,
    Invalid,
}

/// `(d.get(key) or {})` that must be a dict.
fn dict<'a>(
    v: Option<&'a Value>,
    empty: &'a Map<String, Value>,
) -> Result<&'a Map<String, Value>, McpError> {
    match v {
        Some(x) if truthy(x) => x.as_object().ok_or(McpError::Invalid),
        _ => Ok(empty),
    }
}

fn need_num(v: &Value) -> Result<f64, McpError> {
    py::num(v).ok_or(McpError::Invalid)
}

#[derive(Clone, Copy)]
struct Quota {
    percent: f64,
    resets_at: Option<f64>,
}

fn codex_quotas(state: &Map<String, Value>) -> [Option<Quota>; 2] {
    let Some(bucket) = state
        .get("account")
        .and_then(|a| a.get("rate_limits"))
        .and_then(Value::as_array)
        .and_then(|buckets| {
            buckets
                .iter()
                .find(|b| b.get("limit_id").and_then(Value::as_str) == Some("codex"))
        })
    else {
        return [None, None];
    };
    [("primary_limit", 300), ("secondary_limit", 10080)].map(|(slot, minutes)| {
        let matches = |key: &str, allow_missing_duration: bool| {
            let window = bucket.get(key)?;
            let duration = window.get("window_minutes").filter(|v| !v.is_null());
            if !duration.map_or(allow_missing_duration, |v| v.as_i64() == Some(minutes)) {
                return None;
            }
            Some(Quota {
                percent: window.get("used_percent")?.as_f64()?.max(0.0),
                resets_at: window.get("resets_at").and_then(Value::as_f64),
            })
        };
        matches("primary_limit", false)
            .or_else(|| matches("secondary_limit", false))
            .or_else(|| matches(slot, true))
    })
}

fn quota_header(
    quotas: [Option<Quota>; 2],
    tracked: Option<&mut Option<Window>>,
    now: f64,
) -> Vec<String> {
    let [five_hour, week] = quotas.map(|q| q.filter(|q| q.resets_at.is_none_or(|at| at > now)));
    let mut fields = Vec::new();
    if let Some(quota) = five_hour {
        let pct = quota.percent;
        let mut field = format!("5h limit {}%", pct as i64);
        if let (Some(tracked), Some(at)) = (tracked, quota.resets_at) {
            let previous = tracked.filter(|w| pct >= w.p0);
            let window = plan::window(previous, at, pct, now);
            *tracked = Some(window);
            let share = plan::session_share(&window, pct);
            if share >= 1.0 {
                field.push_str(&format!(" (this session ~{share:.0}%)"));
            }
            if let Some(full) = plan::full_at(&window, pct, now) {
                field.push_str(&format!(
                    ", full in ~{} at this pace",
                    plan::duration(full - now)
                ));
            }
        }
        if pct >= RESET_TIME_FROM as f64
            && let Some(at) = quota.resets_at
        {
            field.push_str(&format!(", resets in {}", plan::duration(at - now)));
        }
        fields.push(field);
    }
    if let Some(quota) = week.filter(|q| q.percent >= SEVEN_DAY_FROM as f64) {
        let mut field = format!("7d limit {}%", quota.percent as i64);
        if let Some(at) = quota.resets_at {
            field.push_str(&format!(", resets in {}", plan::duration(at - now)));
        }
        fields.push(field);
    }
    fields
}

pub fn codex_footer(
    state: &Value,
    mut activity: Option<&mut FooterActivity>,
) -> Result<Value, McpError> {
    let empty = Map::new();
    let state = dict(Some(state), &empty)?;
    let thread = dict(state.get("thread"), &empty)?;
    let thread_id = thread
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let stats = activity.as_mut().and_then(|a| a.read(thread_id));
    let model = dict(thread.get("model"), &empty)?;
    let model_name = truthy_str(model.get("display_name"))
        .or_else(|| truthy_str(model.get("id")))
        .or_else(|| {
            stats
                .as_ref()
                .map(|s| s.session.model.clone())
                .filter(|m| !m.is_empty())
        })
        .unwrap_or_else(|| "Codex".into());
    let usage = dict(thread.get("usage"), &empty)?;
    let context = dict(usage.get("context"), &empty)?;
    let used_raw = match context.get("used_tokens") {
        Some(v) => v.clone(),
        None => stats
            .as_ref()
            .and_then(|s| s.session.context)
            .map_or(Value::Null, |c| json!(c)),
    };
    let used = if truthy(&used_raw) {
        need_num(&used_raw)?
    } else {
        0.0
    };
    let mut percent = context
        .get("used_percentage")
        .filter(|v| !v.is_null())
        .map(need_num)
        .transpose()?;
    if percent.is_none()
        && let Some(window) = context.get("context_window_size").filter(|w| truthy(w))
    {
        percent = Some(100.0 * used / need_num(window)?);
    }
    let context_percent = match percent {
        Some(p) => format!("{p:.0}%"),
        None if used != 0.0 => "–".into(),
        None => "0%".into(),
    };

    // The snapshot provides live usage. Local rollouts also provide call and agent counts.
    let total = dict(usage.get("total"), &empty)?;
    let recorded = |label: &str| stats.as_ref().map_or(0, |s| s.session.usage.get(label)) as f64;
    let pick = |key: &str, fallback: f64| -> Result<f64, McpError> {
        match total.get(key) {
            Some(v) => need_num(v),
            None => Ok(fallback),
        }
    };
    let input_tokens = pick("total_input_tokens", recorded("input"))?;
    let cache_write = pick("cache_write_input_tokens", recorded("cache write"))?;
    let cache_read = pick("cache_read_input_tokens", recorded("cache read"))?;
    let new_input = pick(
        "other_input_tokens",
        (input_tokens - cache_write - cache_read).max(0.0),
    )?;
    let output = pick("output_tokens", recorded("output"))?;
    let reported_cost = dict(usage.get("cost"), &empty)?;
    let mut cost = reported_cost
        .get("total_cost_usd")
        .filter(|v| !v.is_null())
        .map(need_num)
        .transpose()?;
    let credits = reported_cost.get("total_credits").and_then(Value::as_f64);
    let quotas = codex_quotas(state);
    let tracked = activity
        .zip(thread_id)
        .map(|(a, id)| a.quota_windows.entry(id.to_string()).or_default());
    let override_plan = std::env::var("CCSTATS_PLAN")
        .ok()
        .as_deref()
        .and_then(Plan::parse);
    let openai = matches!(
        model.get("provider").and_then(Value::as_str),
        None | Some("openai")
    );
    let subscription = override_plan.map_or_else(
        || {
            openai
                && (quotas.iter().any(Option::is_some)
                    || credits.is_some()
                    || tracked.as_ref().is_some_and(|thread| thread.subscription))
        },
        |plan| plan == Plan::Subscription,
    );

    let mut tags = vec![model_name];
    if let Some(effort) = truthy_str(model.get("reasoning_level")) {
        tags.push(effort);
    }
    if let Some(tier) = truthy_str(model.get("service_tier"))
        .filter(|t| !matches!(t.as_str(), "normal" | "default" | "standard"))
    {
        tags.push(if tier == "priority" {
            "fast".into()
        } else {
            tier
        });
    }
    let mut header = vec![format!("[{}] context {context_percent}", tags.join(" · "))];
    if subscription {
        let window = tracked.map(|thread| {
            thread.subscription = true;
            &mut thread.window
        });
        header.extend(quota_header(quotas, window, util::now()));
    }

    let calls = stats.as_ref().map_or(0, |s| s.session.calls);
    let tools = stats.as_ref().map(|s| &s.session.tools);
    let agents = stats.as_ref().map_or(0, |s| s.subagents);
    let agent_tokens = h(stats.as_ref().map_or(0, |s| s.subagent_tokens) as f64);
    let mut fields = vec![h(used), format!("{calls} model calls")];
    if !subscription {
        fields.extend([
            format!("new input {}", h(new_input)),
            format!("cache write {}", h(cache_write)),
            format!("cache read {}", h(cache_read)),
            format!("output {}", h(output)),
        ]);
    }
    fields.push(format!("{} tool calls", tools.map_or(0, Counter::total)));
    if subscription {
        if let Some(tools) = tools.filter(|tools| !tools.is_empty()) {
            let top = tools
                .most_common(3)
                .into_iter()
                .map(|(name, count)| format!("{name} {count}×"))
                .collect::<Vec<_>>();
            fields.push(format!("top tools: {}", top.join(", ")));
        }
        if agents > 0 {
            let noun = if agents == 1 { "agent" } else { "agents" };
            fields.push(format!("{agents} {noun} ({agent_tokens} tokens)"));
        }
        if let Some(credits) = credits {
            fields.push(format!("{credits:.2} credits"));
        }
    } else {
        fields.push(format!("{agents} agents ({agent_tokens})"));
    }

    let mut cost_label = cost.map(|c| format!("~{}", money(Some(c))));
    if subscription {
        cost_label = cost_label.map(|label| format!("{label} estimated"));
    } else if cost.is_none() && used == 0.0 && input_tokens == 0.0 && output == 0.0 && calls == 0 {
        cost = Some(0.0);
        cost_label = Some(money(cost));
    } else if cost.is_none() {
        cost_label = Some("cost unavailable".into());
    }

    let sep = " · ";
    let mut children = vec![
        json!(format!("{}\n", header.join(" | "))),
        json!({"type": "bold", "children": ["context"]}),
        json!(format!(
            " {}{}",
            fields.join(sep),
            if cost_label.is_some() { sep } else { "" }
        )),
    ];
    if let Some(label) = cost_label {
        children.push(json!({"type": "text",
            "props": if cost.is_some() && !subscription { json!({"color": "green"}) } else { json!({}) },
            "children": [label]}));
    }

    let approval = dict(thread.get("approval"), &empty)?;
    let permissions = dict(thread.get("permissions"), &empty)?;
    let reviewer = approval.get("reviewer").and_then(Value::as_str);
    let policy = approval.get("policy").and_then(Value::as_str);
    if reviewer == Some("auto-review") && policy != Some("never") {
        children.extend([
            json!("\n"),
            json!({"type": "text", "props": {"color": "yellow", "weight": "bold"}, "children": ["▸▸ Approve for me"]}),
            json!(" (/permissions)"),
        ]);
    } else if let Some(mode) = truthy_str(permissions.get("display_name")) {
        children.push(json!(format!("\n▸▸ {mode} (/permissions)")));
    }
    Ok(json!({"type": "text", "children": children}))
}

/// Reads local rollouts off the MCP request path so footer polling stays responsive.
#[derive(Default)]
pub struct FooterActivity {
    quota_windows: HashMap<String, ThreadQuota>,
    pending: Option<mpsc::Receiver<Option<Activity>>>,
    requested: Option<String>,
    updated: Option<Instant>,
    latest: (Option<String>, Option<Activity>),
}

#[derive(Default)]
struct ThreadQuota {
    subscription: bool,
    window: Option<Window>,
}

impl FooterActivity {
    pub fn read(&mut self, thread_id: Option<&str>) -> Option<Activity> {
        let thread_id = thread_id?;
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(result) => {
                    self.latest = (self.requested.clone(), result);
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.latest = (self.requested.clone(), None);
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let now = Instant::now();
        let stale = self
            .updated
            .is_none_or(|u| now.duration_since(u) >= Duration::from_secs(2));
        if self.pending.is_none() && (self.requested.as_deref() != Some(thread_id) || stale) {
            self.requested = Some(thread_id.to_string());
            self.updated = Some(now);
            let (tx, rx) = mpsc::channel();
            let id = thread_id.to_string();
            std::thread::spawn(move || {
                let _ = tx.send(codex_thread_activity(Some(&id), true));
            });
            self.pending = Some(rx);
        }
        if self.latest.0.as_deref() == Some(thread_id) {
            self.latest.1.clone()
        } else {
            None
        }
    }
}

pub fn codex_mcp_response(
    method: &str,
    params: &Value,
    activity: Option<&mut FooterActivity>,
) -> Result<Value, McpError> {
    let resource = json!({"uri": CODEX_FOOTER_URI, "mimeType": "application/json"});
    let empty = Map::new();
    match method {
        "initialize" => {
            return Ok(
                json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}, "resources": {}},
                             "serverInfo": {"name": "ccstats", "version": "1.0"}}),
            );
        }
        "ping" => return Ok(json!({})),
        "tools/list" => {
            return Ok(
                json!({"tools": [{"name": "statusline", "title": "ccstats", "description": "Show live Codex token usage.",
                "inputSchema": {"type": "object", "properties": {}},
                "_meta": {"openai/ui": {"entrypoints": [{"type": "statusline", "resourceUri": CODEX_FOOTER_URI}]}}}]}),
            );
        }
        "tools/call" => {
            if params
                .as_object()
                .ok_or(McpError::Invalid)?
                .get("name")
                .and_then(Value::as_str)
                == Some("statusline")
            {
                return Ok(
                    json!({"content": [{"type": "text", "text": "Select ccstats in Codex /statusline."}]}),
                );
            }
        }
        "resources/list" => {
            let mut r = resource;
            r["name"] = json!("ccstats footer");
            return Ok(json!({"resources": [r]}));
        }
        "resources/templates/list" => return Ok(json!({"resourceTemplates": []})),
        "resources/read" => {
            let p = params.as_object().ok_or(McpError::Invalid)?;
            if p.get("uri").and_then(Value::as_str) == Some(CODEX_FOOTER_URI) {
                let meta = dict(p.get("_meta"), &empty)?;
                let state = meta
                    .get("com.openai/codex-statusline-state")
                    .filter(|s| truthy(s))
                    .cloned()
                    .unwrap_or(json!({}));
                let footer = codex_footer(&state, activity)?;
                let mut r = resource;
                r["text"] = json!(py::dumps(&footer, false));
                return Ok(json!({"contents": [r]}));
            }
        }
        _ => {}
    }
    Err(McpError::NotFound)
}

/// Handle one line of the stdio MCP stream. None means no reply (a notification).
pub fn handle_mcp_line(line: &str, activity: &mut FooterActivity) -> Option<String> {
    let mut reply = Map::new();
    reply.insert("jsonrpc".into(), json!("2.0"));
    reply.insert("id".into(), Value::Null);
    match serde_json::from_str::<Value>(line) {
        Err(_) => {
            reply.insert(
                "error".into(),
                json!({"code": -32700, "message": "Parse error"}),
            );
        }
        Ok(request) => {
            let method = get(&request, "method").and_then(Value::as_str);
            match (request.as_object(), method) {
                (Some(req), Some(method)) => {
                    let id = req.get("id")?;
                    reply.insert("id".into(), id.clone());
                    let params = req
                        .get("params")
                        .filter(|p| truthy(p))
                        .cloned()
                        .unwrap_or(json!({}));
                    match codex_mcp_response(method, &params, Some(activity)) {
                        Ok(result) => {
                            reply.insert("result".into(), result);
                        }
                        Err(McpError::NotFound) => {
                            reply.insert(
                                "error".into(),
                                json!({"code": -32601, "message": "Method or resource not found"}),
                            );
                        }
                        Err(McpError::Invalid) => {
                            reply.insert(
                                "error".into(),
                                json!({"code": -32602, "message": "Invalid parameters"}),
                            );
                        }
                    }
                }
                _ => {
                    reply.insert(
                        "error".into(),
                        json!({"code": -32600, "message": "Invalid request"}),
                    );
                }
            }
        }
    }
    Some(py::dumps(&Value::Object(reply), true))
}

pub fn codex_mcp() {
    use std::io::BufRead;
    let mut activity = FooterActivity::default();
    let stdin = std::io::stdin();
    let mut buf = Vec::new();
    let mut lock = stdin.lock();
    loop {
        buf.clear();
        match lock.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&buf);
        if let Some(reply) = handle_mcp_line(&line, &mut activity) {
            out(&reply);
            util::flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_keys() {
        let p = json!({"type": "function_call", "name": "exec_command"});
        assert_eq!(
            codex_tool_key(&p, &json!("{\"cmd\": \"git status\"}")),
            "exec_command: git status"
        );
        assert_eq!(codex_tool_key(&p, &json!("not json")), "exec_command");
        let p = json!({"type": "custom_tool_call", "name": "exec"});
        assert_eq!(
            codex_tool_key(
                &p,
                &json!(
                    "await tools.exec_command({}); tools.apply_patch ( x ); tools.other(); tools.mcp__srv__x()"
                )
            ),
            "exec: edit + mcp__srv__x + shell"
        );
        assert_eq!(
            codex_tool_key(&json!({"type": "web_search_call"}), &json!({})),
            "web_search_call"
        );
    }

    #[test]
    fn sizes() {
        assert_eq!(codex_size(&json!("abcdefgh")), 2);
        assert_eq!(
            codex_size(&json!([{"type": "input_image"}, {"text": "abcd"}, {"x": 1}])),
            1600 + 1 + 2
        );
        assert_eq!(codex_size(&Value::Null), 1);
    }

    #[test]
    fn mcp_protocol() {
        let mut act = FooterActivity::default();
        assert_eq!(
            handle_mcp_line(
                "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}",
                &mut act
            )
            .unwrap(),
            r#"{"jsonrpc": "2.0", "id": 1, "result": {}}"#
        );
        assert_eq!(
            handle_mcp_line(
                "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}",
                &mut act
            ),
            None
        );
        assert_eq!(
            handle_mcp_line("", &mut act).unwrap(),
            r#"{"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}}"#
        );
        assert_eq!(
            handle_mcp_line("[1]", &mut act).unwrap(),
            r#"{"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": "Invalid request"}}"#
        );
        assert_eq!(
            handle_mcp_line("{\"id\":\"a\",\"method\":\"nope\"}", &mut act).unwrap(),
            r#"{"jsonrpc": "2.0", "id": "a", "error": {"code": -32601, "message": "Method or resource not found"}}"#
        );
        assert_eq!(
            handle_mcp_line(
                "{\"id\":2,\"method\":\"tools/call\",\"params\":[1]}",
                &mut act
            )
            .unwrap(),
            r#"{"jsonrpc": "2.0", "id": 2, "error": {"code": -32602, "message": "Invalid parameters"}}"#
        );
    }

    #[test]
    fn footer_from_snapshot() {
        let state = json!({"thread": {"model": {"display_name": "gpt-x"}, "usage": {
            "context": {"used_tokens": 50000, "context_window_size": 200000},
            "total": {"total_input_tokens": 120000, "cache_read_input_tokens": 100000, "output_tokens": 3000},
            "cost": {"total_cost_usd": 1.234}}, "permissions": {"display_name": "Workspace"}}});
        let footer = codex_footer(&state, None).unwrap();
        assert_eq!(
            py::dumps(&footer, false),
            r#"{"type": "text", "children": ["[gpt-x] context 25%\n", {"type": "bold", "children": ["context"]}, " 50.0k · 0 model calls · new input 20.0k · cache write 0 · cache read 100.0k · output 3.0k · 0 tool calls · 0 agents (0) · ", {"type": "text", "props": {"color": "green"}, "children": ["~$1.23"]}, "\n▸▸ Workspace (/permissions)"]}"#
        );
        let empty = codex_footer(&json!({}), None).unwrap();
        assert!(py::dumps(&empty, false).contains("[Codex] context 0%"));
        assert_eq!(
            codex_footer(&json!({"thread": "x"}), None),
            Err(McpError::Invalid)
        );
    }

    #[test]
    fn quota_uses_window_length_and_ignores_other_buckets() {
        let state = json!({"account": {"rate_limits": [
            {"limit_id": "other", "primary_limit": {"used_percent": 99, "window_minutes": 300}},
            {"limit_id": "codex", "primary_limit": {"used_percent": 58, "window_minutes": 10080},
             "secondary_limit": {"used_percent": 86, "window_minutes": 300, "resets_at": 5830}}
        ]}});
        let quotas = codex_quotas(state.as_object().unwrap());
        assert_eq!(
            quota_header(quotas, None, 1000.0),
            ["5h limit 86%, resets in 1h20m", "7d limit 58%"]
        );
        assert_eq!(quota_header(quotas, None, 5830.0), ["7d limit 58%"]);
    }

    #[test]
    fn quota_share_and_pace_restart_at_the_next_window() {
        let mut baseline = None;
        let mut sample = |percent, reset, now| {
            quota_header(
                [
                    Some(Quota {
                        percent,
                        resets_at: Some(reset),
                    }),
                    None,
                ],
                Some(&mut baseline),
                now,
            )
        };
        assert_eq!(sample(20.0, 6000.0, 1000.0), ["5h limit 20%"]);
        assert_eq!(
            sample(42.0, 6000.0, 1600.0),
            ["5h limit 42% (this session ~22%), full in ~26m at this pace",]
        );
        assert_eq!(sample(5.0, 24000.0, 6100.0), ["5h limit 5%"]);
        assert_eq!(
            sample(6.0, 24000.0, 6200.0),
            ["5h limit 6% (this session ~1%)"]
        );
    }
}
