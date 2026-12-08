//! Claude Code transcripts (~/.claude/projects/*/*.jsonl) and the session report shared with pi.

use crate::cli::ReportArgs;
use crate::prices;
use crate::py::{self, get, get_str, get_truthy, truthy, truthy_opt};
use crate::skills::{self, SkillLoad};
use crate::util::{
    self, Counter, bar, bold, clip_left, cyan, dim, est, green, h, magenta, money, out, pct4,
    reset, table, title, yellow,
};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::OnceLock;

const SKIP_SEG: &[&str] = &[
    "cd", "export", "source", "set", "echo", "unset", "mkdir", "true", ":",
];
const PREFIX: &[&str] = &["rtk", "bypass", "time", "env", "sudo", "nohup", "command"];
const RUNNERS: &[&str] = &[
    "python", "python3", "bash", "sh", "zsh", "node", "npx", "uv", "uvx", "bunx",
];
const SUBCMD: &[&str] = &[
    "kubectl", "git", "twg", "gh", "helm", "docker", "mkdocs", "jq", "curl",
];

/// Token usage of one model call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Usage {
    pub inp: i64,
    pub cw: i64,
    pub cr: i64,
    pub out: i64,
    pub model: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tok {
    pub inp: i64,
    pub cw: i64,
    pub cr: i64,
    pub out: i64,
}

impl Tok {
    fn add(&mut self, o: &Tok) {
        self.inp += o.inp;
        self.cw += o.cw;
        self.cr += o.cr;
        self.out += o.out;
    }
    pub fn sum(&self) -> i64 {
        self.inp + self.cw + self.cr + self.out
    }
}

/// One session (or subagent) in the shape the report and detail tables use.
#[derive(Debug, Clone, Default)]
pub struct Stats {
    pub id: String,
    pub project: String,
    pub title: Option<String>,
    pub first: Option<String>,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub usage: IndexMap<String, Usage>,
    pub ntools: i64,
    pub tools: Counter,
    pub tool_tok: Counter,
    pub tool_carry: Counter,
    pub ctx: Counter,
    pub ctx_carry: Counter,
    pub plugins_avail: BTreeSet<String>,
    pub plugins_used: BTreeSet<String>,
    /// Skill bodies loaded into context, in order, with their version hash.
    pub skill_loads: Vec<SkillLoad>,
    /// When each model call started (parallel to `usage`), for per-turn measurements.
    pub call_ts: Vec<f64>,
    /// Real user prompts: (time, whether it was an interruption). They end a turn.
    pub prompts: Vec<(f64, bool)>,
    /// When each tool call was made, and when a tool result came back as an error.
    pub tool_ts: Vec<f64>,
    pub error_ts: Vec<f64>,
    pub agents: Vec<Stats>,
    pub cost: f64,
    pub unpriced: i64,
    pub u: Tok,
    pub au: Tok,
}

/// A context or tool load: (API call index, is_ctx, key, tokens).
pub type Load = (usize, bool, String, i64);

/// Spread loads over the calls after them (what it costs to keep them in context).
pub fn apply_loads(s: &mut Stats, loads: &[Load]) {
    let total = s.usage.len();
    for (i, is_ctx, key, k) in loads {
        let carry = k * total.saturating_sub(*i) as i64;
        if *is_ctx {
            s.ctx_carry.add(key, carry);
            s.ctx.add(key, *k);
        } else {
            s.tool_carry.add(key, carry);
        }
    }
}

/// Estimated tokens of a tool result; images count ~1.6k each, not their base64 size.
pub fn rsize(c: &Value) -> i64 {
    if let Value::Array(items) = c {
        return items
            .iter()
            .map(|x| {
                if get(x, "type").and_then(Value::as_str) == Some("image") {
                    1600
                } else {
                    rsize(x)
                }
            })
            .sum();
    }
    est(py::dumps_len(c))
}

