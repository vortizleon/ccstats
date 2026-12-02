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
