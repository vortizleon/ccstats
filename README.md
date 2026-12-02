# ccstats

Live status lines and local usage reports for Claude Code and Codex.

## Install and set up

Requires Python 3.13+. The Codex footer requires a CLI with custom status-line support (tested on 0.173.0).

```sh
git clone https://github.com/vortizleon/ccstats.git
cd ccstats
mkdir -p "$HOME/.local/bin"
install -m 755 ccstats "$HOME/.local/bin/ccstats"
"$HOME/.local/bin/ccstats" init
```

Pick **Claude Code**, **Codex**, or **Both**, then restart the selected clients. With `~/.local/bin` on your `PATH`, you can also select directly:

```sh
ccstats init claude
ccstats init codex
ccstats init both
```

Setup keeps existing custom footers unless you pass `--replace`. Add `--guard` to `init claude` or `init both` to prompt on repeated Claude Code shell commands. To update, pull and rerun `install`.

The Claude Code setup points directly to ccstats. Its first row shows the model, context percentage, and any five-hour rate limit or prompt-cache expiry reported by Claude Code. The second row shows ccstats usage. To switch from a custom wrapper, run `ccstats init claude --replace`. Existing wrappers can still call `ccstats --statusline` for the usage row.

## Usage

```sh
ccstats                                # help and examples
ccstats --source claude                 # Claude Code, last 24 hours
ccstats --source codex                  # Codex, last 24 hours
ccstats --source codex --statusline      # current or latest Codex thread
ccstats --days 7 --top 0                 # Claude Code summary
```

Report flags default to Claude Code. Use `--source codex` to switch.

The Codex footer shows the current model and context percentage above a usage breakdown, followed by the active permissions mode when available. New input excludes cache reads and writes. The `--statusline --source codex` command shows additional rollout details, including distinct tools, the top tool, and whether the last request hit the cache.

Reports run offline. Claude Code report costs are estimates. The live Codex footer shows cost when the client provides it.
