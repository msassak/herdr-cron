#!/bin/sh
# Build herdr-cron and install it to ~/.local/bin.
set -eu

cd "$(dirname "$0")/.."
cargo build --release --locked

bin="$HOME/.local/bin"
mkdir -p "$bin"
tmp="$bin/.herdr-cron.tmp.$$"
trap 'rm -f "$tmp"' EXIT
cp "${CARGO_TARGET_DIR:-target}/release/herdr-cron" "$tmp"
chmod 755 "$tmp"
mv -f "$tmp" "$bin/herdr-cron"

echo "Installed $bin/herdr-cron."
case ":$PATH:" in
  *":$bin:"*) ;;
  *) echo "warning: $bin is not on PATH; add it in your shell profile" >&2 ;;
esac
echo 'If the scheduler is running, run `herdr-cron daemon restart` to use this version.'
