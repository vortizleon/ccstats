//! Small helpers that reproduce Python behaviour the original script relied on:
//! truthiness, `str()`, `json.dumps` output (used for size estimates and cache files),
//! float formatting, whitespace rules, `shlex` and `os.path` details.

use serde_json::Value;
use std::fmt::Write as _;

/// Python truthiness of a JSON value.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python truthiness of an optional value (a missing key is falsy).
pub fn truthy_opt(v: Option<&Value>) -> bool {
    v.is_some_and(truthy)
}

/// `d.get(key)` that tolerates non-object containers.
pub fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|o| o.get(key))
}

/// `d.get(key) or <falsy>`: the value only when it is truthy.
pub fn get_truthy<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    get(v, key).filter(|x| truthy(x))
}

/// `d.get(key) or ""` rendered with `str()`.
pub fn get_str(v: &Value, key: &str) -> String {
    get_truthy(v, key).map(py_str).unwrap_or_default()
}

/// A JSON number (or bool, which Python treats as an int) as f64.
pub fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// `d.get(key) or 0` as an integer token count.
pub fn get_int(v: &Value, key: &str) -> i64 {
    get(v, key).map(int_of).unwrap_or(0)
}

/// Integer value of a JSON number (floats are truncated like `int()`), 0 otherwise.
pub fn int_of(v: &Value) -> i64 {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().map(|u| u as i64))
            .unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
        Value::Bool(b) => i64::from(*b),
        _ => 0,
    }
}

/// Python `str()` of a JSON value.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => py_repr(other),
    }
}

/// Python `repr()` of a JSON value (used for containers inside `str()`).
pub fn py_repr(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => {
            if n.is_f64() {
                float_repr(n.as_f64().unwrap_or(0.0))
            } else {
                n.to_string()
            }
        }
        Value::String(s) => str_repr(s),
        Value::Array(a) => {
            let parts: Vec<String> = a.iter().map(py_repr).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(o) => {
            let parts: Vec<String> = o
                .iter()
                .map(|(k, v)| format!("{}: {}", str_repr(k), py_repr(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn str_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Python `repr(float)`: shortest round-trip digits, exponent form outside 1e-4..1e16.
pub fn float_repr(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if f == 0.0 {
        return if f.is_sign_negative() {
            "-0.0".into()
        } else {
            "0.0".into()
        };
    }
    let sign = if f < 0.0 { "-" } else { "" };
    let sci = format!("{:e}", f.abs());
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let decpt = exp + 1;
    let n = digits.len() as i32;
    if decpt > -4 && decpt <= 16 {
        if decpt <= 0 {
            format!("{sign}0.{}{digits}", "0".repeat((-decpt) as usize))
        } else if decpt >= n {
            format!("{sign}{digits}{}.0", "0".repeat((decpt - n) as usize))
        } else {
            let (a, b) = digits.split_at(decpt as usize);
            format!("{sign}{a}.{b}")
        }
    } else {
        let (first, rest) = digits.split_at(1);
        let mant = if rest.is_empty() {
            first.to_string()
        } else {
            format!("{first}.{rest}")
        };
        let e = decpt - 1;
        format!(
            "{sign}{mant}e{}{:02}",
            if e < 0 { '-' } else { '+' },
            e.unsigned_abs()
        )
    }
}

/// Python `format(f, "g")` (6 significant digits).
pub fn format_g(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if f == 0.0 {
        return if f.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let sci = format!("{:.5e}", f);
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if (-4..6).contains(&exp) {
        let s = format!("{:.*}", (5 - exp) as usize, f);
        strip_zeros(&s)
    } else {
        format!(
            "{}e{}{:02}",
            strip_zeros(mant),
            if exp < 0 { '-' } else { '+' },
            exp.unsigned_abs()
        )
    }
}

fn strip_zeros(s: &str) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s.to_string()
    }
}

/// Thousands separators, as in `f"{n:,}"`.
pub fn commas(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// `f"{x:,.2f}"`.
pub fn commas_f2(x: f64) -> String {
    let s = format!("{:.2}", x);
    let (sign, body) = match s.strip_prefix('-') {
        Some(b) => ("-", b),
        None => ("", s.as_str()),
    };
    let (int, frac) = body.split_once('.').unwrap_or((body, "00"));
    if !int.chars().all(|c| c.is_ascii_digit()) {
        return s; // inf / nan
    }
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    format!("{sign}{grouped}.{frac}")
}

/// Python `str.isspace()` for one character.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

pub fn lstrip(s: &str) -> &str {
    s.trim_start_matches(is_space)
}

/// Python `str.split()` with no separator.
pub fn split_ws(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|p| !p.is_empty()).collect()
}

/// Python `len()` of a JSON value that is expected to be a string (code points).
pub fn py_len(v: &Value) -> usize {
    match v {
        Value::String(s) => s.chars().count(),
        Value::Array(a) => a.len(),
        Value::Object(o) => o.len(),
        _ => 0,
    }
}

/// `s[:n]` by code points.
pub fn take_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// `s[-n:]` by code points.
pub fn last_chars(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

/// `s[:-n]` by code points.
pub fn drop_last_chars(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().take(count.saturating_sub(n)).collect()
}

/// Python slice `items[:n]` (negative n counts from the end).
pub fn slice_head<T>(items: &[T], n: i64) -> &[T] {
    let len = items.len() as i64;
    let end = if n < 0 { (len + n).max(0) } else { n.min(len) };
    &items[..end as usize]
}

/// `os.path.basename`.
pub fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// `pathlib.PurePath(p).name`.
pub fn path_name(p: &str) -> String {
    p.split('/')
        .rfind(|c| !c.is_empty() && *c != ".")
        .unwrap_or("")
        .to_string()
}

/// A key for Python dicts keyed by arbitrary JSON values (usually strings).
pub fn value_key(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(other) => format!("\u{0}{}", dumps(other, true)),
        None => "\u{0}null".into(),
    }
}

/// Equality with Python semantics for parsed JSON (1 == 1.0, dict order ignored).
pub fn py_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(_) | Value::Bool(_), Value::Number(_) | Value::Bool(_)) => match (a, b) {
            (Value::Number(x), Value::Number(y)) if !x.is_f64() && !y.is_f64() => x == y,
            _ => num(a) == num(b),
        },
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| py_eq(v, w)))
        }
        _ => a == b,
    }
}

