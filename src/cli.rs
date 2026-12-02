//! Command-line parsing. clap does the parsing; help and error text match the Python
//! argparse output byte for byte so scripts and docs keep working.

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{ArgAction, ArgGroup, Parser};
use std::ffi::OsString;

pub const HELP: &str = "usage: ccstats [-h] [--days DAYS] [--hours HOURS] [--top TOP] [--rows ROWS]
               [--session SESSION] [--source {claude,codex,pi}]
               [--statusline | --claude-footer | --guard | --codex-mcp]

ccstats - local token and tool usage for Claude Code, Codex and pi.

  ccstats init [claude|codex|both|pi]   configure the live status line or pi footer
  ccstats --source claude          Claude Code history, last 24 hours
  ccstats --source codex           Codex history, last 24 hours
  ccstats --source pi              pi session history, last 24 hours
  ccstats --claude-footer   full Claude Code footer (reads JSON on stdin)
  ccstats --statusline   Claude Code usage row for custom wrappers (reads JSON on stdin)
  ccstats --statusline --source codex   print a local Codex session summary
  ccstats --codex-mcp    serve the live Codex CLI footer over stdio MCP
  ccstats --guard        PreToolUse hook for Bash: asks you when the same command
                         repeats CCSTATS_REPEAT_LIMIT times (default 10) in a session

Claude Code cost: the statusline payload can contain cost.total_cost_usd. Transcripts have no cost,
so the report estimates it from the token counts and the list prices in ccstats-prices.toml (marked ~).
Cache writes are priced at the 5-minute rate.

Token columns come from local usage records. Codex report input excludes cache reads
and writes, and reasoning tokens are included in output.
Columns marked ~ are estimates (chars / 4):
  ctx~     context visible in the transcript, such as instructions and skill listings
  tool~    tool inputs + tool results
  re-read~ that content x the API calls after it (what it costs to keep it in context)

The Claude Code statusline and guard read transcripts incrementally: each session keeps a byte
offset and running totals in ~/.claude/cache/ccstats/<session>.json.
Set NO_COLOR=1 to turn colours off.

options:
  -h, --help            show this help message and exit
  --days DAYS
  --hours HOURS
  --top TOP             sessions to break down (default 3)
  --rows ROWS           rows per breakdown table
  --session SESSION     filter by session ID or prefix
  --source {claude,codex,pi}
                        client to report on (default: claude)
  --statusline
  --claude-footer
  --guard
  --codex-mcp
";

const USAGE: &str = "usage: ccstats [-h] [--days DAYS] [--hours HOURS] [--top TOP] [--rows ROWS]
               [--session SESSION] [--source {claude,codex,pi}]
               [--statusline | --claude-footer | --guard | --codex-mcp]
";

pub const INIT_HELP: &str =
    "usage: ccstats init [-h] [--guard] [--replace] [{claude,codex,both,pi}]

Configure the live status line.

positional arguments:
  {claude,codex,both,pi}

options:
  -h, --help            show this help message and exit
  --guard               also enable the Claude Code repeat-command prompt
  --replace             replace an existing status line
";

const INIT_USAGE: &str =
    "usage: ccstats init [-h] [--guard] [--replace] [{claude,codex,both,pi}]\n";

const LONG_OPTIONS: &[&str] = &[
    "--help",
    "--days",
    "--hours",
    "--top",
    "--rows",
    "--session",
    "--source",
    "--statusline",
    "--claude-footer",
    "--guard",
    "--codex-mcp",
];
const INIT_LONG_OPTIONS: &[&str] = &["--help", "--guard", "--replace"];

/// Python `float(str)`.
fn parse_float(s: &str) -> Result<f64, String> {
    let t = crate::py::strip(s);
    let bytes: Vec<char> = t.chars().collect();
    let mut clean = String::new();
    for (i, c) in bytes.iter().enumerate() {
        if *c == '_' {
            let ok = i > 0
                && i + 1 < bytes.len()
                && bytes[i - 1].is_ascii_digit()
                && bytes[i + 1].is_ascii_digit();
            if !ok {
                return Err("invalid float value".into());
            }
        } else {
            clean.push(*c);
        }
    }
    clean
        .parse::<f64>()
        .map_err(|_| "invalid float value".into())
}

fn parse_int(s: &str) -> Result<i64, String> {
    crate::statusline::parse_int(s).map_err(|_| "invalid int value".into())
}