/// Short signature of a shell command, e.g. 'mmdc', 'python3 check_docs.py', 'kubectl get'.
pub fn sig(cmd: &str) -> String {
    static SPLIT: OnceLock<Regex> = OnceLock::new();
    static ASSIGN: OnceLock<Regex> = OnceLock::new();
    let split = SPLIT.get_or_init(|| Regex::new(r"&&|\|\||;|\||\n").expect("valid regex"));
    let assign =
        ASSIGN.get_or_init(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*=").expect("valid regex"));
    for part in split.split(cmd) {
        let mut w = py::split_ws(py::strip(part));
        while let Some(first) = w.first() {
            if PREFIX.contains(first) || assign.is_match(first) {
                w.remove(0);
            } else {
                break;
            }
        }
        let Some(first) = w.first() else { continue };
        if SKIP_SEG.contains(first) || first.starts_with('#') {
            continue;
        }
        let name = py::basename(first);
        let rest: Vec<&&str> = w[1..].iter().filter(|x| !x.starts_with('-')).collect();
        if (RUNNERS.contains(&name) || SUBCMD.contains(&name)) && !rest.is_empty() {
            return py::take_chars(&format!("{name} {}", py::basename(rest[0])), 40);
        }
        return py::take_chars(name, 40);
    }
    "?".into()
}

/// Bash calls are grouped by sig(), Skill/Agent by their name.
pub fn tool_key(name: &str, inp: &Value) -> String {
    match name {
        "Bash" => {
            let cmd = get(inp, "command").and_then(Value::as_str).unwrap_or("");
            format!("Bash: {}", sig(cmd))
        }
        "Skill" => format!(
            "Skill: {}",
            get(inp, "skill").map(py::py_str).unwrap_or_default()
        ),
        "Agent" => format!(
            "Agent: {}",
            get_truthy(inp, "subagent_type")
                .map(py::py_str)
                .unwrap_or_else(|| "general-purpose".into())
        ),
        _ => name.to_string(),
    }
}

fn ctx_dirs() -> [String; 2] {
    let home = util::home();
    [util::join(&home, ".claude"), util::join(&home, ".agents")]
}

fn tilde(p: &str) -> String {
    p.replace(&util::home(), "~")
}

fn usage_of(u: &Value, model: &Value) -> Usage {
    Usage {
        inp: py::get_int(u, "input_tokens"),
        cw: py::get_int(u, "cache_creation_input_tokens"),
        cr: py::get_int(u, "cache_read_input_tokens"),
        out: py::get_int(u, "output_tokens"),
        model: if truthy(model) {
            py::py_str(model)
        } else {
            String::new()
        },
    }
}

/// The text of a real user prompt: not a meta message, a tool result or a `<command>` wrapper.
fn prompt_text<'a>(r: &Value, c: Option<&'a Value>) -> Option<&'a str> {
    if truthy_opt(get(r, "isMeta")) {
        return None;
    }
    let text = match c? {
        Value::String(t) => t.as_str(),
        Value::Array(blocks) => blocks.iter().find_map(|b| {
            (get(b, "type").and_then(Value::as_str) == Some("text"))
                .then(|| get(b, "text").and_then(Value::as_str))
                .flatten()
        })?,
        _ => return None,
    };
    (!py::lstrip(text).starts_with('<')).then_some(text)
}

type SkillCalls = IndexMap<String, (String, String, Option<String>)>;

/// The Skill call an isMeta message belongs to, by its sourceToolUseID.
fn skill_call_of<'a>(
    r: &Value,
    calls: &'a SkillCalls,
) -> Option<&'a (String, String, Option<String>)> {
    let id = get_truthy(r, "sourceToolUseID")?;
    calls.get(&py::value_key(Some(id)))
}

/// Record a skill body and return the tool key to file its context load under.
///
/// The body is matched to its Skill call by sourceToolUseID. Older transcripts have no such
/// field: then the most recent Skill call is used, as before. Matching by id keeps two Skill
/// calls in one model response apart, which the fallback cannot.
fn skill_body(
    r: &Value,
    last_skill: &mut Option<String>,
    calls: &mut SkillCalls,
    text: &str,
    ts: f64,
    s: &mut Stats,
) -> Option<String> {
    // A matched call is used up, so a body split over several text blocks counts once.
    let matched = get_truthy(r, "sourceToolUseID")
        .and_then(|id| calls.shift_remove(&py::value_key(Some(id))));
    let (key, name, args) = match matched {
        Some((key, name, args)) => {
            if last_skill.as_deref() == Some(key.as_str()) {
                last_skill.take();
            }
            (key, name, args)
        }
        None => {
            let key = last_skill.take()?;
            let name = key.strip_prefix("Skill: ").unwrap_or(&key).to_string();
            (key, name, None)
        }
    };
    let body = skills::normalise(text, args.as_deref());
    s.skill_loads.push(SkillLoad {
        name,
        hash: skills::hash(&body),
        call: s.usage.len(),
        tokens: est(text.chars().count()),
        ts,
        body,
    });
    Some(key)
}