// ---- json.dumps -----------------------------------------------------------------------

/// `json.dumps(v)` with default separators.
pub fn dumps(v: &Value, ensure_ascii: bool) -> String {
    let mut out = String::new();
    write_json(&mut out, v, ensure_ascii, None, 0);
    out
}

/// `json.dumps(v, indent=2, ensure_ascii=False)`.
pub fn dumps_indent(v: &Value) -> String {
    let mut out = String::new();
    write_json(&mut out, v, false, Some(2), 0);
    out
}

/// Code-point length of `json.dumps(v)`, the basis of every `~` estimate.
pub fn dumps_len(v: &Value) -> usize {
    dumps(v, true).len() // ensure_ascii output is pure ASCII, so bytes == code points
}

fn write_json(out: &mut String, v: &Value, ascii: bool, indent: Option<usize>, level: usize) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if n.is_f64() {
                let f = n.as_f64().unwrap_or(0.0);
                if f.is_nan() {
                    out.push_str("NaN");
                } else if f.is_infinite() {
                    out.push_str(if f > 0.0 { "Infinity" } else { "-Infinity" });
                } else {
                    out.push_str(&float_repr(f));
                }
            } else {
                out.push_str(&n.to_string());
            }
        }
        Value::String(s) => write_str(out, s, ascii),
        Value::Array(a) => {
            if a.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                sep(out, i, indent, level + 1);
                write_json(out, x, ascii, indent, level + 1);
            }
            close(out, indent, level);
            out.push(']');
        }
        Value::Object(o) => {
            if o.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                sep(out, i, indent, level + 1);
                write_str(out, k, ascii);
                out.push_str(": ");
                write_json(out, x, ascii, indent, level + 1);
            }
            close(out, indent, level);
            out.push('}');
        }
    }
}

fn sep(out: &mut String, i: usize, indent: Option<usize>, level: usize) {
    match indent {
        None => {
            if i > 0 {
                out.push_str(", ");
            }
        }
        Some(n) => {
            if i > 0 {
                out.push(',');
            }
            out.push('\n');
            out.push_str(&" ".repeat(n * level));
        }
    }
}

fn close(out: &mut String, indent: Option<usize>, level: usize) {
    if let Some(n) = indent {
        out.push('\n');
        out.push_str(&" ".repeat(n * level));
    }
}

fn write_str(out: &mut String, s: &str, ascii: bool) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c if ascii && (c as u32) > 0x7e => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    let _ = write!(out, "\\u{:04x}", unit);
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

// ---- shlex ----------------------------------------------------------------------------

