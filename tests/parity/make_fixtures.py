#!/usr/bin/env python3
"""Write a synthetic HOME for parity tests: Claude Code transcripts, Codex rollouts, pi sessions
and statusline/guard payloads. Timestamps are relative to now so the default 24 h window applies.

usage: make_fixtures.py <home-dir>
"""
import json
import os
import sys
import time
from datetime import datetime, timezone

home = sys.argv[1]
now = float(os.environ.get("FIXTURE_NOW") or time.time())


def iso(offset):
    return datetime.fromtimestamp(now + offset, timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"


def write(path, records, raw_lines=()):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as fh:
        for r in records:
            fh.write((r if isinstance(r, str) else json.dumps(r)) + "\n")
        for line in raw_lines:
            fh.write(line)


def usage(i, cw, cr, o):
    return {"input_tokens": i, "cache_creation_input_tokens": cw, "cache_read_input_tokens": cr, "output_tokens": o}


def assistant(t, mid, model, u, content=()):
    return {"type": "assistant", "timestamp": iso(t), "message": {"id": mid, "model": model, "usage": u,
                                                                  "content": list(content)}}


def tool_use(tid, name, inp):
    return {"type": "tool_use", "id": tid, "name": name, "input": inp}


def result(t, tid, content, meta=False):
    r = {"type": "user", "timestamp": iso(t), "message": {"content": [
        {"type": "tool_result", "tool_use_id": tid, "content": content}]}}
    if meta:
        r["isMeta"] = True
    return r


proj = os.path.join(home, ".claude", "projects", "-Users-test-proj")
claude_home = os.path.join(home, ".claude")

# ---- Claude Code session 1: tools, attachments, subagents ------------------------------
s1 = "11111111-aaaa-4bbb-8ccc-000000000001"
recs = [
    {"type": "ai-title", "aiTitle": "Refactor the build pipeline and fix flaky tests in CI ✨"},
    {"type": "user", "timestamp": iso(-3600), "message": {"content": "<command-name>/init</command-name>"}},
    {"type": "user", "timestamp": iso(-3599), "message": {"content": "Please refactor the build — it's slow"}},
    {"type": "attachment", "timestamp": iso(-3598), "attachment": {"type": "instructions", "files": [
        {"path": home + "/.claude/CLAUDE.md", "content": "x" * 4000},
        {"path": "/repo/CLAUDE.md", "content": "y" * 1203}]}},
    {"type": "attachment", "timestamp": iso(-3598), "attachment": {"type": "nested_memory", "path": home + "/.agents/AGENTS.md", "content": "z" * 999}},
    {"type": "attachment", "timestamp": iso(-3598), "attachment": {"type": "skill_listing", "content": "s" * 2500,
                                                                   "names": ["pdf", "anthropic-skills:docx", "plug:thing", "local"]}},
    {"type": "attachment", "timestamp": iso(-3598), "attachment": {"type": "mcp_instructions_delta", "addedBlocks": [{"name": "srv", "text": "é" * 50}]}},
    {"type": "attachment", "timestamp": iso(-3598), "attachment": {"type": "hook_success", "hookName": "SessionStart", "stdout": "hello " * 30}},
    {"type": "attachment", "timestamp": iso(-3598), "attachment": {"type": "total_tokens_reminder"}},
    assistant(-3500, "msg_01", "claude-opus-4-5-20251101", usage(3, 12000, 0, 400), [
        {"type": "text", "text": "Looking."},
        tool_use("tu1", "Bash", {"command": "cd /repo && make build -j8", "description": "build"})]),
    assistant(-3500, "msg_01", "claude-opus-4-5-20251101", usage(3, 12000, 0, 420), [
        tool_use("tu2", "Read", {"file_path": home + "/.claude/skills/x/SKILL.md"})]),
    result(-3490, "tu1", "error: " + "e" * 3000),
    result(-3489, "tu2", [{"type": "text", "text": "skill body " * 100}, {"type": "image", "source": {"data": "A" * 9000}}]),
    assistant(-3400, "msg_02", "claude-opus-4-5[1m]", usage(5, 800, 12000, 900), [
        tool_use("tu3", "Skill", {"skill": "anthropic-skills:docx"}),
        tool_use("tu4", "mcp__claude_ai_Gmail__search_threads", {"q": "ünïcödé 😀"}),
        tool_use("tu5", "Agent", {"subagent_type": "Explore", "prompt": "find it"}),
        tool_use("tu6", "Bash", {"command": "FOO=1 rtk python3 scripts/check_docs.py --fix | tee out"}),
        tool_use("tu7", "Bash", {"command": "make build"}),
        tool_use("tu8", "Bash", {"command": "make build"})]),
    {"type": "user", "timestamp": iso(-3399), "isMeta": True, "message": {"content": [{"type": "text", "text": "Skill instructions " * 60}]}},
    result(-3398, "tu4", {"threads": [1, 2.5, None, True, "x"]}),
    result(-3397, "tu6", ""),
    result(-3396, "tu-missing", "orphan result"),
    assistant(-3300, "msg_03", "claude-opus-5-6", usage(1, 0, 13000, 50)),
    assistant(-3200, "msg_04", "claude-sonnet-4-6", usage(2, 300, 13500, 1200), [
        tool_use("tu9", "Bash", {"command": "make build"})]),
    {"type": "user", "timestamp": "not-a-time", "message": {"content": "ignored"}},
]
write(os.path.join(proj, s1 + ".jsonl"), recs, ["not json at all\n", '{"type": "assistant", "timestamp": "' + iso(-1) + '", "message": {"id": "msg_partial"'])
sub = os.path.join(proj, s1, "subagents")
write(os.path.join(sub, "agent-a1.jsonl"), [
    {"type": "user", "timestamp": iso(-3390), "message": {"content": "find the flaky test"}},
    assistant(-3380, "msg_a1", "claude-haiku-4-5-20251001", usage(10, 2000, 4000, 300), [
        tool_use("a1t1", "Grep", {"pattern": "flaky"}), tool_use("a1t2", "Bash", {"command": "rg flaky"})]),
    result(-3379, "a1t1", "match " * 200),
    assistant(-3370, "msg_a2", "claude-haiku-4-5-20251001", usage(4, 100, 6000, 120)),
])
with open(os.path.join(sub, "agent-a1.meta.json"), "w") as fh:
    json.dump({"agentType": "Explore", "model": "haiku", "description": "Find flaky tests"}, fh)
write(os.path.join(sub, "agent-b2.jsonl"), [
    {"type": "user", "timestamp": iso(-3300), "message": {"content": [{"type": "text", "text": "second agent\nprompt"}]}},
    assistant(-3290, "msg_b1", "claude-opus-4-5", usage(1, 50, 100, 10)),
])
write(os.path.join(sub, "agent-empty.jsonl"), [{"type": "user", "timestamp": iso(-3290), "message": {"content": "nothing"}}])

# ---- session 2: long-context tier, custom title ----------------------------------------
s2 = "22222222-aaaa-4bbb-8ccc-000000000002"
write(os.path.join(proj, s2 + ".jsonl"), [
    {"type": "custom-title", "customTitle": "Haiku long context"},
    {"type": "user", "timestamp": iso(-7200), "message": {"content": [{"type": "text", "text": "<system>x</system>"}, {"type": "text", "text": "summarise"}]}},
    assistant(-7100, "m1", "claude-haiku-5-5", usage(100, 90000, 20000, 5000)),
    assistant(-7000, "m2", "claude-haiku-5-5", usage(100, 1000, 50000, 2000)),
])

# ---- session 3: mostly outside the window -----------------------------------------------
s3 = "33333333-aaaa-4bbb-8ccc-000000000003"
write(os.path.join(proj, s3 + ".jsonl"), [
    {"type": "user", "timestamp": iso(-3 * 86400), "message": {"content": "old prompt"}},
    assistant(-3 * 86400 + 10, "old1", "claude-opus-4-5", usage(1, 1000, 1000, 100)),
    {"type": "user", "timestamp": iso(-600), "message": {"content": "new prompt\nsecond line that is quite long indeed, more than eighty characters in total for sure"}},
    assistant(-590, "new1", "claude-opus-4-5", usage(1, 2000, 1000, 100), [tool_use("x", "Edit", {"file_path": "/a", "old_string": "a", "new_string": "b"})]),
])

# ---- session 4: no usage at all ----------------------------------------------------------
write(os.path.join(proj, "44444444-aaaa-4bbb-8ccc-000000000004.jsonl"), [
    {"type": "user", "timestamp": iso(-100), "message": {"content": "hi"}},
])
# hidden project dirs and files are not globbed
write(os.path.join(home, ".claude", "projects", ".hidden", "55555555-aaaa-4bbb-8ccc-000000000005.jsonl"),
      [assistant(-50, "h1", "claude-opus-4-5", usage(1, 1, 1, 1))])

# ---- Codex ------------------------------------------------------------------------------
_rollout_count = 0


def rollout(path, records):
    # Give every rollout a distinct mtime. Linux file times come from a coarse
    # clock, so files written in one burst can tie, and then "latest thread"
    # depends on directory order, which differs between Python and Rust.
    global _rollout_count
    write(path, records)
    _rollout_count += 1
    t = now - 3000 + _rollout_count
    os.utime(path, (t, t))


def tc(t, last, total, model=None):
    p = {"type": "token_count", "info": {"last_token_usage": last, "total_token_usage": total}}
    return {"timestamp": iso(t), "type": "event_msg", "payload": p}


def cu(i, cached, o, r, cw=0):
    d = {"input_tokens": i, "cached_input_tokens": cached, "output_tokens": o, "reasoning_output_tokens": r}
    if cw:
        d["cache_write_input_tokens"] = cw
    return d


for variant, model in (("codex-a", "gpt-5.5-codex"), ("codex-b", "claude-opus-4-5")):
    ch = os.path.join(home, variant)
    day = os.path.join(ch, "sessions", "2026", "12", "01")
    parent = "019a0000-0000-7000-8000-00000000000a"
    child = "019a0000-0000-7000-8000-00000000000b"
    grandchild = "019a0000-0000-7000-8000-00000000000c"
    other = "019a0000-0000-7000-8000-00000000000d"
    rollout(os.path.join(day, f"rollout-2026-12-01T10-00-00-{parent}.jsonl"), [
        {"timestamp": iso(-5000), "type": "session_meta", "payload": {"id": parent, "cwd": "/work/codex-proj", "base_instructions": {"text": "b" * 8000}}},
        {"timestamp": iso(-4990), "type": "turn_context", "payload": {"model": model}},
        {"timestamp": iso(-4990), "type": "response_item", "payload": {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "<permissions instructions>\n" + "p" * 900}]}},
        {"timestamp": iso(-4990), "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<environment_context>cwd</environment_context>"}]}},
        {"timestamp": iso(-4989), "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "  Fix the parser please  "}]}},
        {"timestamp": iso(-4980), "type": "response_item", "payload": {"type": "function_call", "name": "exec_command", "call_id": "c1", "arguments": json.dumps({"cmd": "cargo test --all"})}},
        {"timestamp": iso(-4979), "type": "response_item", "payload": {"type": "function_call_output", "call_id": "c1", "output": "ok " * 500}},
        tc(-4978, cu(12000, 0, 300, 100), cu(12000, 0, 300, 100)),
        tc(-4977, cu(12000, 0, 300, 100), cu(12000, 0, 300, 100)),  # repeated snapshot: skipped
        {"timestamp": iso(-4970), "type": "response_item", "payload": {"type": "custom_tool_call", "name": "exec", "call_id": "c2", "input": "await tools.exec_command({cmd:'ls'}); await tools.apply_patch(p); tools.mcp__gh__search(); tools.unknown()"}},
        {"timestamp": iso(-4969), "type": "response_item", "payload": {"type": "custom_tool_call_output", "call_id": "c2", "output": [{"type": "input_text", "text": "done"}, {"type": "input_image", "image_url": "x"}]}},
        {"timestamp": iso(-4968), "type": "response_item", "payload": {"type": "web_search_call", "id": "ws1", "action": {"query": "rust 2024"}}},
        tc(-4960, cu(15000, 11000, 500, 200), cu(27000, 11000, 800, 300)),
        {"timestamp": iso(-4950), "type": "event_msg", "payload": {"type": "collab_agent_spawn_end", "new_thread_id": child}},
        {"timestamp": iso(-4940), "type": "token_usage_record", "payload": {"thread_id": parent, "response_id": "r1", "usage": cu(16000, 15000, 200, 50, cw=300)}},
        {"timestamp": iso(-4939), "type": "token_usage_record", "payload": {"thread_id": parent, "response_id": "r1", "usage": cu(16000, 15000, 200, 50)}},
        {"timestamp": iso(-4938), "type": "token_usage_record", "payload": {"thread_id": "someone-else", "usage": cu(1, 1, 1, 1)}},
        tc(-4937, cu(99999, 0, 1, 1), cu(99999, 0, 1, 1)),  # ignored once records exist
        {"timestamp": iso(-4930), "type": "response_item", "payload": {"type": "function_call", "name": "exec_command", "call_id": "c3", "arguments": json.dumps({"cmd": "cargo test --all"})}},
        {"timestamp": iso(-4920), "type": "token_usage_record", "payload": {"thread_id": parent, "response_id": "r2", "usage": cu(17000, 0, 100, 0)}},
    ])
    rollout(os.path.join(day, f"rollout-2026-12-01T10-05-00-{child}.jsonl"), [
        {"timestamp": iso(-4945), "type": "session_meta", "payload": {"id": child, "cwd": "/work/codex-proj", "agent_nickname": "Pauli",
                                                                    "source": {"subagent": {"thread_spawn": {"parent_thread_id": parent}}},
                                                                    "subagent_history_start_ordinal": 3}},
        {"timestamp": iso(-4944), "type": "turn_context", "ordinal": 1, "payload": {"model": "inherited"}},
        {"timestamp": iso(-4944), "type": "response_item", "ordinal": 2, "payload": {"type": "function_call", "name": "old_tool", "call_id": "o1", "arguments": "{}"}},
        {"timestamp": iso(-4943), "type": "turn_context", "ordinal": 3, "payload": {"model": model}},
        {"timestamp": iso(-4942), "type": "response_item", "ordinal": 4, "payload": {"type": "function_call", "name": "read_file", "call_id": "k1", "arguments": "{\"path\": \"a\"}"}},
        {"timestamp": iso(-4941), "type": "token_usage_record", "ordinal": 5, "payload": {"usage": cu(5000, 4000, 100, 10)}},
        {"timestamp": iso(-4940), "type": "event_msg", "ordinal": 6, "payload": {"type": "collab_agent_spawn_end", "new_thread_id": grandchild}},
    ])
    rollout(os.path.join(day, f"rollout-2026-12-01T10-06-00-{grandchild}.jsonl"), [
        {"timestamp": iso(-4939), "type": "session_meta", "payload": {"id": grandchild, "cwd": "/work/codex-proj", "thread_source": "subagent", "parent_thread_id": child}},
        {"timestamp": iso(-4938), "type": "token_usage_record", "payload": {"usage": cu(800, 0, 40, 0)}},
    ])
    rollout(os.path.join(day, f"rollout-2026-12-01T11-00-00-{other}.jsonl"), [
        {"timestamp": iso(-3000), "type": "session_meta", "payload": {"id": other, "cwd": "/work/other"}},
        {"timestamp": iso(-2990), "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<image name=x>"}, {"type": "input_text", "text": "describe"}]}},
        {"timestamp": iso(-2980), "type": "token_usage_record", "payload": {"usage": cu(3000, 0, 900, 0), "model": "gpt-5.5-codex"}},
    ])
    # an older archived copy of the parent: the newer file wins
    rollout(os.path.join(ch, "archived_sessions", f"rollout-2026-11-30T10-00-00-{parent}.jsonl"), [
        {"timestamp": iso(-90000), "type": "session_meta", "payload": {"id": parent}},
    ])
    os.utime(os.path.join(ch, "archived_sessions", f"rollout-2026-11-30T10-00-00-{parent}.jsonl"), (now - 90000, now - 90000))
    with open(os.path.join(ch, "session_index.jsonl"), "w") as fh:
        fh.write(json.dumps({"id": other, "thread_name": "Describe\tthe\x07image"}) + "\n")
        fh.write(json.dumps({"id": parent, "thread_name": "   "}) + "\n")
        fh.write("garbage\n")

