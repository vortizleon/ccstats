# ccstats

**See what your Claude Code session is costing you while it runs, and find out afterwards where the tokens went.**

ccstats is a single Rust binary that adds a live usage footer to Claude Code (plus Codex and pi) and builds reports from the transcripts already on your disk. It runs offline: no account, no telemetry, no network calls.

![Claude Code footer with a cold cache and the next prompt's cost](docs/statusline-next-prompt.png)

## Why

Claude Code shows you a context percentage. What it doesn't show you:

- **Whether the prompt cache is still warm.** Once the cache expires (after 5 idle minutes by default), your next prompt re-sends the whole context at the cache-write price. A 3-word follow-up can cost more than the long prompt before it.
- **What the next prompt will cost** before you send it.
- **What subagents are spending.** An Agent call can quietly burn more than the session that started it.
- **Which context is re-read on every call.** A `CLAUDE.md`, a memory file, a skill listing, hook output or MCP instructions get loaded once and then paid for again on every model call that follows.
- **Which sessions were expensive, and why.**

ccstats answers each of these: live in the footer while you work, and in a report when you look back.

## The live footer

`ccstats init claude` sets up a two-row status line that refreshes every 5 seconds, even while you're idle:

```
[Sonnet 5.5] context 5% | cache 5m cold | next prompt ~$0.12 (re-writes 47.1k tokens)
context 46.8k · 21 model calls · new input 52 · cache write 46.6k · cache read 801.5k · output 7.2k · 17 tool calls · top tool "Bash: for" (4×) · 0 agents (0) · $0.28
```

| Field | What it tells you |
|---|---|
| `cache 5m warm, 4m50s left` / `cache 5m cold` | The cache lifetime and a countdown while it's warm. Reply before it runs out and the next prompt reads the context from cache, at a fraction of the price. |
| `next prompt ~$0.12 (re-writes 47.1k tokens)` | Shown once the cache is cold: the price of re-writing your context. It's the reason to `/compact` or `/clear` before you come back to a long session. |
| `context 46.8k` | Tokens in the last request: what every new call carries. |
| `cache write` / `cache read` / `new input` / `output` | Where the session's tokens went. Cache reads are cheap; cache writes are not. |
| `top tool "Bash: for" (4×)` | The most-repeated tool call. Useful for spotting a loop. |
| `2 agents (310.4k)` | Subagents started in this session and the tokens they used. |
| `$0.28` | Session cost: Claude Code's own figure when it reports one, otherwise an estimate from list prices (`~$`). |

The first row also shows the model, the context percentage and any five-hour rate limit Claude Code reports.

| Cache warm | Cache cold |
|---|---|
| ![Footer with a warm prompt cache](docs/statusline-cache-warm.png) | ![Footer with a cold prompt cache](docs/statusline-cache-cold.png) |

Optional: `ccstats init claude --guard` adds a hook that asks you before the same shell command runs for the 10th time in a session (`CCSTATS_REPEAT_LIMIT` changes the limit), which catches an agent stuck retrying.

## Reports: where did the tokens go?

`ccstats` reads the transcripts in `~/.claude/projects` and ranks your sessions by cost, subagents included:

```
$ ccstats --days 7 --top 1
ccstats  last 7 d · 12 sessions · costs are estimates

COST $75.82   INPUT 2.8k   CACHE WRITE 2.8M   CACHE READ 217.7M   OUTPUT 1.4M   MODEL CALLS 1,305   TOOL CALLS 1,313

SESSION                                  COST  SHARE             CALLS  TOOLS  CACHE READ  OUTPUT
───────────────────────────────────────────────────────────────────────────────────────────────────
Settings page and PDF upload           $11.57  ██░░░░░░░░   15%    159    153       31.8M  157.0k
Mobile sidebar and savings accounts    $11.43  ██░░░░░░░░   15%    186    195       34.1M  157.6k
Rust rewrite planning                   $8.28  █░░░░░░░░░   11%    100     94        8.8M   60.4k
  ↳ [general-purpose/opus] Rewrite c…   $7.89  █░░░░░░░░░   10%     58     70       10.9M  209.3k
...
```

The `↳` row is a subagent: here, one Agent call cost almost as much as the session that started it.

The top sessions then get a breakdown of **what was loaded into context and what that cost over the rest of the session**:

```
Context loaded  loaded once, then re-read on every model call after it
SOURCE                                    LOADED~  × CALLS  RE-READ~
──────────────────────────────────────────────────────────────────────────────
(skill list: names + descriptions)           5.0k     ×156    781.2k  ████████████
(hook output) PreToolUse:Bash                7.5k      ×82    618.2k  █████████░░░
(MCP instructions)                           1.1k     ×166    182.8k  ███░░░░░░░░░
~/.claude/projects/.../memory/MEMORY.md        61     ×159      9.7k  ░░░░░░░░░░░░
~/.claude/CLAUDE.md                             1     ×159       159  ░░░░░░░░░░░░

Tools
TOOL                   CALLS    IO~  RE-READ~
───────────────────────────────────────────────────────────
Bash: sed                 41  46.5k      4.6M  ████████████
Bash: grep                32  23.2k      1.9M  █████████░░░
```

Read each row as `LOADED~ × CALLS = RE-READ~`. `LOADED~` is how big something was, `× CALLS` is how many model calls it rode along for (an average when it was loaded more than once, like hook output), and `RE-READ~` is the product: what keeping it in context actually cost. A 5k skill list that rides along for 156 calls is 780k tokens.

The skill list is the name and one-line description of every skill you have installed. Claude Code puts it in context at the start of every session so the model knows which skills it can load. It's there whether or not a skill is ever used, so each installed skill costs its description on every call. Uninstalling skills or plugins you don't use is the way to shrink it. This is where you find the instruction file, memory, MCP server or chatty hook worth trimming, and the tool whose output is filling your context.

Each session also lists the plugins that were available and the plugins and MCP servers actually used.

```sh
ccstats                         # help and examples
ccstats --source claude         # Claude Code, last 24 hours
ccstats --days 7 --top 0        # 7-day summary, no per-session breakdown
ccstats --hours 3               # just the last 3 hours
ccstats --session 0757          # one session by ID prefix, with its breakdown
ccstats --rows 30               # longer breakdown tables
ccstats --source codex          # Codex, last 24 hours
ccstats --source pi             # pi, last 24 hours
```

Columns marked `~` are estimates (characters / 4). Set `NO_COLOR=1` to turn colours off.

## Skill versions: did the new version help?

A skill changes separately from the agent: you edit a `SKILL.md`, a plugin updates, a bundled skill changes with a Claude Code release. `ccstats skills` gives each skill load a version (a hash of the text the model actually received) and shows how the turns each version ran in went:

```
$ ccstats skills dataviz
ccstats skills  last 30 d · 1 skill · 2 versions · 2 loads · costs are estimates

SKILL    VERSION         LOADS  FIRST       LAST        BODY~  TURN $  CALLS  TOOLS  ERRORS  INTERRUPTED  RE-READ~
──────────────────────────────────────────────────────────────────────────────────────────────────────────────────
dataviz  086c90588e38  1 small  2026-12-03  2026-12-03   1.8k   $3.14     41     45       0          0/1    176.6k
         b1eb76e38cb4  1 small  2026-12-03  2026-12-03   1.9k   $2.67     32     34       0          0/1     60.9k
```

A turn runs from the skill load to your next prompt. `--diff` shows what changed between the last two versions, here a rule added to a bundled skill between two Claude Code releases:

```
$ ccstats skills dataviz --diff
--- 086c90588e38
+++ b1eb76e38cb4
@@ -78,6 +78,9 @@
+- **Plot the data you have.** Summary numbers (mean, SD, n, r, a few known points)
+  support a summary form; if you simulate points, bins or gaps to fit them, the
+  figure itself says "simulated" - a note in chat or a comment does not travel with it.
```

Bodies are kept in `~/.claude/cache/ccstats/skills/<hash>.md`, so you can still diff versions after Claude Code deletes old transcripts. Versions run on different tasks, so read a difference as a lead, not a result; versions with fewer than 5 loads are marked `small`. Why the version is a hash of the body and not Claude Code's own skill digest: [docs/skill-versions.md](docs/skill-versions.md).

## Install

macOS and Linux. The installer builds from source (it needs Rust 1.88+, a C linker, git and curl; see [Prerequisites](#prerequisites)) and puts `ccstats` in `~/.local/bin`:

```sh
curl -fsSLo ccstats-install.sh https://raw.githubusercontent.com/vortizleon/ccstats/main/install.sh && sh ccstats-install.sh
ccstats init
```

`ccstats init` asks which client to set up: **Claude Code**, **Codex**, **pi**, or **Both** (Claude Code and Codex). Restart the client afterwards. You can also name it directly:

```sh
ccstats init claude          # add --guard for the repeat-command prompt
ccstats init codex
ccstats init both
ccstats init pi
```

Setup keeps an existing custom status line unless you pass `--replace`. If you have your own wrapper script, call `ccstats --statusline` from it to get just the usage row. To update, rerun the installer.

Set `CCSTATS_BIN_DIR` to install somewhere else, or `CCSTATS_REF` to build a branch or tag.

### Prerequisites

- **Rust 1.88 or newer**, with cargo. Install it with [rustup](https://rustup.rs): `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`, then open a new shell or run `. "$HOME/.cargo/env"`. Distribution packages are often too old, so prefer rustup. Check with `rustc --version`.
- **A C linker.** macOS: `xcode-select --install`. Debian or Ubuntu: `sudo apt install build-essential`. Fedora: `sudo dnf install gcc`. Arch: `sudo pacman -S base-devel`.
- **git** and **curl**. macOS has both after the command-line tools are installed.

Plus the clients you use: **Claude Code**, **Codex CLI 0.173 or newer** (it needs custom status-line support), or **pi**. Python is not needed.

### Manual install

```sh
git clone https://github.com/vortizleon/ccstats.git
cd ccstats
cargo install --locked --path .
ccstats init
```

This puts `ccstats` in `~/.cargo/bin`. Or copy a release build into `~/.local/bin`, with the price file and the pi footer next to it:

```sh
cargo build --release
mkdir -p "$HOME/.local/bin"
install -m 755 target/release/ccstats "$HOME/.local/bin/ccstats"
install -m 644 ccstats-prices.toml "$HOME/.local/bin/ccstats-prices.toml"
install -m 644 pi-footer.ts "$HOME/.local/bin/pi-footer.ts"
"$HOME/.local/bin/ccstats" init
```

The binary reads `ccstats-prices.toml` and `pi-footer.ts` from its own directory (symlinks resolved). When a file is missing there, it uses the copy built into the binary, so `cargo install` works without extra files.

Coming from the Python version? Rerun `ccstats init` for each client. Footers that already point at a `ccstats` command are updated to the new path, and the cache in `~/.claude/cache/ccstats` keeps working.

## Codex and pi

- **Codex**. `ccstats init codex` registers the Codex CLI footer. It shows model, effort, context, and permissions, with ChatGPT account limits or an API token breakdown depending on how you connected. `ccstats --statusline --source codex` reads local transcripts and shows distinct tools, the top tool, and whether the last request hit the cache.
- **pi**: `ccstats init pi` installs the same two-row footer as Claude Code as a pi extension. Reports read `~/.pi/agent/sessions`.

Per-client details, including how `--replace` handles an existing footer, are in [docs/footers.md](docs/footers.md).

## How it works

- **Live footer:** Claude Code pipes a JSON payload to `ccstats --claude-footer` on every refresh. ccstats reads the session transcript incrementally (a byte offset and running totals per session in `~/.claude/cache/ccstats/`), so it stays fast on long sessions.
- **Reports** parse the JSONL transcripts that Claude Code, Codex and pi already write locally.
- **What only the footer sees** (lines added and removed, model time, Claude Code's own cost, prompt-cache misses and their causes, effort) isn't in the transcript. The footer saves the latest of it per session in `~/.claude/cache/ccstats/live/`, and the report shows it as a `live` line in the session breakdown.
- Nothing is uploaded. ccstats has no network code.

## Costs and prices

Transcripts don't record cost, so ccstats estimates it (marked `~`) from token counts and the list prices in `ccstats-prices.toml`. Cache writes are priced at the 5-minute rate.

- **This is not your bill.** On a subscription plan there is no per-token bill; read the figure as the API-equivalent cost, useful for comparing sessions.
- Unknown models are left out and reported as unpriced, never guessed from a similar name.
- The report warns when the price table's `last_verified` date is more than 60 days old.

To update prices, check the [current Claude prices](https://platform.claude.com/docs/en/about-claude/pricing), edit or add the matching `[models."..."]` table in `ccstats-prices.toml`, and set `last_verified` to today. The copy next to the binary takes precedence over the built-in one. Model names match exactly, or with a dated suffix (`-20251001`) or a `[1m]` tag removed, so a new model stays unpriced until you add it.

pi models use the same price table, matched on the model id. The live Codex footer shows cost when Codex provides it.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for building, testing and the parity harness against the original Python script.
