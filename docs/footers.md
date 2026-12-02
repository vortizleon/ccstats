# Footers

## Claude Code

`ccstats init claude` points the Claude Code status line at ccstats. Its first row shows the model, context percentage, any five-hour rate limit, and the prompt-cache state. When the cache is cold, it also shows an estimate of the next prompt's cost, for example `next prompt ~$0.01 (re-writes 87.3k tokens)`. That estimate counts only the re-written context, not the next prompt's output or tool results. The second row shows ccstats usage.

- `--guard` also prompts on repeated Claude Code shell commands (`ccstats init claude --guard` or `ccstats init both --guard`).
- The setup sets a five-second status-line refresh so the cache countdown updates while idle. Rerun `ccstats init claude` to add it to an existing ccstats footer. An existing refresh interval takes precedence.
- To switch from a custom wrapper, run `ccstats init claude --replace`. Existing wrappers can still call `ccstats --statusline` for the usage row.

## pi

`ccstats init pi` copies the footer to `~/.pi/agent/extensions/ccstats-footer.ts`. It shows the same two rows as the Claude Code footer. Restart pi to load it.

pi loads every extension in that folder, and two footers would fight over the status area. If another footer calls `setFooter`, `init pi` keeps it. Run `ccstats init pi --replace` to select ccstats; the old file is renamed to `<name>.bak-<date>`, which pi ignores. `PI_CODING_AGENT_DIR` changes the agent folder (default `~/.pi/agent`).

## Codex

`ccstats init codex` registers ccstats as the Codex CLI footer provider. Codex needs a CLI with custom status-line support (tested on 0.173.0). Restart Codex to load it.