#[derive(Parser, Debug)]
#[command(
    name = "ccstats",
    disable_help_flag = true,
    disable_version_flag = true,
    infer_long_args = true,
    args_override_self = true,
    allow_negative_numbers = true,
    group(ArgGroup::new("mode").multiple(false).args(["statusline", "claude_footer", "guard", "codex_mcp"]))
)]
pub struct Cli {
    #[arg(short = 'h', long = "help", action = ArgAction::SetTrue)]
    pub help: bool,
    #[arg(long, value_parser = parse_float, default_value_t = 1.0)]
    pub days: f64,
    #[arg(long, value_parser = parse_float)]
    pub hours: Option<f64>,
    #[arg(long, value_parser = parse_int, default_value_t = 3)]
    pub top: i64,
    #[arg(long, value_parser = parse_int, default_value_t = 15)]
    pub rows: i64,
    #[arg(long)]
    pub session: Option<String>,
    #[arg(long, value_parser = ["claude", "codex", "pi"], default_value = "claude")]
    pub source: String,
    #[arg(long)]
    pub statusline: bool,
    #[arg(long)]
    pub claude_footer: bool,
    #[arg(long)]
    pub guard: bool,
    #[arg(long)]
    pub codex_mcp: bool,
}

#[derive(Parser, Debug)]
#[command(
    name = "ccstats init",
    disable_help_flag = true,
    disable_version_flag = true,
    infer_long_args = true,
    args_override_self = true
)]
pub struct InitCli {
    #[arg(short = 'h', long = "help", action = ArgAction::SetTrue)]
    pub help: bool,
    #[arg(value_parser = ["claude", "codex", "both", "pi"])]
    pub target: Option<String>,
    #[arg(long)]
    pub guard: bool,
    #[arg(long)]
    pub replace: bool,
}

/// The report options shared by every source.
#[derive(Debug, Clone, Default)]
pub struct ReportArgs {
    pub days: f64,
    pub hours: Option<f64>,
    pub top: i64,
    pub rows: i64,
    pub session: Option<String>,
}

impl From<&Cli> for ReportArgs {
    fn from(c: &Cli) -> Self {
        ReportArgs {
            days: c.days,
            hours: c.hours,
            top: c.top,
            rows: c.rows,
            session: c.session.clone(),
        }
    }
}

/// Print an argparse-style error and exit with status 2.
pub fn fail(usage: &str, prog: &str, msg: &str) -> ! {
    crate::util::flush();
    eprintln!("{usage}{prog}: error: {msg}");
    std::process::exit(2);
}

/// argparse rejects an abbreviation that matches several long options.
fn check_ambiguous(args: &[OsString], options: &[&str], usage: &str, prog: &str) {
    for a in args {
        let a = a.to_string_lossy();
        if a == "--" {
            break;
        }
        if !a.starts_with("--") || a.len() <= 2 {
            continue;
        }
        let name = a.split('=').next().unwrap_or(&a);
        if options.contains(&name) {
            continue;
        }
        let matches: Vec<&str> = options
            .iter()
            .copied()
            .filter(|o| o.starts_with(name))
            .collect();
        if matches.len() > 1 {
            fail(
                usage,
                prog,
                &format!(
                    "ambiguous option: {name} could match {}",
                    matches.join(", ")
                ),
            );
        }
    }
}

fn arg_name(err: &clap::Error) -> String {
    match err.get(ContextKind::InvalidArg) {
        Some(ContextValue::String(s)) => {
            let s = s.split(' ').next().unwrap_or(s);
            if s.starts_with('<') || s.starts_with('[') {
                s.trim_matches(['<', '>', '[', ']', '.']).to_lowercase()
            } else {
                s.to_string()
            }
        }
        _ => String::new(),
    }
}

fn context_str(err: &clap::Error, kind: ContextKind) -> Option<String> {
    match err.get(kind) {
        Some(ContextValue::String(s)) => Some(s.clone()),
        Some(ContextValue::Strings(v)) => v.first().cloned(),
        _ => None,
    }
}

/// Translate a clap error into the argparse message.
fn argparse_message(err: &clap::Error, args: &[OsString], choices: &[(&str, &str)]) -> String {
    let name = arg_name(err);
    let value = context_str(err, ContextKind::InvalidValue).unwrap_or_default();
    match err.kind() {
        ErrorKind::UnknownArgument => {
            let a = context_str(err, ContextKind::InvalidArg).unwrap_or_default();
            format!("unrecognized arguments: {a}")
        }
        ErrorKind::InvalidValue if value.is_empty() => {
            format!("argument {name}: expected one argument")
        }
        ErrorKind::InvalidValue => {
            let opts = choices
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, c)| *c)
                .unwrap_or("");
            format!("argument {name}: invalid choice: '{value}' (choose from {opts})")
        }
        ErrorKind::ValueValidation => {
            let what = if name == "--top" || name == "--rows" {
                "int"
            } else {
                "float"
            };
            format!("argument {name}: invalid {what} value: '{value}'")
        }
        ErrorKind::ArgumentConflict => {
            let prior = context_str(err, ContextKind::PriorArg).unwrap_or_default();
            let prior = prior.split(' ').next().unwrap_or("").to_string();
            // argparse names the later option first
            let (first, second) = if position(args, &name) < position(args, &prior) {
                (prior, name)
            } else {
                (name, prior)
            };
            format!("argument {first}: not allowed with argument {second}")
        }
        ErrorKind::TooManyValues | ErrorKind::NoEquals => {
            format!("argument {name}: ignored explicit argument '{value}'")
        }
        _ => {
            let text = err.render().to_string();
            text.lines()
                .next()
                .unwrap_or("")
                .trim_start_matches("error: ")
                .to_string()
        }
    }
}

