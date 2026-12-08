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
  - the five-hour limit's reset time from 80% used; the seven-day limit from 50%;
  - `cache miss: <cause>` for five minutes after a miss, with the tokens it re-cached: why the last prompt cost more than it should have.
- **Footer, second row: running totals** of this session. It's already full, so a new field there has to replace one.
- **Report: anything that needs more than one session to mean something,** or that you act on by changing your setup instead of your next message: which sessions were expensive, which context gets re-read, how skill versions compare, the history of cache misses. A difference seen in one session at a glance would mislead you.

The footer also works as the report's sensor. Some fields exist only in the live payload, never in the transcript (lines changed, model time, cache-miss causes), so the footer saves them for the report (see the README's *How it works*).

The next prompt's cost uses Claude Code's own `recache_tokens_if_cold` when the payload has it, and otherwise the last call's tokens.

## pi

`ccstats init pi` copies the footer to `~/.pi/agent/extensions/ccstats-footer.ts`. It shows the same two rows as the Claude Code footer. Restart pi to load it.

pi loads every extension in that folder, and two footers would fight over the status area. If another footer calls `setFooter`, `init pi` keeps it. Run `ccstats init pi --replace` to select ccstats; the old file is renamed to `<name>.bak-<date>`, which pi ignores. `PI_CODING_AGENT_DIR` changes the agent folder (default `~/.pi/agent`).

## Codex

`ccstats init codex` registers ccstats as the Codex CLI footer provider. Codex needs a CLI with custom status-line support (tested on 0.173.0). Restart Codex to load it.
