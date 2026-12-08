//! Claude Code live modes: the usage row (--statusline), the full footer (--claude-footer)
//! and the repeat-command guard (--guard). All read a JSON payload on stdin.

use crate::claude::sig;
use crate::plan::{self, Plan, Window};
use crate::prices;
use crate::py::{self, get, get_truthy};
use crate::state::{self, Call};
use crate::util::{self, bold, dim, green, h, out, reset};
use serde_json::{Value, json};
use std::io::Read;

/// The footer's first row is for what changes your next action. These thresholds keep a field
/// hidden until it matters, so a normal session's row stays short. See docs/footers.md.
const RESET_TIME_FROM: i64 = 80; // show when the five-hour limit resets, from this %
const SEVEN_DAY_FROM: i64 = 50; // show the weekly limit from this %
const MISS_SHOWN_FOR: i64 = 300; // seconds a cache miss stays on the row

const DEFAULT_IGNORE: &str = "grep rg ls cat head tail sed awk find wc jq kc() git kubectl twg gh";

fn read_stdin() -> Result<String, String> {
    let mut raw = String::new();
    std::io::stdin()
        .read_to_string(&mut raw)
        .map_err(|e| e.to_string())?;
    Ok(raw)
}

fn parse_payload(raw: &str) -> Result<Value, String> {
    let d: Value = serde_json::from_str(raw).map_err(|e| format!("invalid JSON payload: {e}"))?;
    if !d.is_object() {
        return Err("the JSON payload is not an object".into());
    }
    Ok(d)
}

/// Python `int()` of a payload value.
fn py_int(v: &Value) -> Result<i64, String> {
    match v {
        Value::Number(_) | Value::Bool(_) => Ok(py::int_of(v)),
        Value::String(s) => parse_int(s),
        other => Err(format!(
            "int() argument must be a string or a number, not {}",
            py::py_repr(other)
        )),
    }
}

/// Python `int(str)`: surrounding whitespace, a sign and single underscores between digits.
pub fn parse_int(s: &str) -> Result<i64, String> {
    let err = || {
        format!(
            "invalid literal for int() with base 10: {}",
            py::py_repr(&json!(s))
        )
    };
    let t = py::strip(s);
    let (sign, digits) = match t.strip_prefix('-') {
        Some(d) => (-1, d),
        None => (1, t.strip_prefix('+').unwrap_or(t)),
    };
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
        || !digits.chars().all(|c| c.is_ascii_digit() || c == '_')
    {
        return Err(err());
    }
    let clean: String = digits.chars().filter(|c| *c != '_').collect();
    clean.parse::<i64>().map(|n| sign * n).map_err(|_| err())
}

