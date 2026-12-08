//! Skill versions: which text a skill put into context, identified by a hash of that text.
//!
//! Claude Code writes a digest per skill in the `skill_listing` attachment, but it covers the
//! listing entry (name and description), not the body: editing only a SKILL.md body leaves it
//! unchanged. So ccstats hashes the body the model actually received, from the `isMeta` user
//! message that follows a Skill call. See docs/skill-versions.md.

use crate::claude::{self, Stats, Usage};
use crate::util::{self, bold, dim, money, out, reset, yellow};
use clap::Parser;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

/// Hex characters of the SHA-256 kept as the version id. 12 is enough to tell versions apart
/// on one machine and short enough to show in a status line.
pub const HASH_LEN: usize = 12;

/// One skill load: what was loaded, when, and how big it was.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkillLoad {
    /// The skill name as the Skill call gave it, e.g. `dataviz` or `anthropic-skills:docx`.
    pub name: String,
    /// The version id: the first HASH_LEN hex characters of the SHA-256 of the normalised body.
    pub hash: String,
    /// The number of model calls before the load: the load rides along on calls from here on.
    pub call: usize,
    /// Estimated tokens of the body.
    pub tokens: i64,
    /// Epoch seconds of the load.
    pub ts: f64,
    /// The normalised body, kept so the report can store it by hash and diff versions.
    pub body: String,
}

/// The body without what changes between runs of the same skill text.
///
/// - The first line, `Base directory for this skill: <path>`, holds a temporary directory and,
///   for bundled skills, the Claude Code version. The same text would hash differently per run.
/// - A trailing `ARGUMENTS: <args>` block is the call's input, not the skill.
/// - Trailing whitespace.
pub fn normalise(text: &str, args: Option<&str>) -> String {
    let mut body = text;
    if let Some(rest) = body.strip_prefix("Base directory for this skill:") {
        body = rest.split_once('\n').map_or("", |(_, r)| r);
    }
    let mut body = body.trim_start_matches('\n').trim_end();
    if let Some(a) = args.map(str::trim).filter(|a| !a.is_empty()) {
        let tail = format!("ARGUMENTS: {a}");
        if let Some(head) = body.strip_suffix(tail.as_str()) {
            body = head.trim_end();
        }
    }
    body.to_string()
}

/// The version id of a normalised body.
pub fn hash(body: &str) -> String {
    let digest = Sha256::digest(body.as_bytes());
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex.truncate(HASH_LEN);
    hex
}

/// Fewer loads than this and a version's numbers are marked as a small sample.
const SMALL_SAMPLE: usize = 5;

#[derive(Parser, Debug)]
#[command(
    name = "ccstats skills",
    about = "Skill versions in Claude Code sessions: what each version cost and how the turns it ran in went.",
    after_help = "A version is a SHA-256 of the skill body the model received (see docs/skill-versions.md).\n\
A turn runs from the skill load to the next user prompt. TURN $ and the other per-turn columns\n\
are medians; versions ran on different tasks, so compare them with care. Bodies are kept in\n\
~/.claude/cache/ccstats/skills/<hash>.md so versions can be diffed after the transcripts are gone.\n\n\
Examples:\n  ccstats skills                 every skill version, last 30 days\n  ccstats skills dataviz         one skill, with ranges\n  ccstats skills dataviz --diff  what changed between its last two versions"
)]
pub struct SkillsCli {
    /// Only this skill (exact name, e.g. dataviz or anthropic-skills:docx)
    pub name: Option<String>,
    #[arg(long, default_value_t = 30.0)]
    pub days: f64,
    /// Show a unified diff of the skill's two most recent versions, or of two given hashes
    #[arg(long, num_args = 0..=2, value_name = "HASH")]
    pub diff: Option<Vec<String>>,
}

/// What happened in the turn a skill was loaded in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Turn {
    pub cost: f64,
    pub unpriced: i64,
    pub calls: usize,
    pub tools: usize,
    pub errors: usize,
    pub interrupted: bool,
    /// Tokens of re-reading the body on every later call of the session.
    pub reread: i64,
}

/// Measure the turn of one load: from the load to the next real user prompt.
pub fn turn(s: &Stats, load: &SkillLoad) -> Turn {
    let next = s.prompts.iter().find(|(t, _)| *t > load.ts).copied();
    let end = next.map_or(f64::INFINITY, |(t, _)| t);
    let within = |t: &f64| *t >= load.ts && *t < end;
    let rows: Vec<&Usage> = s
        .usage
        .values()
        .zip(&s.call_ts)
        .filter(|(_, t)| within(t))
        .map(|(u, _)| u)
        .collect();
    let (cost, unpriced) = claude::usage_cost(rows.iter().copied());
    let later = s.call_ts.iter().filter(|t| **t >= load.ts).count() as i64;
    Turn {
        cost,
        unpriced,
        calls: rows.len(),
        tools: s.tool_ts.iter().filter(|t| within(t)).count(),
        errors: s.error_ts.iter().filter(|t| within(t)).count(),
        interrupted: next.is_some_and(|(_, i)| i),
        reread: load.tokens * later,
    }
}

