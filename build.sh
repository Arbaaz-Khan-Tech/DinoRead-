#!/usr/bin/env bash
# Build DinoReads (optimized). Needs Rust (https://rustup.rs) and the GTK 4 runtime.
#
# With the GTK development files installed (recommended):
#     sudo apt install libgtk-4-dev pkg-config
# Without them, a small shim links against the GTK 4 runtime that Ubuntu already has.
set -euo pipefail
cd "$(dirname "$0")"

if ! command -v cargo >/dev/null; then
  echo "Rust is not installed. Install it with:"
  echo "  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh"
  exit 1
fi

if command -v pkg-config >/dev/null && pkg-config --exists gtk4 2>/dev/null; then
  echo "Using system pkg-config ($(pkg-config --modversion gtk4))"
else
  echo "GTK 4 development files not found: linking against the installed GTK 4 runtime instead."
  export PKG_CONFIG="$PWD/build-aux/pkg-config-shim"
fi

cargo build --release "$@"
echo
echo "Built: $PWD/target/release/dinoreads"
echo "Install it with: ./install.sh"
