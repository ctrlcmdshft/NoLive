#!/bin/sh
# Build and install NoLive from a clone of this repository.
# This script does not download release binaries.
set -eu

cd "$(/usr/bin/dirname "$0")/.." || exit 1
ROOT="$(pwd)"
if [ ! -f "${ROOT}/Cargo.toml" ] || [ ! -f "${ROOT}/Cargo.lock" ] || [ ! -f "${ROOT}/src/macos_bridge.mm" ]; then
  echo "error: build NoLive from a clone of https://github.com/ctrlcmdshft/NoLive" >&2
  echo "error: this script does not download release binaries" >&2
  echo "Clone the repository, then run: bash scripts/install-macos.sh" >&2
  exit 1
fi

exec /bin/bash "${ROOT}/scripts/install-macos.sh" "$@"