/// Every version of a skill seen in the window, with its loads.
#[derive(Debug, Default)]
pub struct Version {
    pub name: String,
    pub hash: String,
    pub first: f64,
    pub last: f64,
    pub tokens: i64,
    pub turns: Vec<Turn>,
    pub body: String,
}

/// Group loads (sessions and their subagents) by (skill, version), oldest first per skill.
pub fn versions(sessions: &[Stats]) -> Vec<Version> {
    fn walk(s: &Stats, out: &mut Vec<Version>) {
        for l in &s.skill_loads {
            let t = turn(s, l);
            match out
                .iter_mut()
                .find(|v| v.name == l.name && v.hash == l.hash)
            {
                Some(v) => {
                    v.first = v.first.min(l.ts);
                    v.last = v.last.max(l.ts);
                    v.turns.push(t);
                }
                None => out.push(Version {
                    name: l.name.clone(),
                    hash: l.hash.clone(),
                    first: l.ts,
                    last: l.ts,
                    tokens: l.tokens,
                    turns: vec![t],
                    body: l.body.clone(),
                }),
            }
        }
        for a in &s.agents {
            walk(a, out);
        }
    }
    let mut all = Vec::new();
    for s in sessions {
        walk(s, &mut all);
    }
    all.sort_by(|a, b| a.name.cmp(&b.name).then(a.first.total_cmp(&b.first)));
    all
}

pub fn median(mut xs: Vec<f64>) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    xs.sort_by(f64::total_cmp);
    let n = xs.len();
    if n % 2 == 1 {
        xs[n / 2]
    } else {
        (xs[n / 2 - 1] + xs[n / 2]) / 2.0
    }
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn store_dir() -> PathBuf {
    PathBuf::from(util::join(&util::cache_dir(), "skills"))
}

/// Keep each body by hash. Claude Code deletes old transcripts (after 30 days by default), and
/// without the text a version id can say that a skill changed but not what changed.
fn store(vs: &[Version]) -> std::io::Result<()> {
    let dir = store_dir();
    std::fs::create_dir_all(&dir)?;
    for v in vs {
        let p = dir.join(format!("{}.md", v.hash));
        if !p.exists() {
            std::fs::write(p, format!("{}\n", v.body))?;
        }
    }
    Ok(())
}

fn date(ts: f64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_opt(ts as i64, 0)
        .single()
        .map_or_else(|| "?".into(), |d| d.format("%Y-%m-%d").to_string())
}

fn med_f(turns: &[Turn], f: impl Fn(&Turn) -> f64) -> f64 {
    median(turns.iter().map(f).collect())
}

fn range(turns: &[Turn], f: impl Fn(&Turn) -> f64, fmt: impl Fn(f64) -> String) -> String {
    let xs: Vec<f64> = turns.iter().map(f).collect();
    let lo = xs.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if xs.len() < 2 || lo == hi {
        fmt(lo)
    } else {
        format!("{}–{}", fmt(lo), fmt(hi))
    }
}

fn rows(vs: &[Version], ranges: bool) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut prev = "";
    for v in vs {
        let n = v.turns.len();
        let money_of = |x: f64| money(Some(x));
        let int = |x: f64| format!("{}", x.round() as i64);
        let (cost, calls, tools) = if ranges {
            (
                range(&v.turns, |t| t.cost, money_of),
                range(&v.turns, |t| t.calls as f64, int),
                range(&v.turns, |t| t.tools as f64, int),
            )
        } else {
            (
                money_of(med_f(&v.turns, |t| t.cost)),
                int(med_f(&v.turns, |t| t.calls as f64)),
                int(med_f(&v.turns, |t| t.tools as f64)),
            )
        };
        let errors: usize = v.turns.iter().map(|t| t.errors).sum();
        let interrupted = v.turns.iter().filter(|t| t.interrupted).count();
        let unpriced = v.turns.iter().any(|t| t.unpriced > 0);
        let loads = if n < SMALL_SAMPLE {
            format!("{n} {}small{}", yellow(), reset())
        } else {
            n.to_string()
        };
        rows.push(vec![
            if v.name == prev {
                String::new()
            } else {
                v.name.clone()
            },
            format!("{}{}{}", bold(), v.hash, reset()),
            loads,
            date(v.first),
            date(v.last),
            util::h(v.tokens as f64),
            format!("{cost}{}", if unpriced { "*" } else { "" }),
            calls,
            tools,
            errors.to_string(),
            format!("{interrupted}/{n}"),
            util::h(med_f(&v.turns, |t| t.reread as f64)),
        ]);
        prev = &v.name;
    }
    rows
}

