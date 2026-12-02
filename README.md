# ccstats

Live status lines and local usage reports for Claude Code, Codex and pi.

## Install and set up

ccstats is a single Rust binary for macOS and Linux. It needs no Python at runtime.

Run the installer. It builds from source and copies `ccstats`, `ccstats-prices.toml` and `pi-footer.ts` into `~/.local/bin`:

```sh
curl -fsSLo ccstats-install.sh https://raw.githubusercontent.com/vortizleon/ccstats/main/install.sh && sh ccstats-install.sh
ccstats init
```

Set `CCSTATS_BIN_DIR` to install somewhere else, or `CCSTATS_REF` to build a branch or tag. The installer needs the prerequisites below; it stops with a clear message if one is missing.

### Prerequisites

Required on macOS and Linux:

- **Rust 1.88 or newer**, with cargo. Install it with [rustup](https://rustup.rs): `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`, then open a new shell or run `. "$HOME/.cargo/env"`. Distribution packages are often too old, so prefer rustup. Check with `rustc --version`.
- **A C linker.** macOS: `xcode-select --install`. Debian or Ubuntu: `sudo apt install build-essential`. Fedora: `sudo dnf install gcc`. Arch: `sudo pacman -S base-devel`.
- **git** and **curl**. macOS has both after the command-line tools are installed. Linux: install them from your package manager if missing.

Optional, depending on what you use:

- **Claude Code** for the Claude Code footer and reports.
- **Codex CLI 0.173 or newer** for the Codex footer. The footer needs a CLI with custom status-line support (tested on 0.173.0).
- **pi** for the pi footer.

Python is not needed to install or run ccstats. The parity tests in `tests/parity/` do need Python 3.13 or newer.

### Manual install

Install with cargo from a clone:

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

The binary reads `ccstats-prices.toml` and `pi-footer.ts` from its own directory (symlinks resolved), like the Python script did. When a file is not there, it uses the copy built into the binary, so `cargo install` works without extra files. To use edited prices, put your `ccstats-prices.toml` next to the binary or rebuild.

If you used the Python version before, rerun `ccstats init` for each client after installing. Footers that already point at a `ccstats` command are updated to the new path, and the statusline cache in `~/.claude/cache/ccstats` keeps working.

Developing on ccstats? See [CONTRIBUTING.md](CONTRIBUTING.md).

### Python reference

The original Python script (`ccstats`, Python 3.13+) stays in this repository as the behavioural reference. `tests/parity/run.sh` runs both on the same fixtures and diffs every mode. Only contributors need it; installing ccstats never touches Python.

The Rust binary matches the Python output byte for byte, with these intentional differences:

- Help and usage text is always plain. Python 3.14's argparse colours it on a terminal and wraps it to the terminal width.
- Errors that make Python print a traceback (invalid JSON on stdin, `CCSTATS_REPEAT_LIMIT` set to 0 or to a non-number) print one `ccstats: ...` line instead. The exit status is the same.
- Error text that comes from the operating system or a JSON/TOML parser (for example, a broken `settings.json` or `config.toml` during `init`) is worded differently.
- Malformed records that would crash the Python script (for example, a transcript line that is a JSON array, or a field of an unexpected type) are skipped or treated as empty.
- When `ccstats-prices.toml` or `pi-footer.ts` is missing next to the binary, the built-in copy is used. Python treated a missing price file as "no prices".

---

## Init

Pick **Claude Code**, **Codex**, **pi**, or **Both**, then restart the selected clients. With `~/.local/bin` on your `PATH`, you can also select directly:

```sh
ccstats init claude
ccstats init codex
ccstats init both
ccstats init pi
```

Setup keeps existing custom footers unless you pass `--replace`. Add `--guard` to `init claude` or `init both` to prompt on repeated Claude Code shell commands. To update, rerun the installer or pull and repeat the manual install.

Details for each client footer are in [docs/footers.md](docs/footers.md).

The Claude Code setup points directly to ccstats. Its first row shows the model, context percentage, and any five-hour rate limit or prompt-cache expiry reported by Claude Code. The second row shows ccstats usage. To switch from a custom wrapper, run `ccstats init claude --replace`. Existing wrappers can still call `ccstats --statusline` for the usage row.

### What it looks like

The first row shows the time left while the prompt cache is warm.

![Claude Code footer with a warm prompt cache](docs/statusline-cache-warm.png)

After the cache expires, the first row shows it as cold.

![Claude Code footer with a cold prompt cache](docs/statusline-cache-cold.png)

With a cold cache, the first row also estimates what the next prompt costs, since the whole context is re-written to the cache. The estimate counts only the re-written context, not the next prompt's output or tool results.

![Claude Code footer showing the next prompt cost](docs/statusline-next-prompt.png)

## Usage

```sh
ccstats                                # help and examples
ccstats --source claude                 # Claude Code, last 24 hours
ccstats --source codex                  # Codex, last 24 hours
ccstats --source codex --statusline      # current or latest Codex thread
ccstats --source pi                     # pi, last 24 hours
ccstats --days 7 --top 0                 # Claude Code summary
```

Report flags default to Claude Code. Use `--source codex` or `--source pi` to switch.

pi reports read the session files under `~/.pi/agent/sessions`. Cost uses the same price table as Claude Code, matched on the model id, so a pi model needs an entry in `ccstats-prices.toml` to be priced. `--statusline`, `--guard` and `--claude-footer` do not apply to pi.

The Codex footer shows the current model and context percentage above a usage breakdown, followed by the active permissions mode when available. New input excludes cache reads and writes. The `--statusline --source codex` command shows additional rollout details, including distinct tools, the top tool, and whether the last request hit the cache.

Reports run offline. Claude Code report costs are estimates. The live Codex footer shows cost when the client provides it.

## Cost estimates and prices

Transcripts have no cost, so Claude Code report costs (marked `~`) multiply token counts by the list prices in `ccstats-prices.toml`. Edit that file to change prices; do not edit the source. The copy next to the binary takes precedence over the one built into it.

- Unknown models are left out and reported as unpriced. They are never guessed from a similar name.
- The report warns when `last_verified` is more than 60 days old.
- These figures are not your bill. On a subscription plan there is no per-token bill, so the number is only an API-equivalent figure for comparing sessions.

To update prices:

1. Check the [current Claude prices](https://platform.claude.com/docs/en/about-claude/pricing).
2. Edit the matching `[models."..."]` table in `ccstats-prices.toml`, or add a table for a new model.
3. Set `last_verified` to today's date.

Model names match exactly, or with a dated suffix (`-20251001`) or a `[1m]` tag removed. Nothing else is matched, so a new model such as `claude-opus-5-6` stays unpriced until you add it.
