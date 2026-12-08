#!/bin/sh
# Parity check: run the Python reference (./ccstats) and the Rust binary on the same fixtures
# and diff stdout, stderr and the exit status for every mode. Uses throwaway HOME directories.
#
# usage: tests/parity/run.sh [workdir]    (needs python3 >= 3.13 and a built target/debug/ccstats)
set -u

repo="$(cd "$(dirname "$0")/../.." && pwd)"
work="${1:-$(mktemp -d)}"
rust_bin="${RUST_BIN:-$repo/target/debug/ccstats}"
now="$(python3 -c 'import time; print(time.time())')"
pass=0
fail=0
failed_cases=""

rm -rf "$work/py" "$work/rs" "$work/out"
mkdir -p "$work/out"
for side in py rs; do
    home="$work/$side"
    mkdir -p "$home/bin" "$home/bin-stale" "$home/bin-broken" "$home/fakebin" "$home/pybin"
    ln -sf "$(command -v python3)" "$home/pybin/python3"
    FIXTURE_NOW="$now" python3 "$repo/tests/parity/make_fixtures.py" "$home" >/dev/null
    if [ "$side" = py ]; then
        src="$repo/ccstats"
    else
        src="$rust_bin"
    fi
    for dir in bin bin-stale bin-broken; do
        install -m 755 "$src" "$home/$dir/ccstats"
        install -m 644 "$repo/pi-footer.ts" "$home/$dir/pi-footer.ts"
    done
    install -m 644 "$repo/ccstats-prices.toml" "$home/bin/ccstats-prices.toml"
    sed 's/^last_verified = .*/last_verified = "2020-01-31"/' "$repo/ccstats-prices.toml" >"$home/bin-stale/ccstats-prices.toml"
    printf 'last_verified = [broken\n' >"$home/bin-broken/ccstats-prices.toml"
    # A stand-in Codex CLI that supports the status-line feature and logs app-server traffic.
    cat >"$home/fakebin/codex" <<'EOF'
#!/usr/bin/env python3
import json, os, sys
log = os.path.join(os.environ["CODEX_HOME"], "fake-codex.log")
if sys.argv[1:3] == ["features", "list"]:
    if os.environ.get("FAKE_CODEX_OLD"):
        print("other_feature  stable  true")
    else:
        print("apps  stable  true\ntui_extensions_statusline  experimental  false")
    sys.exit(0)
