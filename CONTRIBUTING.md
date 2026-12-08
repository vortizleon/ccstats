# Contributing

## Build and test

```sh
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

## Use your checkout while developing

From the repository root, link the debug build and its data files into your local bin directory. This replaces any standalone copies at those paths.

```sh
cargo build
mkdir -p "$HOME/.local/bin"
ln -sfn "$PWD/target/debug/ccstats" "$HOME/.local/bin/ccstats"
ln -sfn "$PWD/ccstats-prices.toml" "$HOME/.local/bin/ccstats-prices.toml"
ln -sfn "$PWD/pi-footer.ts" "$HOME/.local/bin/pi-footer.ts"
```

The binary resolves its own symlink, so it reads `ccstats-prices.toml` and `pi-footer.ts` from the checkout. Rebuild after each change. Restart a running Codex CLI to reload its ccstats footer server. To return to a standalone install, remove the links from `~/.local/bin` and install again (see the README).

## Parity with the Python reference

The Python script `ccstats` is the reference for the Rust port. `tests/parity/run.sh` builds synthetic Claude Code, Codex and pi data in throwaway HOME directories, runs both versions in every mode (reports, statusline, footer, guard, Codex MCP, init with a stand-in `codex` CLI) and diffs stdout, stderr, the exit status and the files they write. It needs Python 3.13 or newer as `python3`.

```sh
cargo build
sh tests/parity/run.sh            # or RUST_BIN=target/release/ccstats sh tests/parity/run.sh
```

It never touches your real `~/.claude`, `~/.codex` or `~/.pi`.

### Intentional differences from the Python script

The Rust binary matches the Python output byte for byte, except:

- Help and usage text is always plain. Python 3.14's argparse colours it on a terminal and wraps it to the terminal width.
- Errors that make Python print a traceback (invalid JSON on stdin, `CCSTATS_REPEAT_LIMIT` set to 0 or to a non-number) print one `ccstats: ...` line instead. The exit status is the same.
- Error text that comes from the operating system or a JSON/TOML parser (for example, a broken `settings.json` or `config.toml` during `init`) is worded differently.
- Malformed records that would crash the Python script (for example, a transcript line that is a JSON array, or a field of an unexpected type) are skipped or treated as empty.
- A skill body is filed under the Skill call its `sourceToolUseID` names. Python files it under the most recent Skill call, which differs only when one response calls more than one skill. See [docs/skill-versions.md](docs/skill-versions.md).
- When `ccstats-prices.toml` or `pi-footer.ts` is missing next to the binary, the built-in copy is used. Python treated a missing price file as "no prices".
