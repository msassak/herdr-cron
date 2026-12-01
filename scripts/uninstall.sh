#!/bin/sh
# Remove herdr-cron completely: the LaunchAgent, the installed binary, and the
# default config (including the crontab), run history, and logs.
# Usage: uninstall.sh [--yes]
set -eu

label=com.github.msassak.herdr-cron
bin="$HOME/.local/bin/herdr-cron"
plist="$HOME/Library/LaunchAgents/$label.plist"
case "${XDG_CONFIG_HOME:-}" in
  /*) config="$XDG_CONFIG_HOME/herdr-cron" ;;
  *) config="$HOME/.config/herdr-cron" ;;
esac
case "${XDG_STATE_HOME:-}" in
  /*) state="$XDG_STATE_HOME/herdr-cron" ;;
  *) state="$HOME/.local/state/herdr-cron" ;;
esac
logs="$HOME/Library/Logs/herdr-cron"

case "${1:-}" in
  "" | --yes | -y) ;;
  *) echo "usage: $0 [--yes]" >&2; exit 2 ;;
esac

echo "This removes the herdr-cron LaunchAgent and deletes:"
for path in "$bin" "$config" "$state" "$logs"; do
  echo "  $path"
done
if [ -z "${1:-}" ]; then
  if [ ! -t 0 ]; then
    echo "error: not a terminal; rerun with --yes to confirm" >&2
    exit 1
  fi
  printf 'Continue? [y/N] '
  read -r answer
  case "$answer" in
    y | Y | yes) ;;
    *) echo "Nothing removed."; exit 1 ;;
  esac
fi

# Paths set in config.toml outside the config directory can point anywhere, so
# they are only reported. Relative paths without ".." are deleted with it.
custom=""
if [ -f "$config/config.toml" ]; then
  custom=$(grep -E "^[[:space:]]*(crontab|state_dir)[[:space:]]*=[[:space:]]*[\"'](/|[^\"']*\.\.)" "$config/config.toml" || true)
fi

# Remove the LaunchAgent before the binary that knows how to remove it safely.
if [ "$(uname -s)" = Darwin ]; then
  if [ -x "$bin" ]; then
    "$bin" daemon uninstall
  elif command -v herdr-cron >/dev/null 2>&1; then
    herdr-cron daemon uninstall
  elif [ -f "$plist" ]; then
    if ! grep -q 'herdr-cron managed LaunchAgent' "$plist"; then
      echo "error: $plist was not written by herdr-cron; remove it yourself" >&2
      exit 1
    fi
    launchctl bootout "gui/$(id -u)/$label" 2>/dev/null || true
    rm -f "$plist"
    echo "LaunchAgent removed."
  fi
fi

rm -f "$bin"
rm -rf "$config" "$state" "$logs"
echo "Removed herdr-cron, its config, run history, and logs."
if [ -n "$custom" ]; then
  echo "config.toml set these paths outside $config; delete them yourself:"
  echo "$custom" | sed 's/^/  /'
fi
echo "Jobs already running in Herdr Core terminals were left alone."
