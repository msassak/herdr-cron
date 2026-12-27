#!/bin/sh
# Dispatch a mise task to the requested OS (`macos` or `linux`).
# Runs natively when already on that OS, or inside the OrbStack Linux VM from macOS.
set -eu

if [ "$#" -ne 2 ]; then
  echo "usage: $0 <macos|linux> <mise-task>" >&2
  exit 2
fi

target="$1"
task="$2"
host="$(uname -s)"
vm="${HERDR_CRON_LINUX_VM:-herdr-cron-linux}"

case "$target" in
  macos)
    if [ "$host" != "Darwin" ]; then
      echo "herdr-cron: macOS tasks require a macOS host (current: $host)" >&2
      exit 1
    fi
    exec mise run "$task"
    ;;
  linux)
    if [ "$host" = "Linux" ]; then
      exec mise run "$task"
    fi
    if [ "$host" != "Darwin" ]; then
      echo "herdr-cron: unsupported host for linux target: $host" >&2
      exit 1
    fi
    if ! command -v orb >/dev/null 2>&1; then
      echo "herdr-cron: orb (OrbStack) not found; install OrbStack or run on Linux directly" >&2
      exit 1
    fi
    if ! orb list -q 2>/dev/null | grep -Fxq "$vm"; then
      echo "herdr-cron: OrbStack VM '$vm' not found; run \`mise run linux:setup\` first" >&2
      exit 1
    fi
    exec orb -m "$vm" bash -lc '
      set -euo pipefail
      export PATH="$HOME/.local/bin:$HOME/.local/share/mise/shims:$PATH"
      export CARGO_TARGET_DIR=target-linux
      cd "$1"
      mise trust -y "$1/mise.toml" >/dev/null 2>&1 || true
      exec mise run "$2"
    ' -- "$PWD" "$task"
    ;;
  *)
    echo "herdr-cron: unknown target '$target' (expected macos or linux)" >&2
    exit 2
    ;;
esac
