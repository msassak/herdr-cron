#!/bin/sh
# Create and bootstrap the OrbStack Ubuntu VM used for Linux testing.
set -eu

vm="${HERDR_CRON_LINUX_VM:-herdr-cron-linux}"

if ! command -v orb >/dev/null 2>&1; then
  echo "orb (OrbStack) is required on macOS to bootstrap the Linux VM." >&2
  exit 1
fi

if ! orb list -q 2>/dev/null | grep -Fxq "$vm"; then
  echo "Creating OrbStack Ubuntu VM '$vm'..."
  orb create ubuntu "$vm"
else
  echo "OrbStack VM '$vm' already exists."
fi

echo "Bootstrapping build tools, mise, Rust, and herdr-core (hc) in '$vm'..."
orb -m "$vm" bash -lc '
  set -euo pipefail
  sudo apt-get update -qq
  sudo apt-get install -y -qq build-essential curl git pkg-config >/dev/null

  export PATH="$HOME/.local/bin:$HOME/.local/share/mise/shims:$PATH"

  if ! command -v mise >/dev/null 2>&1; then
    curl -fsSL https://mise.run | sh
  fi

  if ! command -v hc >/dev/null 2>&1; then
    curl -fsSL https://releases.herdr.dev/core/install.sh | sh
  fi

  cd "$1"
  mise trust -y "$1/mise.toml"
  mise install
  echo "Linux VM ready:"
  mise exec -- rustc --version
  hc --version
' -- "$PWD"