/// `shlex.quote`.
pub fn shlex_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    let safe = s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if safe {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

/// `shlex.split` (POSIX mode, no comments). Errors on an unclosed quote or a trailing escape.
pub fn shlex_split(s: &str) -> Result<Vec<String>, &'static str> {
    #[derive(PartialEq)]
    enum St {
        Normal,
        Single,
        Double,
        Esc,
        DoubleEsc,
    }
    let mut words = Vec::new();
    let mut cur: Option<String> = None;
    let mut st = St::Normal;
    for c in s.chars() {
        match st {
            St::Normal => match c {
                ' ' | '\t' | '\r' | '\n' => {
                    if let Some(w) = cur.take() {
                        words.push(w);
                    }
                }
                '\\' => {
                    cur.get_or_insert_with(String::new);
                    st = St::Esc;
                }
                '\'' => {
                    cur.get_or_insert_with(String::new);
                    st = St::Single;
                }
                '"' => {
                    cur.get_or_insert_with(String::new);
                    st = St::Double;
                }
                _ => cur.get_or_insert_with(String::new).push(c),
            },
            St::Single => {
                if c == '\'' {
                    st = St::Normal;
                } else {
                    cur.get_or_insert_with(String::new).push(c);
                }
            }
            St::Double => match c {
                '"' => st = St::Normal,
                '\\' => st = St::DoubleEsc,
                _ => cur.get_or_insert_with(String::new).push(c),
            },
            St::Esc => {
                cur.get_or_insert_with(String::new).push(c);
                st = St::Normal;
            }
            St::DoubleEsc => {
                let w = cur.get_or_insert_with(String::new);
                if c != '"' && c != '\\' {
                    w.push('\\');
                }
                w.push(c);
                st = St::Double;
            }
        }
    }
    match st {
        St::Single | St::Double => Err("No closing quotation"),
        St::Esc | St::DoubleEsc => Err("No escaped character"),
        St::Normal => {
            if let Some(w) = cur {
                words.push(w);
            }
            Ok(words)
        }
    }
}

/// Python's compensated `sum()` of floats (3.12+, Neumaier).
pub fn fsum<I: IntoIterator<Item = f64>>(items: I) -> f64 {
    let mut total = 0.0f64;
    let mut c = 0.0f64;
    for x in items {
        let t = total + x;
        if total.abs() >= x.abs() {
            c += (total - t) + x;
        } else {
            c += (x - t) + total;
        }
        total = t;
    }
    if c != 0.0 && c.is_finite() {
        total += c;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dumps_matches_python() {
        let v =
            json!({"a": [1, 2.5, null, true], "b": "é\n\"x\"", "c": {}, "d": 1e20, "e": 0.00001});
        assert_eq!(
            dumps(&v, true),
            r#"{"a": [1, 2.5, null, true], "b": "XE\n\"x\"", "c": {}, "d": 1e+20, "e": 1e-05}"#
                .replace("XE", "\\u00e9")
        );
        let bs = '\\';
        assert_eq!(dumps(&json!("😀"), true), format!("\"{bs}ud83d{bs}ude00\""));
        assert_eq!(dumps(&json!("😀·"), false), "\"😀·\"");
        assert_eq!(dumps(&json!("\u{7f}"), true), r#""\u007f""#);
    }

    #[test]
    fn dumps_indent_matches_python() {
        let v = json!({"a": {"b": [1, {}], "c": []}});
        assert_eq!(
            dumps_indent(&v),
            "{\n  \"a\": {\n    \"b\": [\n      1,\n      {}\n    ],\n    \"c\": []\n  }\n}"
        );
    }

    #[test]
    fn float_formats() {
        assert_eq!(float_repr(1.0), "1.0");
        assert_eq!(float_repr(1e16), "1e+16");
        assert_eq!(float_repr(1e15), "1000000000000000.0");
        assert_eq!(float_repr(0.0001), "0.0001");
        assert_eq!(float_repr(123.456), "123.456");
        assert_eq!(format_g(1.0), "1");
        assert_eq!(format_g(0.5), "0.5");
        assert_eq!(format_g(1e6), "1e+06");
        assert_eq!(format_g(123456.0), "123456");
        assert_eq!(format_g(0.0001), "0.0001");
        assert_eq!(format_g(0.00001), "1e-05");
        assert_eq!(commas(1234567), "1,234,567");
        assert_eq!(commas_f2(1234.567), "1,234.57");
        assert_eq!(commas_f2(-0.001), "-0.00");
    }

    #[test]
    fn shlex_behaviour() {
        assert_eq!(
            shlex_split("'/a b/ccstats' --guard").unwrap(),
            vec!["/a b/ccstats", "--guard"]
        );
        assert_eq!(shlex_split(r#"a"b c"d \x"#).unwrap(), vec!["ab cd", "x"]);
        assert!(shlex_split("'oops").is_err());
        assert_eq!(shlex_quote("/usr/bin/ccstats"), "/usr/bin/ccstats");
        assert_eq!(shlex_quote("/a b/it's"), r#"'/a b/it'"'"'s'"#);
    }

    #[test]
    fn whitespace_and_paths() {
        assert_eq!(split_ws(" a\x1cb  c "), vec!["a", "b", "c"]);
        assert_eq!(path_name("/a/b/"), "b");
        assert_eq!(path_name(""), "");
        assert_eq!(basename("a/b/"), "");
        assert_eq!(slice_head(&[1, 2, 3], -1), &[1, 2]);
        assert_eq!(slice_head(&[1, 2, 3], 5), &[1, 2, 3]);
    }

    #[test]
    fn neumaier_sum() {
        assert_eq!(fsum([0.1; 10]), 1.0);
        assert_eq!(fsum([1e100, 1.0, -1e100, 1.0]), 2.0);
    }
}
