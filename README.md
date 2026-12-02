# ccstats

Live status lines and local usage reports for Claude Code and Codex.

## Install and set up

Requires Python 3.13+. The Codex footer requires a CLI with custom status-line support (tested on 0.173.0).

The installer uses curl. For this private repository, export `CCSTATS_GITHUB_TOKEN` with a [GitHub token](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens) that has read access to the repository's contents, then run:

```sh
installer="$(mktemp)"
printf 'Authorization: Bearer %s\nAccept: application/vnd.github.raw+json\n' "$CCSTATS_GITHUB_TOKEN" \
  | curl -fsSL --header @- --output "$installer" \
      https://api.github.com/repos/vortizleon/ccstats/contents/install.sh \
  && sh "$installer"
rm -f "$installer"
```

This installs `ccstats` and `ccstats-prices.toml` into `~/.local/bin` (override with `CCSTATS_BIN_DIR`, or pick a branch with `CCSTATS_REF`). Then run `ccstats init`.

Manual install from a clone:

```sh
git clone https://github.com/vortizleon/ccstats.git
cd ccstats
mkdir -p "$HOME/.local/bin"
install -m 755 ccstats "$HOME/.local/bin/ccstats"
install -m 644 ccstats-prices.toml "$HOME/.local/bin/ccstats-prices.toml"
"$HOME/.local/bin/ccstats" init
```

The price file must sit next to the script.

Pick **Claude Code**, **Codex**, or **Both**, then restart the selected clients. With `~/.local/bin` on your `PATH`, you can also select directly:

```sh
ccstats init claude
ccstats init codex
ccstats init both
```

Setup keeps existing custom footers unless you pass `--replace`. Add `--guard` to `init claude` or `init both` to prompt on repeated Claude Code shell commands. To update, rerun the installer or pull and repeat the manual install.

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

## Cost estimates and prices

Transcripts have no cost, so Claude Code report costs (marked `~`) multiply token counts by the list prices in `ccstats-prices.toml`. Edit that file to change prices; do not edit the script.

- Unknown models are left out and reported as unpriced. They are never guessed from a similar name.
- The report warns when `last_verified` is more than 60 days old.
- These figures are not your bill. On a subscription plan there is no per-token bill, so the number is only an API-equivalent figure for comparing sessions.

To update prices:

1. Check the [current Claude prices](https://platform.claude.com/docs/en/about-claude/pricing).
2. Edit the matching `[models."..."]` table in `ccstats-prices.toml`, or add a table for a new model.
3. Set `last_verified` to today's date.

Model names match exactly, or with a dated suffix (`-20251001`) or a `[1m]` tag removed. Nothing else is matched, so a new model such as `claude-opus-5-6` stays unpriced until you add it.