fn transcript_of(d: &Value) -> String {
    get_truthy(d, "transcript_path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn session_id(d: &Value, transcript: &str) -> String {
    match get_truthy(d, "session_id") {
        Some(v) => py::py_str(v),
        None => py::drop_last_chars(py::basename(transcript), 6),
    }
}

fn exists(p: &str) -> bool {
    !p.is_empty() && std::path::Path::new(p).exists()
}

/// With a cold cache, the next prompt re-writes the whole context at the cache-write price.
/// Context = input + cache write + cache read + output of the last API call.
/// Returns (tokens, dollars) or None when there is no transcript, no priced model, or no call.
fn next_prompt_estimate(d: &Value, ttl: &str) -> Result<Option<(f64, f64)>, String> {
    let p = transcript_of(d);
    if !exists(&p) {
        return Ok(None);
    }
    let st = state::state_for(&session_id(d, &p), &p, false).map_err(|e| e.to_string())?;
    let calls = state::calls(&st["main"]);
    let Some(last) = calls.last() else {
        return Ok(None);
    };
    // Claude Code reports what a cold cache would re-write; it knows its own context better
    // than the last call's usage does. Without it, estimate from the last call.
    let tokens = get_truthy(d, "prompt_cache")
        .and_then(|c| get(c, "recache_tokens_if_cold"))
        .and_then(py::num)
        .filter(|t| *t > 0.0)
        .unwrap_or(last.inp + last.cw + last.cr + last.out);
    let Some(price) = prices::price_for(&last.model) else {
        return Ok(None);
    };
    let rates = match price.long {
        Some((over, tier)) if tokens > over => tier,
        _ => price.base,
    };
    // 5-minute cache writes cost the table's cw rate; 1-hour writes cost twice the input rate.
    let rate = if ttl.starts_with("1h") {
        rates.inp * 2.0
    } else {
        rates.cw
    };
    Ok(Some((tokens, tokens * rate / 1e6)))
}

/// What the status line knows beyond the payload: the plan and the limit window.
#[derive(Debug, Clone, Default)]
pub struct Live {
    pub plan: Plan,
    /// Percentage points of the five-hour limit used since this session first saw the window.
    pub share: Option<f64>,
    /// When the five-hour limit would be full at the current pace, if before it resets.
    pub full_at: Option<f64>,
    /// Usage past the limits is billed per token.
    pub extra_usage: bool,
}

#[cfg(test)]
pub fn claude_footer_header(d: &Value) -> Result<String, String> {
    claude_footer_header_with(d, &Live::default())
}

pub fn claude_footer_header_with(d: &Value, live: &Live) -> Result<String, String> {
    let empty = json!({});
    let model = get_truthy(d, "model").unwrap_or(&empty);
    let model_name = get_truthy(model, "display_name")
        .or(get_truthy(model, "id"))
        .map_or_else(|| "Claude Code".to_string(), py::py_str);
    let context = get_truthy(d, "context_window")
        .and_then(|c| get_truthy(c, "used_percentage"))
        .map_or(Ok(0), py_int)?;
    // Settings you change and then forget: effort, and fast mode when it is on.
    let mut tags = String::new();
    if let Some(e) = get_truthy(d, "effort").and_then(|e| get_truthy(e, "level")) {
        tags.push_str(&format!(" · {}", py::py_str(e)));
    }
    if get(d, "fast_mode").is_some_and(py::truthy) {
        tags.push_str(" · fast");
    }
    let mut fields = vec![format!("[{model_name}{tags}] context {context}%")];

    let rate_limits = get_truthy(d, "rate_limits").unwrap_or(&empty);
    let five = get_truthy(rate_limits, "five_hour");
    if let Some(v) = five
        .and_then(|f| get(f, "used_percentage"))
        .filter(|v| !v.is_null())
    {
        let pct = py_int(v)?;
        let mut f = format!("5h limit {pct}%");
        if live.plan == Plan::Subscription {
            if let Some(share) = live.share.filter(|s| *s >= 1.0) {
                f.push_str(&format!(" (this session ~{share:.0}%)"));
            }
            if pct >= 100 && live.extra_usage {
                f.push_str(", extra usage: billed per token");
            } else if let Some(at) = live.full_at {
                f.push_str(&format!(", full in ~{} at this pace", until(at)));
            }
        }
        if pct >= RESET_TIME_FROM
            && let Some(at) = five.and_then(|f| get(f, "resets_at")).and_then(py::num)
        {
            f.push_str(&format!(", resets in {}", until(at)));
        }
        fields.push(f);
    }
    let week = get_truthy(rate_limits, "seven_day").and_then(|f| get(f, "used_percentage"));
    if let Some(v) = week.filter(|v| !v.is_null()) {
        let pct = py_int(v)?;
        if pct >= SEVEN_DAY_FROM {
            fields.push(format!("7d limit {pct}%"));
        }
    }

    let cache = get_truthy(d, "prompt_cache").unwrap_or(&empty);
    if let Some(expires) = get(cache, "expires_at").filter(|v| !v.is_null()) {
        let remaining = py_int(expires)? - util::now().trunc() as i64;
        let ttl = get_truthy(cache, "ttl").map_or_else(|| "?".to_string(), py::py_str);
        if remaining > 0 {
            fields.push(format!(
                "cache {ttl} warm, {}m{}s left",
                remaining / 60,
                remaining % 60
            ));
        } else {
            fields.push(format!("cache {ttl} cold"));
            if let Some((tokens, dollars)) = next_prompt_estimate(d, &ttl)? {
                // On a subscription the re-write costs limit, not money: show the tokens.
                fields.push(if live.plan == Plan::Subscription {
                    format!("next prompt re-writes {} tokens", h(tokens))
                } else {
                    format!(
                        "next prompt ~${dollars:.2} (re-writes {} tokens)",
                        h(tokens)
                    )
                });
            }
        }
    }
    if let Some(miss) = recent_miss(cache) {
        fields.push(miss);
    }
    Ok(fields.join(" | "))
}

/// Time from now until an epoch second, e.g. 40m or 1h20m. A duration needs no time zone,
/// where a clock time ("resets 12:00") leaves you guessing whose 12:00 it is.
fn until(at: f64) -> String {
    let mins = ((at - util::now()) / 60.0).floor().max(0.0) as i64;
    match mins {
        0 => "<1m".into(),
        1..60 => format!("{mins}m"),
        _ => format!("{}h{:02}m", mins / 60, mins % 60),
    }
}

/// A cache miss in the last few minutes, with its cause: the reason the last prompt cost more
/// than it should have. Older misses belong to the report, not the footer.
fn recent_miss(cache: &Value) -> Option<String> {
    let at = get(cache, "last_miss_at").and_then(py::num)?;
    // last_miss_at may be in seconds or milliseconds.
    let at = if at > 1e11 { at / 1000.0 } else { at };
    if util::now() - at > MISS_SHOWN_FOR as f64 {
        return None;
    }
    let cause = get_truthy(cache, "last_miss_cause").map_or_else(
        || "unknown cause".into(),
        |c| py::py_str(c).replace('_', " "),
    );
    let mut f = format!("cache miss: {cause}");
    if let Some(t) = get(cache, "miss_recache_tokens")
        .and_then(py::num)
        .filter(|t| *t > 0.0)
    {
        f.push_str(&format!(" ({} re-cached)", h(t)));
    }
    Some(f)
}

fn rows_cost(calls: &[Call]) -> f64 {
    let mut total = 0.0;
    for c in calls {
        if let Some(cost) = prices::entry_cost(&c.model, c.inp, c.cw, c.cr, c.out) {
            total += cost;
        }
    }
    total
}

/// Work out the plan and the five-hour window for this session, and save them with the rest of
/// the live snapshot. Never fails: without a snapshot the footer falls back to the API layout.
fn live_state(d: &Value) -> Live {
    let session = get_truthy(d, "session_id").map(py::py_str);
    let prev = session.as_deref().and_then(crate::live::read);
    let mut acct: Option<Option<plan::Account>> = None;
    let mut read_account = || *acct.get_or_insert_with(plan::account);
    let det = plan::detect(
        d,
        prev.as_ref(),
        &|k| std::env::var(k).ok(),
        &mut read_account,
    );
    let mut live = Live {
        plan: det.plan,
        ..Live::default()
    };
    let mut extra = serde_json::Map::new();
    extra.insert("plan".into(), json!(det.plan.name()));
    extra.insert("plan_from".into(), json!(det.from));

    if det.plan == Plan::Subscription {
        // Whether usage past the limits is billed: from the account, read once per session.
        live.extra_usage = match prev.as_ref().and_then(|p| get(p, "extra_usage")) {
            Some(v) => v.as_bool() == Some(true),
            None => read_account().is_some_and(|a| a.extra_usage),
        };
        extra.insert("extra_usage".into(), json!(live.extra_usage));

        let five = get_truthy(d, "rate_limits").and_then(|r| get_truthy(r, "five_hour"));
        let pct = five
            .and_then(|f| get(f, "used_percentage"))
            .and_then(py::num);
        let resets = five.and_then(|f| get(f, "resets_at")).and_then(py::num);
        let prev_window = prev.as_ref().and_then(|p| get(p, "window")).and_then(|w| {
            Some(Window {
                resets_at: py::num(get(w, "resets_at")?)?,
                t0: py::num(get(w, "t0")?)?,
                p0: py::num(get(w, "p0")?)?,
            })
        });
        let now = util::now();
        let w = match (pct, resets) {
            (Some(pct), Some(resets)) => {
                let w = plan::window(prev_window, resets, pct, now);
                live.share = Some(plan::session_share(&w, pct));
                live.full_at = plan::full_at(&w, pct, now);
                Some(w)
            }
            // This payload has no limits: keep the window seen before.
            _ => prev_window,
        };
        if let Some(w) = w {
            extra.insert(
                "window".into(),
                json!({"resets_at": w.resets_at, "t0": w.t0, "p0": w.p0}),
            );
        }
    }
    // A failure here must not cost the user their status line, so it is ignored.
    let _ = crate::live::save(d, prev.as_ref(), extra);
    live
}

/// The usage row, optionally preceded by the Claude Code header row.
pub fn statusline(include_header: bool) -> Result<(), String> {
    util::use_color(!util::no_color_env());
    let raw = read_stdin()?;
    let d = parse_payload(&raw)?;
    let cache = util::cache_dir();
    std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    // the payload, for checking fields
    std::fs::write(util::join(&cache, "last-statusline.json"), &raw).map_err(|e| e.to_string())?;
    // Fields only the live payload has, kept for the report. A failure here must not
    // cost the user their status line, so it is ignored.
    let live = live_state(&d);
    if include_header {
        out(&claude_footer_header_with(&d, &live)?);
    }
    let p = transcript_of(&d);
    if !exists(&p) {
        out("ccstats: no transcript yet");
        return Ok(());
    }
    let st = state::state_for(&session_id(&d, &p), &p, true).map_err(|e| e.to_string())?;
    let main = &st["main"];
    let calls = state::calls(main);
    let (mut inn, mut cw, mut cr, mut outt) = (0.0, 0.0, 0.0, 0.0);
    for c in &calls {
        inn += c.inp;
        cw += c.cw;
        cr += c.cr;
        outt += c.out;
    }
    let lc = calls.last().map_or(0.0, |c| c.inp + c.cw + c.cr); // context of the last API call
    let tools = state::tools(main);
    let ntools = tools.total();
    let sep = format!(" {}·{} ", dim(), reset());
    let topt = tools.top().map_or(String::new(), |(k, v)| {
        format!(" {}·{} top tool \"{k}\" ({v}×)", dim(), reset())
    });
    let subs: Vec<&Value> = st
        .get("subs")
        .and_then(Value::as_object)
        .map(|m| m.values().collect())
        .unwrap_or_default();
    let sa: f64 = subs
        .iter()
        .map(|v| {
            state::calls(v)
                .iter()
                .map(|c| c.inp + c.cw + c.cr + c.out)
                .sum::<f64>()
        })
        .sum();

    let paid = get_truthy(&d, "cost")
        .and_then(|c| get(c, "total_cost_usd"))
        .filter(|v| !v.is_null());
    let cost = match paid {
        Some(c) => {
            let c = py::num(c).ok_or("Unknown format code 'f' for the cost value")?;
            format!("{}${c:.2}{}", green(), reset())
        }
        None => {
            // the payload has no cost: estimate from the tokens
            let mut est = rows_cost(&calls);
            for v in &subs {
                est += rows_cost(&state::calls(v));
            }
            format!("{}~${est:.2}{}", green(), reset())
        }
    };
    if live.plan == Plan::Subscription {
        // On a subscription tokens cost nothing until the limits run out. What matters is what
        // is using the limit: calls, tools and agents. The money figure is only a comparison.
        let top: Vec<String> = tools
            .most_common(3)
            .into_iter()
            .map(|(k, v)| format!("{k} {v}×"))
            .collect();
        let top = if top.is_empty() {
            String::new()
        } else {
            format!("{sep}top tools: {}", top.join(", "))
        };
        let agents = match subs.len() {
            0 => String::new(),
            n => format!(
                "{sep}{n} agent{} ({} tokens)",
                if n == 1 { "" } else { "s" },
                h(sa)
            ),
        };
        out(&format!(
            "{}context{} {}{sep}{} model calls{sep}{ntools} tool calls{top}{agents}{sep}{}{cost} at API prices{}",
            bold(),
            reset(),
            h(lc),
            calls.len(),
            dim(),
            reset(),
        ));
        return Ok(());
    }
    out(&format!(
        "{}context{} {}{sep}{} model calls{sep}new input {}{sep}cache write {}{sep}cache read {}{sep}output {}{sep}{ntools} tool calls{topt}{sep}{} agents ({}){sep}{cost}",
        bold(),
        reset(),
        h(lc),
        calls.len(),
        h(inn),
        h(cw),
        h(cr),
        h(outt),
        subs.len(),
        h(sa),
    ));
    Ok(())
}

/// PreToolUse hook for Bash: ask when the same command repeats CCSTATS_REPEAT_LIMIT times.
pub fn guard() -> Result<(), String> {
    let d = parse_payload(&read_stdin()?)?;
    let cmd = get_truthy(&d, "tool_input")
        .and_then(|t| get(t, "command"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let s = sig(cmd);
    let p = transcript_of(&d);
    let limit = parse_int(&std::env::var("CCSTATS_REPEAT_LIMIT").unwrap_or_else(|_| "10".into()))?;
    let ignore_env =
        std::env::var("CCSTATS_GUARD_IGNORE").unwrap_or_else(|_| DEFAULT_IGNORE.into());
    let ignore = py::split_ws(&ignore_env);
    if s == "?" || ignore.contains(&s.as_str()) {
        return Ok(());
    }
    let Some(first) = py::split_ws(&s).first().copied() else {
        return Err("list index out of range".into());
    };
    if ignore.contains(&first) || !exists(&p) {
        return Ok(());
    }
    let st = state::state_for(&session_id(&d, &p), &p, false).map_err(|e| e.to_string())?;
    let n = state::tools(&st["main"]).get(&format!("Bash: {s}")) + 1;
    if limit == 0 {
        return Err("integer modulo by zero".into());
    }
    if n >= limit && n % limit == 0 {
        let reply = json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "ask",
            "permissionDecisionReason": format!("ccstats: '{s}' has run {n} times this session. Batch the changes and run it once, or approve if this repetition is intended.")}});
        out(&py::dumps(&reply, true));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_parsing_like_python() {
        assert_eq!(parse_int(" 10 "), Ok(10));
        assert_eq!(parse_int("+1_0"), Ok(10));
        assert_eq!(parse_int("-3"), Ok(-3));
        assert!(parse_int("").is_err());
        assert!(parse_int("1.5").is_err());
        assert!(parse_int("1__0").is_err());
    }

    #[test]
    fn header_without_cache() {
        let d = json!({"model": {"display_name": "Opus"}, "context_window": {"used_percentage": 42.9},
                       "rate_limits": {"five_hour": {"used_percentage": 7}}});
        assert_eq!(
            claude_footer_header(&d).unwrap(),
            "[Opus] context 42% | 5h limit 7%"
        );
        assert_eq!(
            claude_footer_header(&json!({})).unwrap(),
            "[Claude Code] context 0%"
        );
    }

    #[test]
    fn header_settings_and_limits_appear_when_they_matter() {
        let calm = json!({"model": {"display_name": "Opus"}, "effort": {"level": "high"},
            "rate_limits": {"five_hour": {"used_percentage": 40, "resets_at": 0},
                            "seven_day": {"used_percentage": 49}}});
        assert_eq!(
            claude_footer_header(&calm).unwrap(),
            "[Opus · high] context 0% | 5h limit 40%"
        );
        let tight = json!({"model": {"display_name": "Opus"}, "fast_mode": true,
            "rate_limits": {"five_hour": {"used_percentage": 85, "resets_at": util::now() + 4830.0},
                            "seven_day": {"used_percentage": 50}}});
        let line = claude_footer_header(&tight).unwrap();
        assert!(
            line.starts_with("[Opus · fast] context 0% | 5h limit 85%, resets in 1h20m | "),
            "{line}"
        );
        assert!(line.ends_with(" | 7d limit 50%"), "{line}");
    }

    #[test]
    fn durations_until() {
        let now = util::now();
        assert_eq!(until(now - 5.0), "<1m");
        assert_eq!(until(now + 30.0), "<1m");
        assert_eq!(until(now + 59.0 * 60.0 + 30.0), "59m");
        assert_eq!(until(now + 3.0 * 3600.0 + 5.0 * 60.0 + 30.0), "3h05m");
    }

    #[test]
    fn header_shows_a_recent_cache_miss_only() {
        let now = util::now() as i64;
        let miss = |at: i64| {
            json!({"prompt_cache": {"last_miss_at": at, "last_miss_cause": "model_switch",
            "miss_recache_tokens": 120_000}})
        };
        assert!(
            claude_footer_header(&miss(now - 30))
                .unwrap()
                .ends_with(" | cache miss: model switch (120.0k re-cached)")
        );
        // milliseconds work too
        assert!(
            claude_footer_header(&miss((now - 30) * 1000))
                .unwrap()
                .contains("cache miss")
        );
        assert!(
            !claude_footer_header(&miss(now - 900))
                .unwrap()
                .contains("cache miss")
        );
    }

    #[test]
    fn subscription_header_shows_the_session_share_and_pace() {
        let d = json!({"model": {"display_name": "Opus"},
            "rate_limits": {"five_hour": {"used_percentage": 42, "resets_at": 0}}});
        let sub = Live {
            plan: Plan::Subscription,
            share: Some(22.0),
            full_at: Some(util::now() + 2430.0),
            extra_usage: false,
        };
        let line = claude_footer_header_with(&d, &sub).unwrap();
        assert!(
            line.starts_with(
                "[Opus] context 0% | 5h limit 42% (this session ~22%), full in ~40m at this pace"
            ),
            "{line}"
        );
        // the API layout ignores both
        let api = Live {
            plan: Plan::Api,
            ..sub.clone()
        };
        assert_eq!(
            claude_footer_header_with(&d, &api).unwrap(),
            "[Opus] context 0% | 5h limit 42%"
        );
        // past the limit with extra usage on, the pace gives way to the billing warning
        let over = json!({"rate_limits": {"five_hour": {"used_percentage": 100}}});
        let billed = Live {
            extra_usage: true,
            ..sub
        };
        assert!(
            claude_footer_header_with(&over, &billed)
                .unwrap()
                .contains("5h limit 100% (this session ~22%), extra usage: billed per token")
        );
    }

    #[test]
    fn header_with_warm_cache() {
        let expires = util::now() as i64 + 125;
        let d = json!({"model": {"id": "claude-x"}, "prompt_cache": {"expires_at": expires, "ttl": "5m"}});
        let line = claude_footer_header(&d).unwrap();
        assert!(
            line.starts_with("[claude-x] context 0% | cache 5m warm, 2m"),
            "{line}"
        );
    }
}
