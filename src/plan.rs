//! Subscription or API: which one the footer should be written for.
//!
//! On a subscription, a session costs no money until you pass your limits. What matters is how
//! much of the five-hour and weekly limits is left, and what is eating it. With an API key every
//! token is billed, so dollars matter. The footer picks its layout from this.
//!
//! Claude Code doesn't say which one a session uses, so it is worked out, first match wins:
//!
//! 1. `CCSTATS_PLAN=subscription` or `CCSTATS_PLAN=api`: you said so.
//! 2. The payload has `rate_limits`: only subscriptions get them. Not every payload carries
//!    them, so a session that has had them once is remembered as a subscription.
//! 3. What was decided earlier in this session.
//! 4. An API key or a cloud provider in the environment (`ANTHROPIC_API_KEY`,
//!    `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX`): API.
//! 5. `oauthAccount.billingType` in `~/.claude.json` names a subscription: subscription.
//!    Only that field and `hasExtraUsageEnabled` are read, once per session.
//! 6. Otherwise API: the layout that shows every number.

use crate::py::{get, get_truthy};
use crate::util;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Plan {
    Subscription,
    #[default]
    Api,
}

impl Plan {
    pub fn name(self) -> &'static str {
        match self {
            Plan::Subscription => "subscription",
            Plan::Api => "api",
        }
    }

    pub fn parse(s: &str) -> Option<Plan> {
        match s.trim().to_ascii_lowercase().as_str() {
            "subscription" | "sub" | "pro" | "max" => Some(Plan::Subscription),
            "api" => Some(Plan::Api),
            _ => None,
        }
    }
}

/// The plan, and which rule decided it (kept in the session snapshot to explain the choice).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Detected {
    pub plan: Plan,
    pub from: &'static str,
}

/// What `~/.claude.json` says about the logged-in account.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Account {
    pub subscription: bool,
    pub extra_usage: bool,
}

const API_ENV: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
];

fn has_rate_limits(d: &Value) -> bool {
    get_truthy(d, "rate_limits")
        .and_then(Value::as_object)
        .is_some_and(|m| !m.is_empty())
}

/// Read the account fields from Claude Code's config. None when there is no logged-in account.
pub fn account() -> Option<Account> {
    let dir = std::env::var("CLAUDE_CONFIG_DIR").unwrap_or_else(|_| util::home());
    let bytes = std::fs::read(util::join(&dir, ".claude.json")).ok()?;
    let cfg: Value = serde_json::from_slice(&bytes).ok()?;
    let acct = get_truthy(&cfg, "oauthAccount")?;
    let billing = get(acct, "billingType")
        .and_then(Value::as_str)
        .unwrap_or("");
    Some(Account {
        subscription: billing.contains("subscription"),
        extra_usage: get(acct, "hasExtraUsageEnabled").and_then(Value::as_bool) == Some(true),
    })
}

/// Decide the plan. `env` reads a variable; `acct` reads the account (called at most once).
pub fn detect(
    d: &Value,
    prev: Option<&Value>,
    env: &dyn Fn(&str) -> Option<String>,
    acct: &mut dyn FnMut() -> Option<Account>,
) -> Detected {
    if let Some(p) = env("CCSTATS_PLAN").as_deref().and_then(Plan::parse) {
        return Detected {
            plan: p,
            from: "CCSTATS_PLAN",
        };
    }
    if has_rate_limits(d) {
        return Detected {
            plan: Plan::Subscription,
            from: "rate limits in the payload",
        };
    }
    if let Some(p) = prev
        .and_then(|v| get(v, "plan"))
        .and_then(Value::as_str)
        .and_then(Plan::parse)
    {
        return Detected {
            plan: p,
            from: "earlier in this session",
        };
    }
    if API_ENV
        .iter()
        .any(|k| env(k).is_some_and(|v| !v.is_empty()))
    {
        return Detected {
            plan: Plan::Api,
            from: "API key or provider in the environment",
        };
    }
    if acct().is_some_and(|a| a.subscription) {
        return Detected {
            plan: Plan::Subscription,
            from: "billing type in ~/.claude.json",
        };
    }
    Detected {
        plan: Plan::Api,
        from: "default",
    }
}

/// Progress through the five-hour window, measured from when this session first saw it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Window {
    pub resets_at: f64,
    /// When this session first saw the window, and the limit's percentage then.
    pub t0: f64,
    pub p0: f64,
}

/// Seconds of history needed before a pace is projected; earlier ones are mostly noise.
pub const PACE_AFTER: f64 = 600.0;

