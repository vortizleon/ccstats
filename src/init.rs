//! `ccstats init`: point Claude Code, Codex or pi at ccstats.

use crate::codex::codex_home;
use crate::pi::{PI_FOOTER_NAME, pi_agent_dir};
use crate::py::{self, get};
use crate::util::{self, out};
use serde_json::{Map, Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const PI_FOOTER_FILE: &str = "pi-footer.ts";
const EMBEDDED_PI_FOOTER: &str = include_str!("../pi-footer.ts");
const FEATURE: &str = "tui_extensions_statusline";

/// `pathlib.Path(p)` normalisation: repeated separators and "." components dropped.
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        if c != Component::CurDir {
            out.push(c.as_os_str());
        }
    }
    out
}

/// `Path.resolve()` (non-strict): resolve symlinks of the part that exists.
pub fn resolve(p: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(p) {
        return real;
    }
    match (p.parent(), p.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => resolve(parent).join(name),
        _ => normalize(p),
    }
}

fn is_ccstats_command(command: &str, executable: &Path, option: &str) -> bool {
    let Ok(args) = py::shlex_split(command) else {
        return false;
    };
    args.len() == 2
        && args[1] == option
        && (args[0] == executable.to_string_lossy() || py::path_name(&args[0]) == "ccstats")
}

fn command_of(v: Option<&Value>) -> String {
    v.and_then(|x| get(x, "command"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// Apply the Claude Code edits to parsed settings.json. Returns the messages to print.
pub fn edit_claude_settings(
    settings: &mut Map<String, Value>,
    executable: &Path,
    replace: bool,
    guard_hook: bool,
) -> Result<Vec<String>, String> {
    let mut messages = Vec::new();
    let launcher = py::shlex_quote(&executable.to_string_lossy());
    let current = settings.get("statusLine").cloned();
    let current_command = command_of(current.as_ref().filter(|c| py::truthy(c)));
    let known_footer = ["--statusline", "--claude-footer"]
        .iter()
        .any(|opt| is_ccstats_command(&current_command, executable, opt));
    if py::truthy_opt(current.as_ref()) && !replace && !known_footer {
        messages.push(
            "Claude Code: kept your existing status line. Use --replace to select ccstats.".into(),
        );
    } else {
        let mut line = match current {
            Some(Value::Object(m)) => m,
            Some(v) if py::truthy(&v) => return Err("statusLine is not a JSON object".into()),
            _ => Map::new(),
        };
        line.insert("type".into(), json!("command"));
        line.insert(
            "command".into(),
            json!(format!("{launcher} --claude-footer")),
        );
        line.entry("refreshInterval").or_insert(json!(5));
        settings.insert("statusLine".into(), Value::Object(line));
        messages.push("Claude Code: selected the ccstats status line.".into());
    }

    if guard_hook {
        let hooks = settings.entry("hooks").or_insert(json!({}));
        let hooks = hooks.as_object_mut().ok_or("hooks is not a JSON object")?;
        let entries = hooks.entry("PreToolUse").or_insert(json!([]));
        let entries = entries
            .as_array_mut()
            .ok_or("hooks.PreToolUse is not a JSON array")?;
        let command = format!("{launcher} --guard");
        let mut found = false;
        'outer: for entry in entries.iter_mut() {
            if get(entry, "matcher").and_then(Value::as_str) != Some("Bash") {
                continue;
            }
            let Some(list) = entry.get_mut("hooks").and_then(Value::as_array_mut) else {
                continue;
            };
            for hook in list.iter_mut() {
                let cmd = command_of(Some(hook));
                if is_ccstats_command(&cmd, executable, "--guard") {
                    if let Some(h) = hook.as_object_mut() {
                        h.insert("command".into(), json!(command));
                    }
                    found = true;
                    break 'outer;
                }
            }
        }
        if !found {
            entries.push(
                json!({"matcher": "Bash", "hooks": [{"type": "command", "command": command}]}),
            );
        }
        messages.push("Claude Code: enabled the repeat-command prompt.".into());
    }
    Ok(messages)
}

/// Write settings like `json.dump(indent=2, ensure_ascii=False)` plus a newline, atomically,
/// keeping the file's permissions (a new file gets 0600, like Python's NamedTemporaryFile).
fn write_claude_settings(path: &Path, settings: &Value) -> Result<(), String> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let dir = path.parent().ok_or("settings path has no parent")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let staged = dir.join(format!(".ccstats-settings-{}.tmp", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&staged)?;
        f.write_all(py::dumps_indent(settings).as_bytes())?;
        f.write_all(b"\n")?;
        drop(f);
        if let Ok(meta) = std::fs::metadata(path) {
            let mode = meta.permissions().mode() & 0o777;
            std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(mode))?;
        }
        std::fs::rename(&staged, path)
    })();
    let _ = std::fs::remove_file(&staged);
    result.map_err(|e| e.to_string())
}

