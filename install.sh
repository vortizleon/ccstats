#!/bin/sh
# Build and install ccstats from vortizleon/ccstats into ~/.local/bin.
# Needs git, curl, a C linker and Rust 1.88 or newer (see README.md, Prerequisites).
set -eu

repo_url="https://github.com/vortizleon/ccstats"
raw_url="https://raw.githubusercontent.com/vortizleon/ccstats"
ref="${CCSTATS_REF:-main}"
bin_dir="${CCSTATS_BIN_DIR:-$HOME/.local/bin}"
min_rust="1.88"

fail() {
    echo "ccstats install: $1" >&2
    exit 1
}

command -v git >/dev/null 2>&1 || fail "git is required"
command -v curl >/dev/null 2>&1 || fail "curl is required"
command -v cc >/dev/null 2>&1 || fail "a C linker (cc) is required: run 'xcode-select --install' on macOS, or install gcc or clang (build-essential on Debian/Ubuntu)"
command -v cargo >/dev/null 2>&1 || fail "cargo is required: install Rust $min_rust or newer from https://rustup.rs"
command -v rustc >/dev/null 2>&1 || fail "rustc is required: install Rust $min_rust or newer from https://rustup.rs"

rust_version="$(rustc --version | awk '{print $2}')"
lowest="$(printf '%s\n%s\n' "$min_rust" "$rust_version" | sort -V | head -n 1)"
[ "$lowest" = "$min_rust" ] || fail "Rust $min_rust or newer is required, found $rust_version (update with 'rustup update stable')"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "Building ccstats from $ref. The first build takes a few minutes."
cargo install --locked --git "$repo_url" --branch "$ref" --root "$tmp/root" ccstats \
    || fail "cargo install failed"

for asset in ccstats-prices.toml pi-footer.ts; do
    curl -fsSL --output "$tmp/$asset" "$raw_url/$ref/$asset" \
        || fail "could not download $asset from $ref"
done

mkdir -p "$bin_dir"
install -m 755 "$tmp/root/bin/ccstats" "$bin_dir/ccstats"
install -m 644 "$tmp/ccstats-prices.toml" "$bin_dir/ccstats-prices.toml"
install -m 644 "$tmp/pi-footer.ts" "$bin_dir/pi-footer.ts"

echo "Installed ccstats ($ref) to $bin_dir"
case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *) echo "Add it to PATH: export PATH=\"$bin_dir:\$PATH\"" ;;
esac
echo "Next: ccstats init claude, ccstats init codex, ccstats init pi, or ccstats init both"