pub const RESET_TIME_FROM: i64 = 80;
pub const SEVEN_DAY_FROM: i64 = 50;

/// A reset or projection expressed in the same format in both footers.
pub fn duration(seconds: f64) -> String {
    let mins = (seconds / 60.0).floor().max(0.0) as i64;
    match mins {
        0 => "<1m".into(),
        1..60 => format!("{mins}m"),
        _ => format!("{}h{:02}m", mins / 60, mins % 60),
    }
}

/// The window to keep: the previous one, unless the limit has reset since (a new resets_at).
pub fn window(prev: Option<Window>, resets_at: f64, pct: f64, now: f64) -> Window {
    match prev {
        Some(w) if (w.resets_at - resets_at).abs() < 1.0 => w,
        _ => Window {
            resets_at,
            t0: now,
            p0: pct,
        },
    }
}

/// Percentage points of the limit used since the session first saw this window.
pub fn session_share(w: &Window, pct: f64) -> f64 {
    (pct - w.p0).max(0.0)
}

/// When the limit would be full at the pace since the session first saw the window. None when
/// there is too little history, no progress, or the window resets first.
pub fn full_at(w: &Window, pct: f64, now: f64) -> Option<f64> {
    let elapsed = now - w.t0;
    if elapsed < PACE_AFTER || pct <= w.p0 || pct >= 100.0 {
        return None;
    }
    let rate = (pct - w.p0) / elapsed;
    let at = now + (100.0 - pct) / rate;
    (at < w.resets_at).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn rules_in_order() {
        let limits = json!({"rate_limits": {"five_hour": {"used_percentage": 5}}});
        let bare = json!({});
        let mut sub = || {
            Some(Account {
                subscription: true,
                extra_usage: false,
            })
        };
        let mut none = || None;

        // 1. the override wins over everything
        let api = |k: &str| (k == "CCSTATS_PLAN").then(|| "api".to_string());
        assert_eq!(detect(&limits, None, &api, &mut sub).plan, Plan::Api);
        // 2. rate limits in the payload
        assert_eq!(
            detect(&limits, None, &no_env, &mut none).plan,
            Plan::Subscription
        );
        // 3. remembered from an earlier payload in the session
        let prev = json!({"plan": "subscription"});
        let d = detect(&bare, Some(&prev), &no_env, &mut none);
        assert_eq!(
            (d.plan, d.from),
            (Plan::Subscription, "earlier in this session")
        );
        // 4. an API key
        let key = |k: &str| (k == "ANTHROPIC_API_KEY").then(|| "sk-x".to_string());
        assert_eq!(detect(&bare, None, &key, &mut sub).plan, Plan::Api);
        // 5. the account's billing type
        assert_eq!(
            detect(&bare, None, &no_env, &mut sub).plan,
            Plan::Subscription
        );
        // 6. nothing known
        assert_eq!(detect(&bare, None, &no_env, &mut none).from, "default");
        // an empty rate_limits object is not a signal
        let empty = json!({"rate_limits": {}});
        assert_eq!(detect(&empty, None, &no_env, &mut none).plan, Plan::Api);
    }

    #[test]
    fn the_account_is_read_only_when_needed() {
        let limits = json!({"rate_limits": {"five_hour": {"used_percentage": 5}}});
        let mut reads = 0;
        let mut count = || {
            reads += 1;
            None
        };
        detect(&limits, None, &no_env, &mut count);
        assert_eq!(reads, 0);
    }

    #[test]
    fn window_share_and_pace() {
        let reset = 10_000.0;
        let w = window(None, reset, 20.0, 1_000.0);
        assert_eq!(
            w,
            Window {
                resets_at: reset,
                t0: 1_000.0,
                p0: 20.0
            }
        );
        // the same window carries over; a new resets_at starts again
        assert_eq!(window(Some(w), reset, 30.0, 2_000.0), w);
        assert_eq!(window(Some(w), reset + 18_000.0, 1.0, 11_000.0).p0, 1.0);

        assert_eq!(session_share(&w, 38.0), 18.0);
        // too early to project
        assert_eq!(full_at(&w, 30.0, 1_500.0), None);
        // 20% → 60% in 2000 s: 40 more points take 2000 s, before the reset at 10000
        assert_eq!(full_at(&w, 60.0, 3_000.0), Some(5_000.0));
        // at a slow pace the window resets first
        assert_eq!(full_at(&w, 21.0, 3_000.0), None);
    }
}