/// Parse one Claude Code transcript (and its subagents) from `since` (epoch seconds) on.
pub fn parse(path: &str, since: f64) -> Stats {
    let mut s = Stats::default();
    let mut id2tool: IndexMap<String, (String, Value)> = IndexMap::new();
    let mut loads: Vec<Load> = Vec::new();
    let mut last_skill: Option<String> = None;
    // Skill call id -> (tool key, skill name, args). The isMeta message that carries the body
    // names its call in sourceToolUseID; last_skill is the fallback for transcripts without it.
    let mut skill_calls: IndexMap<String, (String, String, Option<String>)> = IndexMap::new();
    let dirs = ctx_dirs();
    let empty = Value::Object(Default::default());
    if let Ok(text) = util::read_lossy(std::path::Path::new(path)) {
        for line in util::text_lines(&text) {
            let Ok(r) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if !r.is_object() {
                continue;
            }
            let t = get(&r, "type").and_then(Value::as_str).unwrap_or("");
            if t == "ai-title" || t == "custom-title" {
                if let Some(v) = get_truthy(&r, "customTitle").or(get_truthy(&r, "aiTitle")) {
                    s.title = Some(py::py_str(v));
                }
                continue;
            }
            let Some(tt) = util::ts(get(&r, "timestamp")) else {
                continue;
            };
            if tt < since {
                continue;
            }
            if s.start.is_none_or(|x| x == 0.0) {
                s.start = Some(tt);
            }
            s.end = Some(tt);
            let m = get_truthy(&r, "message").unwrap_or(&empty);
            match t {
                "assistant" => {
                    if let (Some(u), Some(id)) = (get_truthy(m, "usage"), get_truthy(m, "id"))
                        && u.is_object()
                    {
                        let model = get(m, "model").unwrap_or(&Value::Null);
                        if s.usage
                            .insert(py::value_key(Some(id)), usage_of(u, model))
                            .is_none()
                        {
                            s.call_ts.push(tt);
                        }
                    }
                    let content = get_truthy(m, "content").and_then(Value::as_array);
                    for b in content.into_iter().flatten() {
                        if get(b, "type").and_then(Value::as_str) != Some("tool_use") {
                            continue;
                        }
                        let n = get(b, "name").map_or_else(|| "?".to_string(), py::py_str);
                        let inp = get_truthy(b, "input").unwrap_or(&empty).clone();
                        let key = tool_key(&n, &inp);
                        if n == "Skill" {
                            last_skill = Some(key.clone());
                            skill_calls.insert(
                                py::value_key(get(b, "id")),
                                (
                                    key.clone(),
                                    get(&inp, "skill").map(py::py_str).unwrap_or_default(),
                                    get(&inp, "args").and_then(Value::as_str).map(String::from),
                                ),
                            );
                            if let Some((_, rest)) = key.split_once(": ") {
                                s.plugins_used
                                    .insert(rest.split(':').next().unwrap_or("").to_string());
                            }
                        } else if n.starts_with("mcp__") {
                            let server = n.split("__").nth(1).unwrap_or("");
                            s.plugins_used.insert(format!("mcp:{server}"));
                        }
                        s.ntools += 1;
                        s.tool_ts.push(tt);
                        s.tools.add(&key, 1);
                        let k = est(py::dumps_len(&inp));
                        s.tool_tok.add(&key, k);
                        loads.push((s.usage.len(), false, key.clone(), k));
                        id2tool.insert(py::value_key(get(b, "id")), (key, inp));
                    }
                }
                "user" => {
                    let c = get(m, "content");
                    if let Some(text) = prompt_text(&r, c) {
                        s.prompts
                            .push((tt, text.starts_with("[Request interrupted by user")));
                    }
                    if let Some(Value::String(c)) = c {
                        if s.first.is_none() && !py::lstrip(c).starts_with('<') {
                            s.first = Some(c.clone());
                        }
                        if truthy_opt(get(&r, "isMeta"))
                            && let Some(skill) =
                                skill_body(&r, &mut last_skill, &mut skill_calls, c, tt, &mut s)
                        {
                            loads.push((s.usage.len(), true, skill, est(c.chars().count())));
                        }
                        continue;
                    }
                    let blocks = c.filter(|v| truthy(v)).and_then(Value::as_array);
                    for b in blocks.into_iter().flatten() {
                        if !b.is_object() {
                            continue;
                        }
                        let bt = get(b, "type").and_then(Value::as_str);
                        if bt == Some("tool_result") {
                            let (key, inp) = id2tool
                                .get(&py::value_key(get(b, "tool_use_id")))
                                .cloned()
                                .unwrap_or_else(|| ("?".into(), empty.clone()));
                            let default = Value::String(String::new());
                            let k = rsize(get(b, "content").unwrap_or(&default));
                            if truthy_opt(get(b, "is_error")) {
                                s.error_ts.push(tt);
                            }
                            s.tool_tok.add(&key, k);
                            loads.push((s.usage.len(), false, key.clone(), k));
                            let fp = if key == "Read" {
                                get(&inp, "file_path").and_then(Value::as_str).unwrap_or("")
                            } else {
                                ""
                            };
                            if dirs.iter().any(|d| fp.starts_with(d.as_str())) {
                                loads.push((s.usage.len(), true, format!("Read {}", tilde(fp)), k));
                            }
                        } else if bt == Some("text")
                            && truthy_opt(get(&r, "isMeta"))
                            && (last_skill.is_some() || skill_call_of(&r, &skill_calls).is_some())
                        {
                            let text = get(b, "text").and_then(Value::as_str).unwrap_or("");
                            let len = get(b, "text").map_or(0, py::py_len);
                            let skill =
                                skill_body(&r, &mut last_skill, &mut skill_calls, text, tt, &mut s)
                                    .unwrap_or_default();
                            loads.push((s.usage.len(), true, skill, est(len)));
                        } else if bt == Some("text")
                            && s.first.is_none()
                            && let Some(Value::String(text)) = get(b, "text")
                            && !text.starts_with('<')
                        {
                            s.first = Some(text.clone());
                        }
                    }
                }
                "attachment" => {
                    let a = get_truthy(&r, "attachment").unwrap_or(&empty);
                    let i = s.usage.len();
                    let len_of =
                        |v: &Value, key: &str| est(get_truthy(v, key).map_or(0, py::py_len));
                    match get(a, "type").and_then(Value::as_str) {
                        Some("instructions") => {
                            let files = get_truthy(a, "files").and_then(Value::as_array);
                            for f in files.into_iter().flatten() {
                                let path =
                                    get_truthy(f, "path").map_or_else(|| "?".into(), py::py_str);
                                loads.push((i, true, tilde(&path), len_of(f, "content")));
                            }
                        }
                        Some("nested_memory") => {
                            let path = get_truthy(a, "path").map_or_else(|| "?".into(), py::py_str);
                            loads.push((i, true, tilde(&path), len_of(a, "content")));
                        }
                        Some("skill_listing") => {
                            loads.push((
                                i,
                                true,
                                "(skill list: names + descriptions)".into(),
                                len_of(a, "content"),
                            ));
                            let names = get_truthy(a, "names").and_then(Value::as_array);
                            for nm in names.into_iter().flatten().filter_map(Value::as_str) {
                                if let Some((plugin, _)) = nm.split_once(':') {
                                    s.plugins_avail.insert(plugin.to_string());
                                }
                            }
                        }
                        Some("mcp_instructions_delta") => {
                            let blocks = get_truthy(a, "addedBlocks")
                                .cloned()
                                .unwrap_or(Value::String(String::new()));
                            loads.push((
                                i,
                                true,
                                "(MCP instructions)".into(),
                                est(py::dumps_len(&blocks)),
                            ));
                        }
                        Some("hook_success") => {
                            let name = get_str(a, "hookName");
                            let body = get_truthy(a, "content").or(get_truthy(a, "stdout"));
                            loads.push((
                                i,
                                true,
                                format!("(hook output) {name}"),
                                est(body.map_or(0, py::py_len)),
                            ));
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
    apply_loads(&mut s, &loads);
    let sub = format!("{}/subagents", py::drop_last_chars(path, 6));
    let mut files = util::glob_suffix(&sub, ".jsonl");
    files.sort();
    for f in files {
        let mut a = parse(&f, since);
        if a.usage.is_empty() {
            continue;
        }
        a.id = py::drop_last_chars(py::basename(&f), 6);
        let meta_path = format!("{}.meta.json", py::drop_last_chars(&f, 6));
        if let Some(meta) = std::fs::read(&meta_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .filter(Value::is_object)
        {
            let field = |k: &str, d: &str| get(&meta, k).map_or_else(|| d.to_string(), py::py_str);
            a.title = Some(format!(
                "[{}/{}] {}",
                field("agentType", "?"),
                field("model", ""),
                field("description", "")
            ));
        }
        s.agents.push(a);
    }
    s
}

pub fn tok(s: &Stats) -> Tok {
    let mut t = Tok::default();
    for u in s.usage.values() {
        t.add(&Tok {
            inp: u.inp,
            cw: u.cw,
            cr: u.cr,
            out: u.out,
        });
    }
    t
}

pub fn agents_total(s: &Stats) -> Tok {
    let mut t = Tok::default();
    for a in &s.agents {
        t.add(&tok(a));
        t.add(&agents_total(a));
    }
    t
}

/// (dollars, calls with no price) for rows of usage.
pub fn usage_cost<'a>(rows: impl IntoIterator<Item = &'a Usage>) -> (f64, i64) {
    let mut total = 0.0;
    let mut unpriced = 0;
    for u in rows {
        match prices::entry_cost(
            &u.model,
            u.inp as f64,
            u.cw as f64,
            u.cr as f64,
            u.out as f64,
        ) {
            Some(c) => total += c,
            None => unpriced += 1,
        }
    }
    (total, unpriced)
}

pub fn session_cost(s: &Stats) -> (f64, i64) {
    let (mut c, mut n) = usage_cost(s.usage.values());
    for a in &s.agents {
        let (c2, n2) = session_cost(a);
        c += c2;
        n += n2;
    }
    (c, n)
}

pub fn since_and_span(a: &ReportArgs) -> (f64, String) {
    match a.hours.filter(|h| *h != 0.0) {
        Some(hours) => (
            util::now() - hours * 3600.0,
            format!("{} h", py::format_g(hours)),
        ),
        None => (
            util::now() - a.days * 86400.0,
            format!("{} d", py::format_g(a.days)),
        ),
    }
}

pub fn report(a: &ReportArgs) {
    let (since, span) = since_and_span(a);
    let root = util::join(&util::join(&util::home(), ".claude"), "projects");
    let mut files: Vec<String> = util::glob_two_level(&root, ".jsonl")
        .into_iter()
        .filter(|f| util::mtime(std::path::Path::new(f)).is_some_and(|m| m >= since))
        .collect();
    if let Some(prefix) = a.session.as_deref().filter(|s| !s.is_empty()) {
        files.retain(|f| py::basename(f).starts_with(prefix));
    }
    let mut sessions = Vec::new();
    for f in files {
        let mut s = parse(&f, since);
        if s.usage.is_empty() {
            continue;
        }
        s.id = py::drop_last_chars(py::basename(&f), 6);
        let parent = f.rsplit_once('/').map_or("", |(d, _)| d);
        s.project = py::basename(parent).to_string();
        s.u = tok(&s);
        s.au = agents_total(&s);
        (s.cost, s.unpriced) = session_cost(&s);
        sessions.push(s);
    }
    show_sessions(sessions, a, &span, "", "");
}

/// Print the session table for any source. `source` labels the header; `flag` is the
/// --source part of the hint.
pub fn show_sessions(
    mut sessions: Vec<Stats>,
    a: &ReportArgs,
    span: &str,
    source: &str,
    flag: &str,
) {
    sessions.sort_by(|x, y| {
        y.cost
            .partial_cmp(&x.cost)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut grand = Tok::default();
    for s in &sessions {
        grand.add(&s.u);
        grand.add(&s.au);
    }
    let gcost = py::fsum(sessions.iter().map(|s| s.cost));
    let gcalls: i64 = sessions
        .iter()
        .map(|s| (s.usage.len() + s.agents.iter().map(|a| a.usage.len()).sum::<usize>()) as i64)
        .sum();
    let gtools: i64 = sessions
        .iter()
        .map(|s| s.ntools + s.agents.iter().map(|a| a.ntools).sum::<i64>())
        .sum();
    let unpriced: i64 = sessions.iter().map(|s| s.unpriced).sum();

    out(&format!(
        "{}ccstats{}  {}{source}last {span} · {} sessions · costs are estimates{}\n",
        bold(),
        reset(),
        dim(),
        sessions.len(),
        reset()
    ));
    let cards = [
        (
            "COST",
            format!("{}{}{}{}", green(), bold(), money(Some(gcost)), reset()),
        ),
        ("INPUT", h(grand.inp as f64)),
        ("CACHE WRITE", h(grand.cw as f64)),
        ("CACHE READ", h(grand.cr as f64)),
        ("OUTPUT", h(grand.out as f64)),
        ("MODEL CALLS", py::commas(gcalls)),
        ("TOOL CALLS", py::commas(gtools)),
    ];
    let cards: Vec<String> = cards
        .iter()
        .map(|(k, v)| format!("{}{k}{} {v}", dim(), reset()))
        .collect();
    out(&format!("{}\n", cards.join("   ")));

    let mut rows = Vec::new();
    for s in &sessions {
        let share = if gcost != 0.0 { s.cost / gcost } else { 0.0 };
        let colour = if share > 0.3 { yellow() } else { cyan() };
        rows.push(vec![
            title(s.title.as_deref(), s.first.as_deref(), 36),
            money(Some(s.cost)),
            bar(share, 10, Some(colour)),
            pct4(share),
            s.usage.len().to_string(),
            s.ntools.to_string(),
            h(s.u.cr as f64),
            h(s.u.out as f64),
            format!("{}{}{}", dim(), s.id, reset()),
        ]);
        for ag in &s.agents {
            let (ac, _) = session_cost(ag);
            let ash = if gcost != 0.0 { ac / gcost } else { 0.0 };
            let d = |x: String| format!("{}{x}{}", dim(), reset());
            let t = tok(ag);
            rows.push(vec![
                d(format!(
                    "  ↳ {}",
                    title(ag.title.as_deref(), ag.first.as_deref(), 33)
                )),
                d(money(Some(ac))),
                bar(ash, 10, Some(dim())),
                d(pct4(ash)),
                d(ag.usage.len().to_string()),
                d(ag.ntools.to_string()),
                d(h(t.cr as f64)),
                d(h(t.out as f64)),
                String::new(),
            ]);
        }
    }
    table(
        &[
            "SESSION",
            "COST",
            "SHARE",
            "",
            "CALLS",
            "TOOLS",
            "CACHE READ",
            "OUTPUT",
            "ID",
        ],
        &rows,
        "lrlrrrrrl",
    );
    if unpriced != 0 {
        out(&format!(
            "\n{}{unpriced} calls use a model with no price in ccstats-prices.toml and are left out of the cost.{}",
            dim(),
            reset()
        ));
    }
    let stale = prices::prices_age_days();
    if stale.is_none_or(|d| d > 60) {
        let age = stale.map_or_else(|| "missing".to_string(), |d| format!("{d} days old"));
        out(&format!(
            "{}price table: last_verified is {age} - check ccstats-prices.toml against the Claude pricing page.{}",
            dim(),
            reset()
        ));
    }
    out(&format!(
        "{}details: ccstats{flag} --session <id-or-prefix> · tool and context breakdown per session{}",
        dim(),
        reset()
    ));
    for s in py::slice_head(&sessions, a.top) {
        detail(s, a);
    }
}

fn detail(s: &Stats, a: &ReportArgs) {
    out("\n");
    out(&format!(
        "{}{}{}  {}{}{}",
        bold(),
        title(s.title.as_deref(), s.first.as_deref(), 80),
        reset(),
        dim(),
        s.id,
        reset()
    ));
    out(&format!(
        "{d}project{r} {}   {d}cost{r} {}{}{r} (est.)   {d}subagents{r} {} ({} tokens)",
        s.project,
        green(),
        money(Some(s.cost)),
        s.agents.len(),
        h(agents_total(s).sum() as f64),
        d = dim(),
        r = reset()
    ));
    if let Some(live) = crate::live::line(&s.id) {
        out(&live);
    }
    let join = |set: &BTreeSet<String>| {
        if set.is_empty() {
            "-".to_string()
        } else {
            set.iter().cloned().collect::<Vec<_>>().join(", ")
        }
    };
    out(&format!(
        "{}plugins available{} {}",
        dim(),
        reset(),
        join(&s.plugins_avail)
    ));
    out(&format!(
        "{}plugins / MCP used{} {}\n",
        dim(),
        reset(),
        join(&s.plugins_used)
    ));
    detail_tables(s, a);
}

/// How many model calls a load rode along for, on average: RE-READ = LOADED × this.
fn times(carry: i64, loaded: i64) -> String {
    if loaded > 0 {
        format!("×{}", py::commas(carry / loaded))
    } else {
        "-".into()
    }
}

pub fn detail_tables(s: &Stats, a: &ReportArgs) {
    out(&format!(
        "{}Context loaded{}  {}loaded once, then re-read on every model call after it{}",
        bold(),
        reset(),
        dim(),
        reset()
    ));
    let top_ctx = s.ctx_carry.most_common(a.rows);
    let peak = top_ctx
        .iter()
        .map(|(_, v)| *v)
        .max()
        .filter(|v| *v != 0)
        .unwrap_or(1);
    let rows: Vec<Vec<String>> = top_ctx
        .iter()
        .map(|(k, v)| {
            vec![
                clip_left(k, 60),
                h(s.ctx.get(k) as f64),
                times(*v, s.ctx.get(k)),
                h(*v as f64),
                bar(*v as f64 / peak as f64, 12, Some(magenta())),
            ]
        })
        .collect();
    table(
        &["SOURCE", "LOADED~", "× CALLS", "RE-READ~", ""],
        &rows,
        "lrrrl",
    );

    out(&format!("\n{}Tools{}", bold(), reset()));
    let top_t = s.tools.most_common(a.rows);
    let peak = top_t.iter().map(|(_, v)| *v).max().unwrap_or(1);
    let rows: Vec<Vec<String>> = top_t
        .iter()
        .map(|(k, v)| {
            vec![
                py::take_chars(k, 44),
                py::commas(*v),
                h(s.tool_tok.get(k) as f64),
                h(s.tool_carry.get(k) as f64),
                bar(*v as f64 / peak as f64, 12, None),
            ]
        })
        .collect();
    table(&["TOOL", "CALLS", "IO~", "RE-READ~", ""], &rows, "lrrrl");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn command_signatures() {
        assert_eq!(
            sig("cd /x && python3 tools/check_docs.py --fix"),
            "python3 check_docs.py"
        );
        assert_eq!(sig("FOO=1 rtk git -C . status"), "git .");
        assert_eq!(sig("kubectl get pods | grep x"), "kubectl get");
        assert_eq!(sig("# comment\nmmdc -i a"), "mmdc");
        assert_eq!(sig("echo hi; true"), "?");
        assert_eq!(sig(""), "?");
        assert_eq!(sig("/usr/bin/ls -la"), "ls");
    }

    #[test]
    fn tool_keys() {
        assert_eq!(
            tool_key("Bash", &json!({"command": "git status"})),
            "Bash: git status"
        );
        assert_eq!(tool_key("Skill", &json!({"skill": "pdf"})), "Skill: pdf");
        assert_eq!(tool_key("Agent", &json!({})), "Agent: general-purpose");
        assert_eq!(tool_key("Read", &json!({})), "Read");
    }

    #[test]
    fn result_sizes() {
        assert_eq!(rsize(&json!("abcdefgh")), 2); // "\"abcdefgh\"" is 10 chars
        assert_eq!(
            rsize(&json!([{"type": "image", "source": "x"}, "abcdefgh"])),
            1602
        );
    }

    #[test]
    fn parses_a_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let lines = [
            json!({"type": "ai-title", "aiTitle": "Fix the build"}),
            json!({"type": "user", "timestamp": "2026-01-01T10:00:00Z", "message": {"content": "hello"}}),
            json!({"type": "assistant", "timestamp": "2026-01-01T10:00:01Z", "message": {"id": "m1", "model": "claude-opus-4-5",
                "usage": {"input_tokens": 10, "cache_creation_input_tokens": 100, "cache_read_input_tokens": 1000, "output_tokens": 5},
                "content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "git status"}}]}}),
            json!({"type": "assistant", "timestamp": "2026-01-01T10:00:01Z", "message": {"id": "m1", "model": "claude-opus-4-5",
                "usage": {"input_tokens": 10, "cache_creation_input_tokens": 100, "cache_read_input_tokens": 1000, "output_tokens": 7}}}),
            json!({"type": "user", "timestamp": "2026-01-01T10:00:02Z", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "x".repeat(398)}]}}),
            json!({"type": "assistant", "timestamp": "2026-01-01T10:00:03Z", "message": {"id": "m2", "model": "unknown-model",
                "usage": {"input_tokens": 1, "output_tokens": 1}}}),
        ];
        let body: String = lines.iter().map(|l| format!("{l}\nnot json\n")).collect();
        std::fs::write(&path, body).unwrap();
        let s = parse(path.to_str().unwrap(), 0.0);
        assert_eq!(s.title.as_deref(), Some("Fix the build"));
        assert_eq!(s.first.as_deref(), Some("hello"));
        assert_eq!(s.usage.len(), 2);
        assert_eq!(s.usage["m1"].out, 7); // last write wins
        assert_eq!(s.tools.get("Bash: git status"), 1);
        // input {"command": "git status"} is 25 chars -> 6; result is 400 chars -> 100
        assert_eq!(s.tool_tok.get("Bash: git status"), 106);
        // the call and its result both come after the first call (index 1) of 2 calls
        assert_eq!(s.tool_carry.get("Bash: git status"), 6 + 100);
        let (_, unpriced) = session_cost(&s);
        assert_eq!(unpriced, 1);
        // a later window drops everything
        assert!(parse(path.to_str().unwrap(), 4e9).usage.is_empty());
    }

    fn parse_lines(lines: &[Value]) -> Stats {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, body).unwrap();
        parse(path.to_str().unwrap(), 0.0)
    }

    fn skill_use(id: &str, skill: &str) -> Value {
        json!({"type": "tool_use", "id": id, "name": "Skill", "input": {"skill": skill}})
    }

    fn skill_text(ts: &str, source: Option<&str>, text: &str) -> Value {
        let mut r = json!({"type": "user", "timestamp": ts, "isMeta": true,
            "message": {"content": [{"type": "text", "text": text}]}});
        if let Some(id) = source {
            r["sourceToolUseID"] = json!(id);
        }
        r
    }

    #[test]
    fn skill_bodies_match_their_call_by_source_tool_use_id() {
        // Two Skill calls in one response. The bodies arrive in the opposite order.
        let s = parse_lines(&[
            json!({"type": "assistant", "timestamp": "2026-01-01T10:00:00Z", "message": {"id": "m1", "model": "x",
                "usage": {"input_tokens": 1, "output_tokens": 1},
                "content": [skill_use("a", "pdf"), skill_use("b", "dataviz")]}}),
            skill_text(
                "2026-01-01T10:00:01Z",
                Some("b"),
                "Base directory for this skill: /tmp/x/dataviz\n\n# Dataviz\n\nCharts.",
            ),
            skill_text(
                "2026-01-01T10:00:02Z",
                Some("a"),
                "Base directory for this skill: /tmp/x/pdf\n\n# PDF\n\nPages.",
            ),
        ]);
        let got: Vec<(&str, &str)> = s
            .skill_loads
            .iter()
            .map(|l| (l.name.as_str(), l.body.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("dataviz", "# Dataviz\n\nCharts."),
                ("pdf", "# PDF\n\nPages.")
            ]
        );
        assert_eq!(s.skill_loads[0].hash, skills::hash("# Dataviz\n\nCharts."));
        assert_eq!(s.skill_loads[0].call, 1);
        // Both bodies are counted as context, each under its own skill.
        assert!(s.ctx.get("Skill: pdf") > 0);
        assert!(s.ctx.get("Skill: dataviz") > 0);
    }

    #[test]
    fn skill_bodies_without_source_id_fall_back_to_the_last_call() {
        let s = parse_lines(&[
            json!({"type": "assistant", "timestamp": "2026-01-01T10:00:00Z", "message": {"id": "m1", "model": "x",
                "usage": {"input_tokens": 1, "output_tokens": 1}, "content": [skill_use("a", "pdf")]}}),
            skill_text("2026-01-01T10:00:01Z", None, "# PDF\n\nPages."),
            // A second isMeta message with no pending call is not a skill load.
            skill_text("2026-01-01T10:00:02Z", None, "something else"),
        ]);
        assert_eq!(s.skill_loads.len(), 1);
        assert_eq!(s.skill_loads[0].name, "pdf");
    }
}
