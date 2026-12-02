//! List prices from ccstats-prices.toml ($ per million tokens).
//!
//! The file is read from the directory of the (symlink-resolved) binary, like the Python script.
//! When no file sits there, the copy built into the binary is used, so `cargo install` works.

use crate::util;
use chrono::{Local, NaiveDate};
use regex::Regex;
use std::sync::OnceLock;
use toml::{Table, Value};

pub const PRICE_FILE_NAME: &str = "ccstats-prices.toml";
const EMBEDDED: &str = include_str!("../ccstats-prices.toml");

static PRICES: OnceLock<Table> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rates {
    pub inp: f64,
    pub cw: f64,
    pub cr: f64,
    pub out: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub base: Rates,
    /// Prompts (input + cache) over `over` tokens use these rates instead.
    pub long: Option<(f64, Rates)>,
}

impl Price {
    /// The rates for a prompt of `prompt` tokens (input + cache write + cache read).
    pub fn rates_for(&self, prompt: f64) -> Rates {
        match self.long {
            Some((over, tier)) if prompt > over => tier,
            _ => self.base,
        }
    }
}

/// A broken or unreadable file means no prices (the report warns), never a crash.
pub fn parse_table(text: &str) -> Table {
    text.parse::<Table>().unwrap_or_default()
}

fn load() -> &'static Table {
    PRICES.get_or_init(|| {
        let path = util::exe_dir().map(|d| d.join(PRICE_FILE_NAME));
        match path {
            Some(p) if p.exists() => std::fs::read_to_string(&p)
                .map(|t| parse_table(&t))
                .unwrap_or_default(),
            _ => parse_table(EMBEDDED),
        }
    })
}

fn number(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Integer(i)) => *i as f64,
        Some(Value::Float(f)) => *f,
        _ => 0.0,
    }
}

fn rates(t: &Table) -> Rates {
    Rates {
        inp: number(t.get("in")),
        cw: number(t.get("cw")),
        cr: number(t.get("cr")),
        out: number(t.get("out")),
    }
}

fn base_model(model: &str) -> String {
    static TAG: OnceLock<Regex> = OnceLock::new();
    static DATED: OnceLock<Regex> = OnceLock::new();
    let tag = TAG.get_or_init(|| Regex::new(r"\[.*\]$").expect("valid regex"));
    let dated = DATED.get_or_init(|| Regex::new(r"-\d{8}$").expect("valid regex"));
    let base = tag.replacen(model, 1, "");
    dated.replacen(&base, 1, "").into_owned()
}

/// Exact model id, or the id with a dated suffix (-20251001) or a [1m] tag removed. No loose
/// prefix match: an unknown model such as claude-opus-5-6 returns None so it is reported.
pub fn price_in(table: &Table, model: &str) -> Option<Price> {
    if model.is_empty() {
        return None;
    }
    let models = table.get("models")?.as_table()?;
    let entry = models.get(&base_model(model))?.as_table()?;
    let long = entry
        .get("long")
        .and_then(Value::as_table)
        .filter(|t| !t.is_empty())
        .map(|t| (number(t.get("over")), rates(t)));
    Some(Price {
        base: rates(entry),
        long,
    })
}

pub fn price_for(model: &str) -> Option<Price> {
    price_in(load(), model)
}

pub fn cost_with(p: &Price, inn: f64, cw: f64, cr: f64, out: f64) -> f64 {
    let r = p.rates_for(inn + cw + cr);
    (inn * r.inp + cw * r.cw + cr * r.cr + out * r.out) / 1e6
}

/// Cost of one model call, or None when the model has no price.
pub fn entry_cost(model: &str, inn: f64, cw: f64, cr: f64, out: f64) -> Option<f64> {
    price_for(model).map(|p| cost_with(&p, inn, cw, cr, out))
}

/// Days since last_verified, or None if missing or unreadable.
pub fn age_days_in(table: &Table) -> Option<i64> {
    let s = table.get("last_verified")?.as_str()?;
    let date = NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?;
    let now = Local::now().naive_local();
    let delta = now - date.and_hms_opt(0, 0, 0)?;
    let micros = delta.num_microseconds()?;
    Some(micros.div_euclid(86_400_000_000))
}

pub fn prices_age_days() -> Option<i64> {
    age_days_in(load())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Table {
        parse_table(
            r#"
last_verified = "2000-01-01"
[models."claude-opus-4-5"]
in = 5
cw = 6.25
cr = 0.5
out = 25
[models."claude-haiku-5-5"]
in = 0.1
cw = 0.125
cr = 0.01
out = 0.5
long = { over = 100000, in = 0.5, cw = 0.625, cr = 0.05, out = 2.5 }
"#,
        )
    }

    #[test]
    fn matching_rules() {
        let t = table();
        assert!(price_in(&t, "claude-opus-4-5").is_some());
        assert!(price_in(&t, "claude-opus-4-5-20251001").is_some());
        assert!(price_in(&t, "claude-opus-4-5[1m]").is_some());
        assert!(price_in(&t, "claude-opus-4-5-20251001[1m]").is_some());
        assert!(price_in(&t, "claude-opus-4-5-6").is_none());
        assert!(price_in(&t, "claude-opus-4").is_none());
        assert!(price_in(&t, "").is_none());
    }

    #[test]
    fn long_context_tier() {
        let t = table();
        let p = price_in(&t, "claude-haiku-5-5").unwrap();
        let short = cost_with(&p, 1000.0, 0.0, 0.0, 1000.0);
        assert!((short - (1000.0 * 0.1 + 1000.0 * 0.5) / 1e6).abs() < 1e-15);
        let long = cost_with(&p, 200_000.0, 0.0, 0.0, 0.0);
        assert!((long - 200_000.0 * 0.5 / 1e6).abs() < 1e-15);
        // exactly at the threshold stays on the base rate
        let edge = cost_with(&p, 100_000.0, 0.0, 0.0, 0.0);
        assert!((edge - 100_000.0 * 0.1 / 1e6).abs() < 1e-15);
    }

    #[test]
    fn stale_and_broken_tables() {
        assert!(age_days_in(&table()).unwrap() > 60);
        assert_eq!(age_days_in(&parse_table("not = [valid")), None);
        assert_eq!(
            age_days_in(&parse_table("last_verified = 2026-01-01")),
            None
        );
        assert!(price_in(&parse_table("broken ="), "claude-opus-4-5").is_none());
    }

    #[test]
    fn embedded_table_parses() {
        let t = parse_table(EMBEDDED);
        assert!(price_in(&t, "claude-opus-5-5").is_some());
        assert!(age_days_in(&t).is_some());
    }
}