# ---- pi ---------------------------------------------------------------------------------
pi_dir = os.path.join(home, "pi-agent", "sessions", "--work-pi-proj--")
ms = lambda off: int((now + off) * 1000)
write(os.path.join(pi_dir, "2026-12-01T10-00-00_aaaa.jsonl"), [
    {"type": "session", "id": "pi-session-aaaa", "cwd": "/work/pi-proj/"},
    {"type": "message", "id": "e0", "timestamp": iso(-2000), "message": {"role": "system", "timestamp": ms(-2000),
                                                                         "sections": {"base": "b" * 3000, "agents": "a" * 401},
                                                                         "toolsAdded": [{"name": "bash", "description": "run"}]}},
    {"type": "message", "id": "e1", "timestamp": iso(-1990), "message": {"role": "user", "timestamp": ms(-1990), "content": [{"type": "text", "text": "Add a footer"}]}},
    {"type": "message", "id": "e2", "timestamp": iso(-1980), "message": {"role": "assistant", "timestamp": ms(-1980), "model": "claude-opus-4-5", "responseId": "resp1",
                                                                         "usage": {"input": 10, "output": 400, "cacheRead": 0, "cacheWrite": 9000},
                                                                         "content": [{"type": "toolCall", "id": "call1", "name": "bash", "arguments": {"command": "npm test -- --watch=false"}},
                                                                                     {"type": "toolCall", "id": "call2", "name": "read", "arguments": {"path": "README.md"}}]}},
    {"type": "message", "id": "e3", "timestamp": iso(-1979), "message": {"role": "toolResult", "toolCallId": "call1", "toolName": "bash", "content": [{"type": "text", "text": "PASS " * 300}]}},
    {"type": "message", "id": "e4", "timestamp": iso(-1978), "message": {"role": "toolResult", "toolCallId": "nope", "toolName": "read", "content": [{"type": "image", "data": "x"}]}},
    {"type": "usage", "id": "warm1", "timestamp": iso(-1970), "model": "claude-opus-4-5", "usage": {"input": 1, "cacheRead": 9000, "output": 1}},
    {"type": "message", "id": "e5", "timestamp": iso(-1960), "message": {"role": "assistant", "timestamp": ms(-1960), "model": "claude-opus-4-5",
                                                                         "usage": {"input": 5, "output": 100, "cacheRead": 9000, "cacheWrite": 500}, "content": [{"type": "text", "text": "done"}]}},
])
write(os.path.join(pi_dir, "nested", "2026-12-01T11-00-00_bbbb.jsonl"), [
    {"type": "session", "id": "pi-session-bbbb", "cwd": "/work/pi-other"},
    {"type": "message", "id": "f1", "timestamp": iso(-900), "message": {"role": "user", "content": "<context>x</context>"}},
    {"type": "message", "id": "f2", "timestamp": iso(-890), "message": {"role": "assistant", "model": "gpt-unknown", "usage": {"input": 100, "output": 20}}},
])