/// Index of the first argument that spells `option` (or an abbreviation of it).
fn position(args: &[OsString], option: &str) -> usize {
    args.iter()
        .position(|a| {
            let a = a.to_string_lossy();
            let name = a.split('=').next().unwrap_or("");
            name.len() > 2 && option.starts_with(name)
        })
        .unwrap_or(usize::MAX)
}

fn wants_help(args: &[OsString], options: &[&str]) -> bool {
    for a in args {
        let a = a.to_string_lossy();
        if a == "--" {
            break;
        }
        if a == "-h" {
            return true;
        }
        if a.len() > 2 && a.starts_with("--") {
            let matches: Vec<&&str> = options
                .iter()
                .filter(|o| o.starts_with(a.as_ref()))
                .collect();
            if a == "--help" || (matches.len() == 1 && *matches[0] == "--help") {
                return true;
            }
        }
    }
    false
}

pub fn parse_main(args: Vec<OsString>) -> Cli {
    let rest = &args[1..];
    check_ambiguous(rest, LONG_OPTIONS, USAGE, "ccstats");
    if wants_help(rest, LONG_OPTIONS) {
        print!("{HELP}");
        crate::util::flush();
        std::process::exit(0);
    }
    match Cli::try_parse_from(&args) {
        Ok(c) => c,
        Err(e) => fail(
            USAGE,
            "ccstats",
            &argparse_message(&e, &args, &[("--source", "'claude', 'codex', 'pi'")]),
        ),
    }
}

pub fn main_error(msg: &str) -> ! {
    fail(USAGE, "ccstats", msg)
}

pub fn parse_init(rest: Vec<OsString>) -> InitCli {
    check_ambiguous(&rest, INIT_LONG_OPTIONS, INIT_USAGE, "ccstats init");
    if wants_help(&rest, INIT_LONG_OPTIONS) {
        print!("{INIT_HELP}");
        crate::util::flush();
        std::process::exit(0);
    }
    let mut argv = vec![OsString::from("ccstats init")];
    argv.extend(rest);
    match InitCli::try_parse_from(&argv) {
        Ok(c) => c,
        Err(e) => fail(
            INIT_USAGE,
            "ccstats init",
            &argparse_message(&e, &argv, &[("target", "'claude', 'codex', 'both', 'pi'")]),
        ),
    }
}

pub fn init_error(msg: &str) -> ! {
    fail(INIT_USAGE, "ccstats init", msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, String> {
        let argv: Vec<OsString> = std::iter::once("ccstats")
            .chain(args.iter().copied())
            .map(OsString::from)
            .collect();
        Cli::try_parse_from(&argv)
            .map_err(|e| argparse_message(&e, &argv, &[("--source", "'claude', 'codex', 'pi'")]))
    }

    #[test]
    fn report_flags() {
        let c = parse(&[
            "--days",
            "7",
            "--top",
            "0",
            "--sess",
            "abc",
            "--source=codex",
        ])
        .unwrap();
        assert_eq!(
            (c.days, c.top, c.session.as_deref(), c.source.as_str()),
            (7.0, 0, Some("abc"), "codex")
        );
        let c = parse(&[
            "--hours", "1_0", "--rows", "-1", "--days", "2", "--days", "3",
        ])
        .unwrap();
        assert_eq!((c.hours, c.rows, c.days), (Some(10.0), -1, 3.0));
        assert!(parse(&["--stat"]).unwrap().statusline);
    }

    #[test]
    fn error_messages() {
        assert_eq!(
            parse(&["--source", "x"]).unwrap_err(),
            "argument --source: invalid choice: 'x' (choose from 'claude', 'codex', 'pi')"
        );
        assert_eq!(
            parse(&["--days", "x"]).unwrap_err(),
            "argument --days: invalid float value: 'x'"
        );
        assert_eq!(
            parse(&["--top", "1.5"]).unwrap_err(),
            "argument --top: invalid int value: '1.5'"
        );
        assert_eq!(
            parse(&["--statusline", "--guard"]).unwrap_err(),
            "argument --guard: not allowed with argument --statusline"
        );
        assert_eq!(parse(&["foo"]).unwrap_err(), "unrecognized arguments: foo");
        assert_eq!(
            parse(&["--days"]).unwrap_err(),
            "argument --days: expected one argument"
        );
    }

    #[test]
    fn floats_like_python() {
        assert_eq!(parse_float(" 2.5 "), Ok(2.5));
        assert_eq!(parse_float("1e3"), Ok(1000.0));
        assert!(parse_float("1__0").is_err());
        assert!(parse_float("abc").is_err());
    }
}