pub fn init_claude_at(
    config: &Path,
    executable: &Path,
    replace: bool,
    guard_hook: bool,
) -> Result<(), String> {
    let config = resolve(config);
    let original: Value = if config.exists() {
        let text = std::fs::read_to_string(&config).map_err(|e| e.to_string())?;
        serde_json::from_str(&text).map_err(|e| e.to_string())?
    } else {
        json!({})
    };
    let Value::Object(mut settings) = original.clone() else {
        return Err("settings.json is not a JSON object".into());
    };
    let messages = edit_claude_settings(&mut settings, executable, replace, guard_hook)?;
    for m in &messages {
        out(m);
    }
    let settings = Value::Object(settings);
    if !py::py_eq(&settings, &original) {
        write_claude_settings(&config, &settings)?;
    }
    Ok(())
}

fn init_claude(executable: &Path, replace: bool, guard_hook: bool) -> Result<(), String> {
    let config = PathBuf::from(util::home())
        .join(".claude")
        .join("settings.json");
    init_claude_at(&config, executable, replace, guard_hook)
}

// ---- Codex ----------------------------------------------------------------------------

/// `shutil.which`.
fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").unwrap_or_else(|_| "/bin:/usr/bin".into());
    for dir in path.split(':') {
        let dir = if dir.is_empty() { "." } else { dir };
        let candidate = Path::new(dir).join(name);
        if candidate.is_file() && executable_ok(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn executable_ok(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: c is a valid NUL-terminated path; access() only reads it.
    unsafe { libc::access(c.as_ptr(), libc::X_OK) == 0 }
}

fn toml_to_json(v: &toml::Value) -> Value {
    match v {
        toml::Value::String(s) => json!(s),
        toml::Value::Integer(i) => json!(i),
        toml::Value::Float(f) => json!(f),
        toml::Value::Boolean(b) => json!(b),
        toml::Value::Datetime(d) => json!(d.to_string()),
        toml::Value::Array(a) => Value::Array(a.iter().map(toml_to_json).collect()),
        toml::Value::Table(t) => Value::Object(
            t.iter()
                .map(|(k, v)| (k.clone(), toml_to_json(v)))
                .collect(),
        ),
    }
}

/// The config edits init codex wants, as (keyPath, value); empty when nothing changes.
/// Err(None) means "keep the user's footer"; Err(Some(msg)) is an error.
pub fn codex_updates(
    settings: &Value,
    executable: &Path,
    replace: bool,
) -> Result<Vec<(String, Value)>, Option<String>> {
    let empty = json!({});
    let exe = executable.to_string_lossy().to_string();
    let mut server = json!({"command": exe, "args": ["--codex-mcp"]});
    let provider = json!({"server": "ccstats", "tool": "statusline"});
    let current_server = get(settings, "mcp_servers")
        .unwrap_or(&empty)
        .get("ccstats")
        .cloned();
    let current_provider = get(settings, "tui")
        .unwrap_or(&empty)
        .get("status_line_provider")
        .cloned();
    let owns_server = current_server.as_ref().is_some_and(|cs| {
        let cmd = get(cs, "command");
        py::truthy(cs)
            && (cmd.is_some_and(|c| py::py_eq(c, &json!(exe)))
                || py::path_name(cmd.and_then(Value::as_str).unwrap_or("")) == "ccstats")
            && get(cs, "args").is_some_and(|a| py::py_eq(a, &server["args"]))
    });
    if current_server.is_some() && !owns_server && !replace {
        return Err(Some(
            "an MCP server already uses the ccstats name. Use --replace to replace it".into(),
        ));
    }
    let provider_ok = match &current_provider {
        None => true,
        Some(Value::String(s)) if s == "default" => true,
        Some(p) => py::py_eq(p, &provider),
    };
    if !provider_ok && !replace {
        return Err(None);
    }
    if owns_server && let Some(Value::Object(cs)) = &current_server {
        let mut merged = cs.clone();
        for (k, v) in server.as_object().into_iter().flatten() {
            merged.insert(k.clone(), v.clone());
        }
        if merged.get("enabled") == Some(&json!(false)) {
            merged.insert("enabled".into(), json!(true));
        }
        server = Value::Object(merged);
    }
    let current_feature = get(settings, "features")
        .unwrap_or(&empty)
        .get(FEATURE)
        .cloned();
    let values = [
        ("mcp_servers.ccstats".to_string(), current_server, server),
        (format!("features.{FEATURE}"), current_feature, json!(true)),
        (
            "tui.status_line_provider".to_string(),
            current_provider,
            provider,
        ),
    ];
    Ok(values
        .into_iter()
        .filter(|(_, current, wanted)| !current.as_ref().is_some_and(|c| py::py_eq(c, wanted)))
        .map(|(k, _, wanted)| (k, wanted))
        .collect())
}

/// Write config edits through `codex app-server`, so Codex owns the TOML formatting.
fn write_codex_settings(
    cli: &Path,
    config: &Path,
    updates: &[(String, Value)],
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut child = Command::new(cli)
        .args(["app-server", "--listen", "stdio://"])
        .env("CODEX_HOME", config.parent().unwrap_or(Path::new(".")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let (tx, rx) = mpsc::channel::<Option<String>>();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => {
                    let _ = tx.send(None);
                    break;
                }
                Ok(_) => {
                    if tx.send(Some(line)).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut request =
        |method: &str, params: Option<Value>, id: Option<i64>| -> Result<(), String> {
            let mut message = Map::new();
            message.insert("jsonrpc".into(), json!("2.0"));
            message.insert("method".into(), json!(method));
            if let Some(p) = params {
                message.insert("params".into(), p);
            }
            if let Some(i) = id {
                message.insert("id".into(), json!(i));
            }
            let line = format!("{}\n", py::dumps(&Value::Object(message), true));
            stdin
                .write_all(line.as_bytes())
                .map_err(|e| e.to_string())?;
            stdin.flush().map_err(|e| e.to_string())?;
            let Some(id) = id else { return Ok(()) };
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                let line = match rx.recv_timeout(left) {
                    Ok(Some(line)) => line,
                    Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err("Codex app server closed during setup".into());
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => return Err(String::new()),
                };
                let response: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
                let response = response
                    .as_object()
                    .ok_or("unexpected reply from the Codex app server")?;
                if !response.get("id").is_some_and(|r| py::py_eq(r, &json!(id))) {
                    continue;
                }
                if let Some(err) = response.get("error") {
                    let msg = get(err, "message").map_or_else(
                        || "Codex rejected the configuration".to_string(),
                        py::py_str,
                    );
                    return Err(msg);
                }
                return Ok(());
            }
        };
    let result = (|| {
        request(
            "initialize",
            Some(json!({"clientInfo": {"name": "ccstats", "version": "1.0"}})),
            Some(1),
        )?;
        request("initialized", None, None)?;
        let edits: Vec<Value> = updates
            .iter()
            .map(|(k, v)| json!({"keyPath": k, "value": v, "mergeStrategy": "replace"}))
            .collect();
        request(
            "config/batchWrite",
            Some(json!({"filePath": config.to_string_lossy(), "edits": edits})),
            Some(2),
        )
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn run_with_timeout(
    cli: &Path,
    args: &[&str],
    env_home: &Path,
    secs: u64,
) -> Result<std::process::Output, String> {
    let mut child = Command::new(cli)
        .args(args)
        .env("CODEX_HOME", env_home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let (tx, rx) = mpsc::channel();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    std::thread::spawn(move || {
        use std::io::Read;
        let mut o = Vec::new();
        let mut e = Vec::new();
        let err_thread = std::thread::spawn(move || {
            if let Some(s) = stderr.as_mut() {
                let _ = s.read_to_end(&mut e);
            }
            e
        });
        if let Some(s) = stdout.as_mut() {
            let _ = s.read_to_end(&mut o);
        }
        let e = err_thread.join().unwrap_or_default();
        let _ = tx.send((o, e));
    });
    match rx.recv_timeout(Duration::from_secs(secs)) {
        Ok((stdout, stderr)) => {
            let status = child.wait().map_err(|e| e.to_string())?;
            Ok(std::process::Output {
                status,
                stdout,
                stderr,
            })
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            let shown: Vec<String> = std::iter::once(cli.to_string_lossy().to_string())
                .chain(args.iter().map(|a| a.to_string()))
                .map(|a| py::py_repr(&json!(a)))
                .collect();
            Err(format!(
                "Command '[{}]' timed out after {secs} seconds",
                shown.join(", ")
            ))
        }
    }
}

fn init_codex(executable: &Path, replace: bool) -> Result<(), String> {
    let cli = which("codex").ok_or("install the Codex CLI and put it on your PATH")?;
    let config = resolve(&codex_home()).join("config.toml");
    let home = config.parent().unwrap_or(Path::new(".")).to_path_buf();
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    let settings = if config.exists() {
        let text = std::fs::read_to_string(&config).map_err(|e| e.to_string())?;
        let table: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| e.message().to_string())?;
        toml_to_json(&toml::Value::Table(table))
    } else {
        json!({})
    };
    let features = run_with_timeout(&cli, &["features", "list"], &home, 10)?;
    if !features.status.success() {
        let err = String::from_utf8_lossy(&features.stderr);
        let err = py::strip(&err);
        return Err(if err.is_empty() {
            "could not read Codex CLI features".into()
        } else {
            err.to_string()
        });
    }
    let listed = String::from_utf8_lossy(&features.stdout);
    if !util::text_lines(&listed)
        .iter()
        .any(|l| py::split_ws(l).first() == Some(&FEATURE))
    {
        return Err("update to a Codex CLI with custom status-line support".into());
    }
    let updates = match codex_updates(&settings, executable, replace) {
        Ok(u) => u,
        Err(None) => {
            out("Codex: kept your existing footer. Use --replace to select ccstats.");
            return Ok(());
        }
        Err(Some(e)) => return Err(e),
    };
    if !updates.is_empty() {
        write_codex_settings(&cli, &config, &updates)?;
    }
    out("Codex: selected the ccstats footer.");
    Ok(())
}

// ---- pi -------------------------------------------------------------------------------

/// The footer extension shipped next to the binary, or the copy built into it.
fn pi_footer_source() -> String {
    util::exe_dir()
        .map(|d| d.join(PI_FOOTER_FILE))
        .filter(|p| p.exists())
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_else(|| EMBEDDED_PI_FOOTER.to_string())
}

/// Copy the footer extension into pi's extensions folder. pi loads every .ts file there, and
/// two footers would fight over the status area, so an existing footer is kept unless
/// --replace renames it aside.
pub fn init_pi_at(ext_dir: &Path, wanted: &str, replace: bool) -> Result<(), String> {
    let ext_dir = normalize(ext_dir);
    let target = ext_dir.join(PI_FOOTER_NAME);
    let mut rivals: Vec<PathBuf> = Vec::new();
    if ext_dir.exists() {
        let mut files: Vec<(String, PathBuf)> = util::list_dir(&ext_dir)
            .into_iter()
            .filter(|(n, _)| n.ends_with(".ts"))
            .collect();
        files.sort();
        for (name, path) in files {
            if name == PI_FOOTER_NAME {
                continue;
            }
            let text = util::read_lossy(&path).map_err(|e| e.to_string())?;
            if text.contains("setFooter") {
                rivals.push(path);
            }
        }
    }
    let name = |p: &PathBuf| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    if !rivals.is_empty() && !replace {
        let names: Vec<String> = rivals.iter().map(name).collect();
        out(&format!(
            "pi: kept your existing footer ({}). Use --replace to select ccstats.",
            names.join(", ")
        ));
        return Ok(());
    }
    if rivals.is_empty() && target.exists() {
        let current = std::fs::read(&target).map_err(|e| e.to_string())?;
        let current = String::from_utf8(current).map_err(|e| e.to_string())?;
        if current == wanted {
            out("pi: the ccstats footer is already selected.");
            return Ok(());
        }
    }
    let stamp = chrono::Local::now().format("%Y%m%d").to_string();
    for f in &rivals {
        // pi only loads *.ts, so the backup is inert
        let backup = f.with_file_name(format!("{}.bak-{stamp}", name(f)));
        std::fs::rename(f, backup).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(&ext_dir).map_err(|e| e.to_string())?;
    std::fs::write(&target, wanted).map_err(|e| e.to_string())?;
    out(&format!(
        "pi: selected the ccstats footer ({}). Restart pi to load it.",
        target.display()
    ));
    Ok(())
}

fn init_pi(replace: bool) -> Result<(), String> {
    init_pi_at(
        &pi_agent_dir().join("extensions"),
        &pi_footer_source(),
        replace,
    )
}

// ---- entry point ----------------------------------------------------------------------

/// The path init writes into configs: argv[0] made absolute like `Path(sys.argv[0]).absolute()`.
/// When the shell found the binary on PATH (no slash in argv[0]), use the executable path.
fn executable_path() -> PathBuf {
    let argv0 = std::env::args_os().next().unwrap_or_default();
    let p = Path::new(&argv0);
    if p.to_string_lossy().contains('/') {
        let abs = if p.is_absolute() {
            p.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default().join(p)
        };
        normalize(&abs)
    } else {
        std::env::current_exe().unwrap_or_else(|_| p.to_path_buf())
    }
}

pub fn run(target: &str, replace: bool, guard: bool) -> Result<bool, String> {
    let executable = executable_path();
    if !executable_ok(&executable) {
        return Err("make ccstats executable before running init".into());
    }
    let mut failed = false;
    let clients: &[&str] = if target == "both" {
        &["claude", "codex"]
    } else {
        &[target]
    };
    for client in clients {
        let res = match *client {
            "claude" => init_claude(&executable, replace, guard),
            "codex" => init_codex(&executable, replace),
            _ => init_pi(replace),
        };
        if let Err(e) = res {
            util::flush();
            let msg = if e.is_empty() {
                "timed out".to_string()
            } else {
                e
            };
            eprintln!("ccstats init ({client}): {msg}");
            failed = true;
        }
    }
    Ok(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exe() -> PathBuf {
        PathBuf::from("/opt/my tools/ccstats")
    }

    #[test]
    fn claude_fresh_settings() {
        let mut s = Map::new();
        edit_claude_settings(&mut s, &exe(), false, false).unwrap();
        assert_eq!(
            Value::Object(s),
            json!({"statusLine": {"type": "command", "command": "'/opt/my tools/ccstats' --claude-footer", "refreshInterval": 5}})
        );
    }

    #[test]
    fn claude_keeps_custom_footer_and_unrelated_hooks() {
        let original = json!({
            "model": "opus",
            "statusLine": {"type": "command", "command": "~/bin/my-footer.sh", "padding": 1},
            "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "rtk hook claude"}]}]}
        });
        let mut s = original.as_object().unwrap().clone();
        let msgs = edit_claude_settings(&mut s, &exe(), false, false).unwrap();
        assert_eq!(
            msgs,
            vec!["Claude Code: kept your existing status line. Use --replace to select ccstats."]
        );
        assert_eq!(Value::Object(s.clone()), original);

        // --replace keeps other statusLine keys and an existing refresh interval
        let mut s = original.as_object().unwrap().clone();
        s["statusLine"]["refreshInterval"] = json!(2);
        edit_claude_settings(&mut s, &exe(), true, true).unwrap();
        let v = Value::Object(s);
        assert_eq!(
            v["statusLine"],
            json!({"type": "command", "command": "'/opt/my tools/ccstats' --claude-footer", "padding": 1, "refreshInterval": 2})
        );
        assert_eq!(
            v["hooks"]["PreToolUse"],
            json!([
                {"matcher": "Bash", "hooks": [{"type": "command", "command": "rtk hook claude"}]},
                {"matcher": "Bash", "hooks": [{"type": "command", "command": "'/opt/my tools/ccstats' --guard"}]}
            ])
        );
        assert_eq!(v["model"], json!("opus"));
        // keys keep their order
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(keys, vec!["model", "statusLine", "hooks"]);
    }

    #[test]
    fn claude_updates_known_footer_and_guard_in_place() {
        let mut s = json!({
            "statusLine": {"type": "command", "command": "/old/path/ccstats --statusline"},
            "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "/old/path/ccstats --guard"}]}]}
        })
        .as_object()
        .unwrap()
        .clone();
        edit_claude_settings(&mut s, &exe(), false, true).unwrap();
        let v = Value::Object(s);
        assert_eq!(
            v["statusLine"]["command"],
            json!("'/opt/my tools/ccstats' --claude-footer")
        );
        assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
        assert_eq!(
            v["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
            json!("'/opt/my tools/ccstats' --guard")
        );
    }

    #[test]
    fn claude_file_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join(".claude/settings.json");
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        std::fs::write(&cfg, "{\"a\": \"é\", \"n\": 1.5}").unwrap();
        init_claude_at(&cfg, &exe(), false, false).unwrap();
        let text = std::fs::read_to_string(&cfg).unwrap();
        assert_eq!(
            text,
            "{\n  \"a\": \"é\",\n  \"n\": 1.5,\n  \"statusLine\": {\n    \"type\": \"command\",\n    \"command\": \"'/opt/my tools/ccstats' --claude-footer\",\n    \"refreshInterval\": 5\n  }\n}\n"
        );
        // a second run changes nothing
        let before = std::fs::metadata(&cfg).unwrap().modified().unwrap();
        init_claude_at(&cfg, &exe(), false, false).unwrap();
        assert_eq!(std::fs::metadata(&cfg).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn codex_config_edits() {
        let fresh = codex_updates(&json!({}), &exe(), false).unwrap();
        assert_eq!(
            fresh,
            vec![
                (
                    "mcp_servers.ccstats".into(),
                    json!({"command": "/opt/my tools/ccstats", "args": ["--codex-mcp"]})
                ),
                ("features.tui_extensions_statusline".into(), json!(true)),
                (
                    "tui.status_line_provider".into(),
                    json!({"server": "ccstats", "tool": "statusline"})
                ),
            ]
        );
        let done = json!({"mcp_servers": {"ccstats": {"command": "/opt/my tools/ccstats", "args": ["--codex-mcp"]}},
                          "features": {"tui_extensions_statusline": true},
                          "tui": {"status_line_provider": {"tool": "statusline", "server": "ccstats"}}});
        assert!(codex_updates(&done, &exe(), false).unwrap().is_empty());

        let other_server =
            json!({"mcp_servers": {"ccstats": {"command": "something-else", "args": []}}});
        assert!(matches!(
            codex_updates(&other_server, &exe(), false),
            Err(Some(_))
        ));
        assert!(codex_updates(&other_server, &exe(), true).is_ok());

        let other_footer = json!({"tui": {"status_line_provider": {"server": "x", "tool": "y"}}});
        assert_eq!(codex_updates(&other_footer, &exe(), false), Err(None));

        // an owned but disabled server is re-enabled and keeps its extra keys
        let disabled = json!({"mcp_servers": {"ccstats": {"command": "/elsewhere/ccstats", "args": ["--codex-mcp"], "enabled": false, "env": {"A": "1"}}}});
        let u = codex_updates(&disabled, &exe(), false).unwrap();
        assert_eq!(
            u[0].1,
            json!({"command": "/opt/my tools/ccstats", "args": ["--codex-mcp"], "enabled": true, "env": {"A": "1"}})
        );
    }

    #[test]
    fn pi_footer_install() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("extensions");
        init_pi_at(&ext, "footer", false).unwrap();
        assert_eq!(
            std::fs::read_to_string(ext.join(PI_FOOTER_NAME)).unwrap(),
            "footer"
        );
        std::fs::write(ext.join("other.ts"), "ctx.ui.setFooter(x)").unwrap();
        init_pi_at(&ext, "footer2", false).unwrap();
        assert_eq!(
            std::fs::read_to_string(ext.join(PI_FOOTER_NAME)).unwrap(),
            "footer"
        );
        init_pi_at(&ext, "footer2", true).unwrap();
        assert_eq!(
            std::fs::read_to_string(ext.join(PI_FOOTER_NAME)).unwrap(),
            "footer2"
        );
        assert!(!ext.join("other.ts").exists());
    }
}