# ---- statusline / guard payloads ----------------------------------------------------------
pay = os.path.join(home, "payloads")
os.makedirs(pay, exist_ok=True)
t1 = os.path.join(proj, s1 + ".jsonl")


def payload(name, d):
    with open(os.path.join(pay, name), "w") as fh:
        json.dump(d, fh)


base = {"session_id": s1, "transcript_path": t1, "model": {"id": "claude-opus-4-5", "display_name": "Opus 4.5"},
        "context_window": {"used_percentage": 37.8}, "rate_limits": {"five_hour": {"used_percentage": 12.9}}}
payload("cold.json", {**base, "prompt_cache": {"expires_at": int(now) - 10, "ttl": "5m"}})
payload("cold1h.json", {**base, "prompt_cache": {"expires_at": int(now) - 10, "ttl": "1h"}, "cost": {"total_cost_usd": 12.3456}})
payload("plain.json", {"session_id": s2, "transcript_path": os.path.join(proj, s2 + ".jsonl")})
payload("nosid.json", {"transcript_path": os.path.join(proj, s3 + ".jsonl"), "model": {}, "context_window": {}})
payload("missing.json", {"session_id": "x", "transcript_path": "/nonexistent/x.jsonl", "model": {"display_name": "Sonnet"}})
payload("guard_make.json", {"session_id": s1 + "-g", "transcript_path": t1, "tool_input": {"command": "make build"}})
payload("guard_ls.json", {"session_id": s1 + "-g", "transcript_path": t1, "tool_input": {"command": "ls -la"}})
payload("guard_echo.json", {"session_id": s1 + "-g", "transcript_path": t1, "tool_input": {"command": "echo hi"}})
payload("guard_py.json", {"session_id": s1 + "-g", "transcript_path": t1, "tool_input": {"command": "FOO=1 rtk python3 scripts/check_docs.py"}})

