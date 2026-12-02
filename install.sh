#!/bin/sh
# Install ccstats and its price table from vortizleon/ccstats.
set -eu

repo=vortizleon/ccstats
ref="${CCSTATS_REF:-main}"
bin_dir="${CCSTATS_BIN_DIR:-$HOME/.local/bin}"

fail() {
    echo "ccstats install: $1" >&2
    exit 1
}

command -v curl >/dev/null 2>&1 || fail "curl is required"
python3 -c 'import sys; sys.exit(sys.version_info < (3, 13))' 2>/dev/null \
    || fail "Python 3.13 or newer is required on your PATH"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

download() {
    file="$1"
    if [ -n "${CCSTATS_GITHUB_TOKEN:-}" ]; then
        printf 'Authorization: Bearer %s\nAccept: application/vnd.github.raw+json\n' "$CCSTATS_GITHUB_TOKEN" \
            | curl -fsSL --header @- --get --data-urlencode "ref=$ref" \
                --output "$tmp/$file" "https://api.github.com/repos/$repo/contents/$file"
    else
        curl -fsSL --output "$tmp/$file" "https://raw.githubusercontent.com/$repo/$ref/$file"
    fi
}

for asset in ccstats ccstats-prices.toml pi-footer.ts; do
    download "$asset" && [ -s "$tmp/$asset" ] \
        || fail "could not download $asset from $repo at $ref. For private access, set CCSTATS_GITHUB_TOKEN."
done

mkdir -p "$bin_dir"
install -m 644 "$tmp/ccstats-prices.toml" "$bin_dir/ccstats-prices.toml"
install -m 755 "$tmp/ccstats" "$bin_dir/ccstats"
install -m 644 "$tmp/pi-footer.ts" "$bin_dir/pi-footer.ts"

echo "Installed ccstats ($ref) to $bin_dir"
case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *) echo "Add it to PATH: export PATH=\"$bin_dir:\$PATH\"" ;;
esac
echo "Next: ccstats init claude, ccstats init codex, ccstats init pi, or ccstats init both"