fn load_sessions(days: f64) -> Vec<Stats> {
    let since = util::now() - days * 86400.0;
    let root = util::join(&util::join(&util::home(), ".claude"), "projects");
    util::glob_two_level(&root, ".jsonl")
        .into_iter()
        .filter(|f| util::mtime(std::path::Path::new(f)).is_some_and(|m| m >= since))
        .map(|f| claude::parse(&f, since))
        .filter(|s| !s.skill_loads.is_empty() || s.agents.iter().any(|a| !a.skill_loads.is_empty()))
        .collect()
}

pub fn run(a: SkillsCli) -> Result<(), String> {
    let mut vs = versions(&load_sessions(a.days));
    store(&vs).map_err(|e| format!("cannot store skill bodies: {e}"))?;
    if let Some(name) = a.name.as_deref() {
        vs.retain(|v| v.name == name);
        if vs.is_empty() && a.diff.as_ref().is_none_or(|d| d.len() < 2) {
            return Err(format!(
                "no loads of skill '{name}' in the last {} days",
                a.days
            ));
        }
    }
    if let Some(d) = &a.diff {
        return diff(&vs, d);
    }
    let skills: std::collections::BTreeSet<&str> = vs.iter().map(|v| v.name.as_str()).collect();
    let loads: usize = vs.iter().map(|v| v.turns.len()).sum();
    out(&format!(
        "{}ccstats skills{}  {}last {} d · {} · {} · {} · costs are estimates{}\n",
        bold(),
        reset(),
        dim(),
        crate::py::format_g(a.days),
        plural(skills.len(), "skill"),
        plural(vs.len(), "version"),
        plural(loads, "load"),
        reset()
    ));
    if vs.is_empty() {
        out("No skill loads in this window.");
        return Ok(());
    }
    let ranged = a.name.is_some();
    util::table(
        &[
            "SKILL",
            "VERSION",
            "LOADS",
            "FIRST",
            "LAST",
            "BODY~",
            if ranged { "TURN $" } else { "TURN $ (med)" },
            "CALLS",
            "TOOLS",
            "ERRORS",
            "INTERRUPTED",
            "RE-READ~",
        ],
        &rows(&vs, ranged),
        "llrllrrrrrrr",
    );
    out(&format!(
        "\n{}A turn runs from the load to the next user prompt. {} per-turn columns.\n\
small: fewer than {SMALL_SAMPLE} loads. Versions ran on different tasks: a difference is a lead, not a result.\n\
{}Bodies: {}{}",
        dim(),
        if ranged {
            "Ranges (min–max) in the"
        } else {
            "Medians in the"
        },
        if vs.iter().flat_map(|v| &v.turns).any(|t| t.unpriced > 0) {
            "* some calls use a model without a price, left out of the cost. "
        } else {
            ""
        },
        store_dir().to_string_lossy().replace(&util::home(), "~"),
        reset()
    ));
    if let Some(name) = a.name.as_deref()
        && vs.len() > 1
    {
        out(&format!(
            "{}Run `ccstats skills {name} --diff` to see what changed.{}",
            dim(),
            reset()
        ));
    }
    Ok(())
}

