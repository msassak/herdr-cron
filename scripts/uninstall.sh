#!/bin/sh
# Remove herdr-cron completely: the login service, the installed binary, and the
# default config (including the crontab), run history, and logs.
# Usage: uninstall.sh [--yes]
set -eu

os="$(uname -s)"
label=com.github.msassak.herdr-cron
unit_name=herdr-cron.service
bin="$HOME/.local/bin/herdr-cron"
case "${XDG_CONFIG_HOME:-}" in
  /*) xdg_config="$XDG_CONFIG_HOME" ;;
  *) xdg_config="$HOME/.config" ;;
esac
case "${XDG_STATE_HOME:-}" in
  /*) xdg_state="$XDG_STATE_HOME" ;;
  *) xdg_state="$HOME/.local/state" ;;
esac
config="$xdg_config/herdr-cron"
state="$xdg_state/herdr-cron"

case "$os" in
  Darwin)
    service_desc="LaunchAgent"
    service_file="$HOME/Library/LaunchAgents/$label.plist"
    logs="$HOME/Library/Logs/herdr-cron"
    ;;
  Linux)
    service_desc="systemd user service"
    service_file="$xdg_config/systemd/user/$unit_name"
    logs="$state"
    ;;
  *)
    service_desc="login service"
    service_file=""
    logs="$state"
    ;;
esac

case "${1:-}" in
  "" | --yes | -y) ;;
  *) echo "usage: $0 [--yes]" >&2; exit 2 ;;
esac

echo "This removes the herdr-cron $service_desc and deletes:"
for path in "$bin" "$config" "$state"; do
  echo "  $path"
done
if [ "$logs" != "$state" ]; then
  echo "  $logs"
fi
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

# Remove the login service before the binary that knows how to remove it safely.
case "$os" in
  Darwin)
    if [ -x "$bin" ]; then
      "$bin" daemon uninstall
    elif command -v herdr-cron >/dev/null 2>&1; then
      herdr-cron daemon uninstall
    elif [ -f "$service_file" ]; then
      if ! grep -q 'herdr-cron managed LaunchAgent' "$service_file"; then
        echo "error: $service_file was not written by herdr-cron; remove it yourself" >&2
        exit 1
      fi
      launchctl bootout "gui/$(id -u)/$label" 2>/dev/null || true
      rm -f "$service_file"
      echo "LaunchAgent removed."
    fi
    ;;
  Linux)
    if [ -x "$bin" ]; then
      "$bin" daemon uninstall
    elif command -v herdr-cron >/dev/null 2>&1; then
      herdr-cron daemon uninstall
    elif [ -f "$service_file" ]; then
      if ! grep -q 'herdr-cron managed systemd unit' "$service_file"; then
        echo "error: $service_file was not written by herdr-cron; remove it yourself" >&2
        exit 1
      fi
      systemctl --user disable --now "$unit_name" 2>/dev/null || true
      rm -f "$service_file"
      systemctl --user daemon-reload 2>/dev/null || true
      echo "systemd user service removed."
    fi
    ;;
esac

rm -f "$bin"
rm -rf "$config" "$state"
if [ "$logs" != "$state" ]; then
  rm -rf "$logs"
fi
echo "Removed herdr-cron, its config, run history, and logs."
if [ -n "$custom" ]; then
  echo "config.toml set these paths outside $config; delete them yourself:"
  echo "$custom" | sed 's/^/  /'
fi
echo "Jobs already running in Herdr Core terminals were left alone."