# Codex MCP requests
with open(os.path.join(pay, "mcp.jsonl"), "w") as fh:
    for req in [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
        {"jsonrpc": "2.0", "id": "x", "method": "tools/call", "params": {"name": "statusline"}},
        {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "other"}},
        {"jsonrpc": "2.0", "id": 4, "method": "resources/list"},
        {"jsonrpc": "2.0", "id": 5, "method": "resources/templates/list"},
        {"jsonrpc": "2.0", "id": 6, "method": "resources/read", "params": {"uri": "ui://ccstats/footer"}},
        {"jsonrpc": "2.0", "id": 7, "method": "resources/read", "params": {"uri": "ui://ccstats/footer", "_meta": {"com.openai/codex-statusline-state": {
            "thread": {"model": {"display_name": "gpt-5.5"}, "usage": {"context": {"used_tokens": 64000, "context_window_size": 256000},
                                                                       "total": {"total_input_tokens": 300000, "cache_read_input_tokens": 250000, "cache_write_input_tokens": 1000, "output_tokens": 9000},
                                                                       "cost": {"total_cost_usd": 1234.5}},
                       "approval": {"reviewer": "auto-review", "policy": "on-request"}}}}}},
        {"jsonrpc": "2.0", "id": 8, "method": "resources/read", "params": {"uri": "ui://ccstats/footer", "_meta": {"com.openai/codex-statusline-state": {
            "thread": {"usage": {"context": {"used_tokens": 5, "used_percentage": 12.5}}, "permissions": {"display_name": "Full access"}}}}}},
        {"jsonrpc": "2.0", "id": 9, "method": "resources/read", "params": {"uri": "ui://other"}},
        {"jsonrpc": "2.0", "id": 10, "method": "resources/read", "params": {"uri": "ui://ccstats/footer", "_meta": {"com.openai/codex-statusline-state": {"thread": "bad"}}}},
        {"jsonrpc": "2.0", "id": 11, "method": "resources/read", "params": {"uri": "ui://ccstats/footer", "_meta": {"com.openai/codex-statusline-state": {
            "thread": {"usage": {"context": {"used_tokens": "lots", "context_window_size": 10}}}}}}},
        {"jsonrpc": "2.0", "id": 12, "method": "ping"},
        [1, 2],
        {"jsonrpc": "2.0", "id": 13},
        "garbage",
        {"jsonrpc": "2.0", "id": None, "method": "ping", "params": [1]},
        {"jsonrpc": "2.0", "id": 14, "method": "tools/call", "params": "str"},
        {"jsonrpc": "2.0", "id": 15, "method": "resources/read", "params": {"uri": "ui://ccstats/footer", "_meta": {"com.openai/codex-statusline-state": {
            "account": {"rate_limits": [{"limit_id": "codex",
                "primary_limit": {"used_percent": 42, "window_minutes": 300, "resets_at": None},
                "secondary_limit": {"used_percent": 51, "window_minutes": 10080, "resets_at": None}}]},
            "thread": {"model": {"display_name": "GPT-6.2 Sol", "provider": "openai", "reasoning_level": "medium", "service_tier": "fast"},
                       "usage": {"context": {"used_tokens": 64000, "used_percentage": 25}, "cost": {"total_credits": 18.5}}}
        }}}},
    ]:
        fh.write(req if req == "garbage" else json.dumps(req))
        fh.write("\n")
    fh.write("\n")

print(home)
