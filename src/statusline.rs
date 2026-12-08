//! Claude Code live modes: the usage row (--statusline), the full footer (--claude-footer)
//! and the repeat-command guard (--guard). All read a JSON payload on stdin.

use crate::claude::sig;
use crate::prices;
use crate::py::{self, get, get_truthy};
use crate::state::{self, Call};
use crate::util::{self, bold, dim, green, h, out, reset};
use serde_json::{Value, json};
use std::io::Read;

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
    let tokens = last.inp + last.cw + last.cr + last.out;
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

pub fn claude_footer_header(d: &Value) -> Result<String, String> {
    let empty = json!({});
    let model = get_truthy(d, "model").unwrap_or(&empty);
    let model_name = get_truthy(model, "display_name")
        .or(get_truthy(model, "id"))
        .map_or_else(|| "Claude Code".to_string(), py::py_str);
    let context = get_truthy(d, "context_window")
        .and_then(|c| get_truthy(c, "used_percentage"))
        .map_or(Ok(0), py_int)?;
    let mut fields = vec![format!("[{model_name}] context {context}%")];

    let rate_limits = get_truthy(d, "rate_limits").unwrap_or(&empty);
    let five_hour = get_truthy(rate_limits, "five_hour").and_then(|f| get(f, "used_percentage"));
    if let Some(v) = five_hour.filter(|v| !v.is_null()) {
        fields.push(format!("5h limit {}%", py_int(v)?));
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
                fields.push(format!(
                    "next prompt ~${dollars:.2} (re-writes {} tokens)",
                    h(tokens)
                ));
            }
        }
    }
    Ok(fields.join(" | "))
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
    let _ = crate::live::save(&d);
    if include_header {
        out(&claude_footer_header(&d)?);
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
