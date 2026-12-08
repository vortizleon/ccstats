//! ccstats - local token and tool usage for Claude Code, Codex and pi.

mod claude;
mod cli;
mod codex;
mod init;
mod live;
mod pi;
mod plan;
mod prices;
mod py;
mod skills;
mod state;
mod statusline;
mod util;

use std::ffi::OsString;
use std::io::IsTerminal;

fn finish(res: Result<(), String>) -> ! {
    util::flush();
    match res {
        Ok(()) => std::process::exit(0),
        Err(msg) => {
            eprintln!("ccstats: {msg}");
            std::process::exit(1);
        }
    }
}

fn run_init(rest: Vec<OsString>) -> ! {
    let args = cli::parse_init(rest);
    let target = match args.target {
        Some(t) => t,
        None => {
            if !std::io::stdin().is_terminal() {
                cli::init_error("choose claude, codex, or both");
            }
            util::out("1. Claude Code\n2. Codex\n3. Both\n4. pi");
            print!("Select a client [1–4]: ");
            util::flush();
            let mut choice = String::new();
            match std::io::stdin().read_line(&mut choice) {
                Ok(0) | Err(_) => std::process::exit(1),
                Ok(_) => {}
            }
            match py::strip(&choice) {
                "1" => "claude".into(),
                "2" => "codex".into(),
                "3" => "both".into(),
                "4" => "pi".into(),
                _ => cli::init_error("choose 1, 2, 3, or 4"),
            }
        }
    };
    if (target == "codex" || target == "pi") && args.guard {
        cli::init_error("--guard is available for claude or both");
    }
    match init::run(&target, args.replace, args.guard) {
        Ok(failed) => {
            util::flush();
            std::process::exit(i32::from(failed));
        }
        Err(msg) => cli::init_error(&msg),
    }
}

fn main() {
    let args: Vec<OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == "skills") {
        use clap::Parser;
        let mut rest = vec![OsString::from("ccstats skills")];
        rest.extend(args[2..].iter().cloned());
        util::use_color(std::io::stdout().is_terminal() && !util::no_color_env());
        finish(skills::run(skills::SkillsCli::parse_from(rest)));
    }
    if args.get(1).is_some_and(|a| a == "init") {
        run_init(args[2..].to_vec());
    }
    if args.len() == 1 {
        print!("{}", cli::HELP);
        finish(Ok(()));
    }
    let a = cli::parse_main(args);
    if a.guard && a.source != "claude" {
        cli::main_error("--guard requires Claude Code");
    }
    if a.claude_footer && a.source != "claude" {
        cli::main_error("--claude-footer requires Claude Code");
    }
    if a.source == "pi" && (a.statusline || a.codex_mcp) {
        cli::main_error(
            "--statusline and --codex-mcp do not support --source pi (use ccstats init pi for the footer)",
        );
    }
    let report = cli::ReportArgs::from(&a);
    let res = if a.codex_mcp {
        codex::codex_mcp();
        Ok(())
    } else if a.claude_footer {
        statusline::statusline(true)
    } else if a.statusline {
        if a.source == "codex" {
            codex::codex_statusline(&report);
            Ok(())
        } else {
            statusline::statusline(false)
        }
    } else if a.guard {
        statusline::guard()
    } else {
        util::use_color(std::io::stdout().is_terminal() && !util::no_color_env());
        match a.source.as_str() {
            "codex" => codex::codex_report(&report),
            "pi" => pi::pi_report(&report),
            _ => claude::report(&report),
        }
        Ok(())
    };
    finish(res);
}
