# Contributing

## Use your checkout while developing

From the repository root, link the command and its price file into your local bin directory. This replaces any standalone copies at those paths.

```sh
mkdir -p "$HOME/.local/bin"
ln -sfn "$PWD/ccstats" "$HOME/.local/bin/ccstats"
ln -sfn "$PWD/ccstats-prices.toml" "$HOME/.local/bin/ccstats-prices.toml"
ln -sfn "$PWD/pi-footer.ts" "$HOME/.local/bin/pi-footer.ts"
```

Edits, branch switches, and pulls in this checkout take effect the next time you run `ccstats`. Restart a running Codex CLI to reload its ccstats footer server. To return to a standalone install, unlink both files from `~/.local/bin` and rerun the installer.