if sys.argv[1:4] == ["app-server", "--listen", "stdio://"]:
    with open(log, "a") as fh:
        fh.write("argv " + json.dumps(sys.argv[1:]) + " CODEX_HOME=" + os.environ["CODEX_HOME"] + "\n")
    for line in sys.stdin:
        with open(log, "a") as fh:
            fh.write(line)
        msg = json.loads(line)
        if "id" in msg:
            print(json.dumps({"jsonrpc": "2.0", "method": "noise"}), flush=True)
            if os.environ.get("FAKE_CODEX_REJECT") and msg["method"] == "config/batchWrite":
                print(json.dumps({"jsonrpc": "2.0", "id": msg["id"], "error": {"message": "nope: read-only"}}), flush=True)
            else:
                print(json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": {}}), flush=True)
    sys.exit(0)
sys.exit(3)
EOF
    chmod 755 "$home/fakebin/codex"
done

# Every case runs with CCSTATS_PLAN=api: the API footer layout is the one the Python script has
# (the fixtures' payloads carry rate limits, which would select the subscription layout).
# The Python script ignores the variable.
# run <case> <stdin-file|-> <env...> -- <args...>
run() {
    name="$1"; input="$2"; shift 2
    envs=""
    while [ "$1" != "--" ]; do envs="$envs $1"; shift; done
    shift
    for side in py rs; do
        home="$work/$side"
        out="$work/out/$name.$side"
        stdin_file=/dev/null
        [ "$input" != "-" ] && stdin_file="$(eval echo "$input")"
        # shellcheck disable=SC2086
        (cd "$home" && env -i PATH="$home/fakebin:$home/pybin:/usr/bin:/bin" HOME="$home" \
            CODEX_HOME="$home/codex-a" PI_CODING_AGENT_DIR="$home/pi-agent" TZ="${TZ:-}" CCSTATS_PLAN=api \
            $(eval echo $envs) "${CCSTATS:-$home/bin/ccstats}" "$@" <"$stdin_file" >"$out.stdout" 2>"$out.stderr")
        echo "rc=$?" >>"$out.stdout"
        # paths differ only by the side's HOME
        # (portable: BSD and GNU sed disagree on in-place editing flags)
        for f in "$out.stdout" "$out.stderr"; do
            sed "s#$home#HOME#g" "$f" >"$f.tmp" && mv "$f.tmp" "$f"
        done
    done
    if cmp -s "$work/out/$name.py.stdout" "$work/out/$name.rs.stdout" &&
        { [ "${STDERR_LOOSE:-}" = 1 ] || cmp -s "$work/out/$name.py.stderr" "$work/out/$name.rs.stderr"; }; then
        pass=$((pass + 1))
    else
        fail=$((fail + 1))
        failed_cases="$failed_cases $name"
        echo "--- DIFF $name"
        diff "$work/out/$name.py.stdout" "$work/out/$name.rs.stdout" | head -40
        [ "${STDERR_LOOSE:-}" = 1 ] || diff "$work/out/$name.py.stderr" "$work/out/$name.rs.stderr" | head -20
    fi
}

# compare a file each side wrote
same_file() {
    name="$1"; rel="$2"
    if [ ! -e "$work/py/$rel" ] && [ ! -e "$work/rs/$rel" ]; then
        pass=$((pass + 1)); return
    fi
    sed "s#$work/py#HOME#g" "$work/py/$rel" >"$work/out/$name.py.file" 2>/dev/null
    sed "s#$work/rs#HOME#g" "$work/rs/$rel" >"$work/out/$name.rs.file" 2>/dev/null
    if cmp -s "$work/out/$name.py.file" "$work/out/$name.rs.file"; then
        pass=$((pass + 1))
    else
        fail=$((fail + 1)); failed_cases="$failed_cases $name"
        echo "--- FILE DIFF $name ($rel)"
        diff "$work/out/$name.py.file" "$work/out/$name.rs.file" | head -20
    fi
}

# ---- help and argument errors
run help - --
run help_h - -- -h
run help_abbrev - -- --he
run err_source - -- --source x
run err_days - -- --days x
run err_top - -- --top 1.5
run err_conflict - -- --statusline --guard
run err_conflict2 - -- --codex-mcp --claude-footer
run err_guard_pi - -- --guard --source pi
run err_footer_codex - -- --claude-footer --source codex
run err_pi_statusline - -- --statusline --source pi
run err_unknown - -- foo
run err_missing - -- --days
run err_ambiguous - -- --s 1
run err_ambiguous_h - -- --h
run init_help - -- init --help
run init_err_tty - -- init
run init_err_choice - -- init foo
run init_err_guard - -- init codex --guard
run init_err_guard_pi - -- init pi --guard

# ---- Claude Code reports
run claude_default - -- --source claude
run claude_days7 - -- --days 7
run claude_hours - -- --hours 2
run claude_small - -- --hours 1.5 --top 1 --rows 3
run claude_session - -- --session 1111
run claude_session2 - -- --sess 2 --top 0
run claude_top_neg - -- --top -1 --rows 0
run claude_none - -- --days 0.0001
run claude_abbrev - -- --da=7 --to 2 --ro 4
run claude_stale - -- --days 7 --top 0
run claude_stale_prices - CCSTATS=\$home/bin-stale/ccstats -- --days 7 --top 0
run claude_broken_prices - CCSTATS=\$home/bin-broken/ccstats -- --days 7 --top 1
run claude_nocolor - NO_COLOR=1 -- --days 7

# ---- Codex reports
run codex_a - -- --source codex
run codex_b - CODEX_HOME=\$home/codex-b -- --source codex
run codex_b_days - CODEX_HOME=\$home/codex-b -- --source codex --days 3 --top 5 --rows 2
run codex_session - -- --source codex --session 019a0000-0000-7000-8000-00000000000b
run codex_session_prefix - CODEX_HOME=\$home/codex-b -- --source codex --session 019a --top 1
run codex_top0 - -- --source codex --top 0
run codex_none - -- --source codex --hours 0.0001
run codex_empty - CODEX_HOME=\$home/nowhere -- --source codex
run codex_stale - CODEX_HOME=\$home/codex-b CCSTATS=\$home/bin-stale/ccstats -- --source codex --top 0
run codex_statusline - -- --statusline --source codex
run codex_statusline_b - CODEX_HOME=\$home/codex-b -- --statusline --source codex --session 019a0000-0000-7000-8000-00000000000a
run codex_statusline_env - CODEX_THREAD_ID=019a0000-0000-7000-8000-00000000000b -- --statusline --source codex
run codex_statusline_none - -- --statusline --source codex --session zzz
run codex_mcp \$home/payloads/mcp.jsonl -- --codex-mcp
run codex_mcp_auto \$home/payloads/mcp.jsonl CCSTATS_PLAN= -- --codex-mcp

# ---- pi reports
run pi_default - -- --source pi
run pi_session - -- --source pi --session pi-session-b
run pi_rows - -- --source pi --rows 2 --top 1
run pi_none - PI_CODING_AGENT_DIR=\$home/nowhere -- --source pi
run pi_tilde - PI_CODING_AGENT_DIR=~/pi-agent -- --source pi --top 0

# ---- Claude Code statusline, footer and guard (stateful: same order on both sides)
run footer_cold \$home/payloads/cold.json -- --claude-footer
same_file cache_after_footer .claude/cache/ccstats/11111111-aaaa-4bbb-8ccc-000000000001.json
same_file last_payload .claude/cache/ccstats/last-statusline.json
run footer_cold1h \$home/payloads/cold1h.json -- --claude-footer
run footer_cold_nocolor \$home/payloads/cold.json NO_COLOR=1 -- --claude-footer
run statusline_plain \$home/payloads/plain.json -- --statusline
same_file cache_plain .claude/cache/ccstats/22222222-aaaa-4bbb-8ccc-000000000002.json
run statusline_nosid \$home/payloads/nosid.json NO_COLOR=1 -- --statusline
same_file cache_nosid .claude/cache/ccstats/33333333-aaaa-4bbb-8ccc-000000000003.json
run statusline_missing \$home/payloads/missing.json -- --statusline
run footer_missing \$home/payloads/missing.json -- --claude-footer
# append to the transcript (the partial last line completes) and rescan from the saved offset
for side in py rs; do
    printf ', "model": "claude-opus-4-5", "usage": {"input_tokens": 7, "output_tokens": 9}, "content": [{"type": "tool_use", "id": "z", "name": "Bash", "input": {"command": "make build"}}]}}\n' \
        >>"$work/$side/.claude/projects/-Users-test-proj/11111111-aaaa-4bbb-8ccc-000000000001.jsonl"
done
run statusline_incremental \$home/payloads/cold.json -- --statusline
same_file cache_incremental .claude/cache/ccstats/11111111-aaaa-4bbb-8ccc-000000000001.json
run guard_make_default \$home/payloads/guard_make.json -- --guard
run guard_make_ask \$home/payloads/guard_make.json CCSTATS_REPEAT_LIMIT=6 -- --guard
run guard_make_quiet \$home/payloads/guard_make.json CCSTATS_REPEAT_LIMIT=4 -- --guard
run guard_py_ask \$home/payloads/guard_py.json CCSTATS_REPEAT_LIMIT=2 -- --guard
run guard_ls \$home/payloads/guard_ls.json CCSTATS_REPEAT_LIMIT=1 -- --guard
run guard_echo \$home/payloads/guard_echo.json CCSTATS_REPEAT_LIMIT=1 -- --guard
run guard_ignore_env \$home/payloads/guard_make.json CCSTATS_REPEAT_LIMIT=6 CCSTATS_GUARD_IGNORE=make -- --guard
same_file cache_guard .claude/cache/ccstats/11111111-aaaa-4bbb-8ccc-000000000001-g.json
# Python prints a traceback for these; only the exit status and stdout are compared
STDERR_LOOSE=1 run guard_bad_limit \$home/payloads/guard_make.json CCSTATS_REPEAT_LIMIT=x -- --guard
STDERR_LOOSE=1 run guard_zero_limit \$home/payloads/guard_make.json CCSTATS_REPEAT_LIMIT=0 -- --guard
STDERR_LOOSE=1 run statusline_bad_json \$home/payloads/mcp.jsonl -- --statusline

# ---- init
run init_claude_fresh - -- init claude
same_file settings_fresh .claude/settings.json
run init_claude_again - -- init claude
for side in py rs; do
    cat >"$work/$side/.claude/settings.json" <<'EOF'
{"model": "opus", "statusLine": {"type": "command", "command": "~/bin/footer.sh", "padding": 0},
 "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "rtk hook claude"}]}]},
 "env": {"NOTE": "héllo"}}
EOF
done
run init_claude_keep - -- init claude
same_file settings_keep .claude/settings.json
run init_claude_guard - -- init claude --guard
same_file settings_guard .claude/settings.json
run init_claude_replace - -- init claude --replace --guard
same_file settings_replace .claude/settings.json
run init_pi - -- init pi
same_file pi_footer pi-agent/extensions/ccstats-footer.ts
run init_pi_again - -- init pi
for side in py rs; do printf 'ctx.ui.setFooter(() => {})\n' >"$work/$side/pi-agent/extensions/mine.ts"; done
run init_pi_keep - -- init pi
run init_pi_replace - -- init pi --replace
same_file pi_backup_gone pi-agent/extensions/mine.ts
run init_codex_fresh - CODEX_HOME=\$home/cx1 -- init codex
same_file codex_log_fresh cx1/fake-codex.log
for side in py rs; do
    mkdir -p "$work/$side/cx2"
    printf '[tui]\nstatus_line_provider = { server = "other", tool = "x" }\n' >"$work/$side/cx2/config.toml"
    mkdir -p "$work/$side/cx3"
    printf '[mcp_servers.ccstats]\ncommand = "/usr/bin/something"\nargs = []\n' >"$work/$side/cx3/config.toml"
    mkdir -p "$work/$side/cx4"
    printf '[mcp_servers.ccstats]\ncommand = "/old/ccstats"\nargs = ["--codex-mcp"]\nenabled = false\n[features]\ntui_extensions_statusline = true\n[tui]\nstatus_line_provider = "default"\n' >"$work/$side/cx4/config.toml"
done
run init_codex_keep - CODEX_HOME=\$home/cx2 -- init codex
run init_codex_replace - CODEX_HOME=\$home/cx2 -- init codex --replace
same_file codex_log_replace cx2/fake-codex.log
run init_codex_conflict - CODEX_HOME=\$home/cx3 -- init codex
run init_codex_owned - CODEX_HOME=\$home/cx4 -- init codex
same_file codex_log_owned cx4/fake-codex.log
run init_codex_old - CODEX_HOME=\$home/cx5 FAKE_CODEX_OLD=1 -- init codex
run init_codex_reject - CODEX_HOME=\$home/cx6 FAKE_CODEX_REJECT=1 -- init codex
run init_codex_nocli - CODEX_HOME=\$home/cx7 PATH=\$home/pybin:/usr/bin:/bin -- init codex
run init_both - CODEX_HOME=\$home/cx8 -- init both --guard
same_file settings_both .claude/settings.json
same_file codex_log_both cx8/fake-codex.log

echo
echo "parity: $pass matched, $fail differed${failed_cases:+:$failed_cases}"
echo "outputs in $work/out"
[ "$fail" -eq 0 ]