/// Unified diff of two stored versions: the given hashes, or the skill's last two.
fn diff(vs: &[Version], hashes: &[String]) -> Result<(), String> {
    let (old, new) = match hashes {
        [a, b] => (a.clone(), b.clone()),
        [] if vs.len() >= 2 => {
            let mut by_last: Vec<&Version> = vs.iter().collect();
            by_last.sort_by(|x, y| x.last.total_cmp(&y.last));
            let n = by_last.len();
            (by_last[n - 2].hash.clone(), by_last[n - 1].hash.clone())
        }
        [] => {
            return Err(
                "--diff needs two versions of one skill: name the skill, or give two hashes".into(),
            );
        }
        _ => return Err("--diff takes no hashes or two".into()),
    };
    let path = |h: &str| -> Result<PathBuf, String> {
        let p = store_dir().join(format!("{h}.md"));
        if p.exists() {
            Ok(p)
        } else {
            Err(format!("no stored body for version {h}"))
        }
    };
    let (po, pn) = (path(&old)?, path(&new)?);
    util::flush();
    let status = std::process::Command::new("diff")
        .args(["-u", "--label", &old, "--label", &new])
        .arg(&po)
        .arg(&pn)
        .status()
        .map_err(|e| {
            format!(
                "cannot run diff: {e} (bodies: {} {})",
                po.display(),
                pn.display()
            )
        })?;
    // diff exits 1 when the files differ: that is the expected case here.
    if status.code().is_some_and(|c| c > 1) {
        return Err("diff failed".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_directory_line_does_not_change_the_version() {
        let a = "Base directory for this skill: /tmp/bundled-skills/2.1.335/aaa/dataviz\n\n# Data\n\nBody.\n";
        let b = "Base directory for this skill: /tmp/bundled-skills/2.1.336/bbb/dataviz\n\n# Data\n\nBody.";
        assert_eq!(normalise(a, None), "# Data\n\nBody.");
        assert_eq!(hash(&normalise(a, None)), hash(&normalise(b, None)));
    }

    #[test]
    fn a_body_edit_changes_the_version() {
        let a = normalise("# Skill\n\nBody version one.", None);
        let b = normalise("# Skill\n\nBody version two.", None);
        assert_ne!(hash(&a), hash(&b));
        assert_eq!(hash(&a).len(), HASH_LEN);
    }

    #[test]
    fn arguments_are_not_part_of_the_version() {
        let with = "# Skill\n\nBody.\n\nARGUMENTS: fix the footer";
        assert_eq!(normalise(with, Some("fix the footer")), "# Skill\n\nBody.");
        // Without matching args the text is kept as it is.
        assert_eq!(normalise(with, Some("other")), with);
    }

    fn session() -> Stats {
        // Calls at t=1..=6 with a model that has no price; tools and errors at given times.
        let mut s = Stats::default();
        for i in 1..=6 {
            s.usage.insert(format!("m{i}"), Usage::default());
            s.call_ts.push(i as f64);
        }
        s.tool_ts = vec![1.5, 2.5, 3.5, 5.5];
        s.error_ts = vec![2.6, 5.6];
        s
    }

    #[test]
    fn a_turn_runs_from_the_load_to_the_next_prompt() {
        let mut s = session();
        s.prompts = vec![(0.5, false), (4.0, true), (6.5, false)];
        let load = SkillLoad {
            ts: 2.0,
            tokens: 100,
            ..Default::default()
        };
        let t = turn(&s, &load);
        assert_eq!(t.calls, 2); // calls at 2 and 3; the prompt at 4 ends the turn
        assert_eq!(t.tools, 2); // 2.5 and 3.5
        assert_eq!(t.errors, 1); // 2.6
        assert!(t.interrupted); // the turn ended with an interruption
        assert_eq!(t.reread, 100 * 5); // carried on calls 2..=6
        assert_eq!(t.unpriced, 2);
    }

    #[test]
    fn the_last_turn_runs_to_the_end_of_the_session() {
        let mut s = session();
        s.prompts = vec![(0.5, false)];
        let t = turn(
            &s,
            &SkillLoad {
                ts: 4.5,
                ..Default::default()
            },
        );
        assert_eq!(
            (t.calls, t.tools, t.errors, t.interrupted),
            (2, 1, 1, false)
        );
    }

    #[test]
    fn loads_group_by_skill_and_version_including_subagents() {
        let load = |name: &str, body: &str, ts: f64| SkillLoad {
            name: name.into(),
            hash: hash(body),
            ts,
            body: body.into(),
            ..Default::default()
        };
        let mut sub = Stats::default();
        sub.skill_loads.push(load("pdf", "v1", 5.0));
        let main = Stats {
            skill_loads: vec![
                load("pdf", "v2", 9.0),
                load("pdf", "v1", 1.0),
                load("dataviz", "a", 3.0),
            ],
            agents: vec![sub],
            ..Default::default()
        };
        let vs = versions(&[main]);
        let got: Vec<(&str, &str, usize, f64, f64)> = vs
            .iter()
            .map(|v| {
                (
                    v.name.as_str(),
                    v.body.as_str(),
                    v.turns.len(),
                    v.first,
                    v.last,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("dataviz", "a", 1, 3.0, 3.0),
                ("pdf", "v1", 2, 1.0, 5.0),
                ("pdf", "v2", 1, 9.0, 9.0)
            ]
        );
    }

    #[test]
    fn medians() {
        assert_eq!(median(vec![]), 0.0);
        assert_eq!(median(vec![3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(vec![4.0, 1.0, 2.0, 3.0]), 2.5);
    }

    #[test]
    fn hash_is_sha256() {
        // sha256("") = e3b0c44298fc1c149afbf4c8996fb924...
        assert_eq!(hash(""), "e3b0c44298fc");
    }
}
