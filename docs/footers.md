# Footers

## Claude Code

`ccstats init claude` points the Claude Code status line at ccstats. Its first row shows the model, context percentage, any five-hour rate limit, and the prompt-cache state. When the cache is cold, it also shows an estimate of the next prompt's cost, for example `next prompt ~$0.01 (re-writes 87.3k tokens)`. That estimate counts only the re-written context, not the next prompt's output or tool results. The second row shows ccstats usage.

- `--guard` also prompts on repeated Claude Code shell commands (`ccstats init claude --guard` or `ccstats init both --guard`).
- The setup sets a five-second status-line refresh so the cache countdown updates while idle. Rerun `ccstats init claude` to add it to an existing ccstats footer. An existing refresh interval takes precedence.
- To switch from a custom wrapper, run `ccstats init claude --replace`. Existing wrappers can still call `ccstats --statusline` for the usage row.

### What goes in the footer, and what goes in the report

The footer and the report answer different questions, so each field goes in one of them by a single test: **would it change what you do before your next prompt?**

- **Footer, first row: act now.** Facts about this session at this moment that change your next move: the model and its settings, context, the cache countdown, the next prompt's cost, a limit you're about to hit, a cache miss that just happened. Fields appear only when they matter, so a normal session's row stays short:
  - the effort level, and `fast` when fast mode is on: settings you change and forget;
  - how long until the five-hour limit resets (`resets in 1h20m`), from 80% used; the seven-day limit from 50%;
  - `cache miss: <cause>` for five minutes after a miss, with the tokens it re-cached: why the last prompt cost more than it should have.
- **Footer, second row: running totals** of this session. It's already full, so a new field there has to replace one.
- **Report: anything that needs more than one session to mean something,** or that you act on by changing your setup instead of your next message: which sessions were expensive, which context gets re-read, how skill versions compare, the history of cache misses. A difference seen in one session at a glance would mislead you.

The footer also works as the report's sensor. Some fields exist only in the live payload, never in the transcript (lines changed, model time, cache-miss causes), so the footer saves them for the report (see the README's *How it works*).

The next prompt's cost uses Claude Code's own `recache_tokens_if_cold` when the payload has it, and otherwise the last call's tokens.

### Subscription or API

The footer is written for how you pay. **On a subscription**, a session costs nothing until you pass your limits, so the footer is about the limit:

```
[Opus 5.5 · medium] context 0% | 5h limit 42% (this session ~22%), full in ~40m at this pace | cache 1h warm, 40m0s left
context 268.6k · 210 model calls · 200 tool calls · top tools: Bash: sed 45×, Bash: grep 36×, Bash: python3 31× · $11.53 at API prices
```

- `this session ~22%`: the points of the five-hour limit used since this session first saw the current window. It's approximate: other sessions running at the same time count too.
- `full in ~40m at this pace`: when the limit would run out at the pace seen so far. It appears only after 10 minutes of history, and only when that's before the window resets.
- Past the limit, with extra usage turned on, the first row says `extra usage: billed per token` instead.
- A cold cache shows the tokens the next prompt re-writes, not dollars.
- The second row shows what is using the limit (calls, the top three tools, agents). The cost appears only as a comparison.

**With an API key**, every token is billed, and the footer shows the token breakdown and the cost as before.

ccstats works out which one a session uses, first match wins:

1. `CCSTATS_PLAN=subscription` or `CCSTATS_PLAN=api`.
2. The payload has `rate_limits`: only subscriptions get them. Not every payload carries them, so a session that has had them once is remembered.
3. What was decided earlier in the session.
4. `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_USE_BEDROCK` or `CLAUDE_CODE_USE_VERTEX` is set: API.
5. `oauthAccount.billingType` in `~/.claude.json` names a subscription. Only that field and `hasExtraUsageEnabled` are read, once per session.
6. Otherwise API.

The decision and the rule that made it are saved in the session's snapshot (`plan`, `plan_from` in `~/.claude/cache/ccstats/live/<session>.json`), so you can check why the footer looks the way it does.

## pi

`ccstats init pi` copies the footer to `~/.pi/agent/extensions/ccstats-footer.ts`. It shows the same two rows as the Claude Code footer. Restart pi to load it.

pi loads every extension in that folder, and two footers would fight over the status area. If another footer calls `setFooter`, `init pi` keeps it. Run `ccstats init pi --replace` to select ccstats; the old file is renamed to `<name>.bak-<date>`, which pi ignores. `PI_CODING_AGENT_DIR` changes the agent folder (default `~/.pi/agent`).

## Codex

`ccstats init codex` registers ccstats as the Codex CLI footer provider. Codex needs a CLI with custom status-line support (tested on 0.173.0). Restart Codex to load it.

### Times are durations, not clock times

The footer says `resets in 1h20m` and `full in ~40m`, not `resets 12:00`. A clock time leaves you asking whose 12:00 it is, and on a 24-hour clock whether 12:00 is noon. A duration means the same thing in every time zone and is the number you act on anyway.
