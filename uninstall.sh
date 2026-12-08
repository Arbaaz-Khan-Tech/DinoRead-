#!/usr/bin/env bash
# Remove a per-user DinoReads install (made with ./install.sh).
# Your highlights/vocabulary (~/.local/share/dinoreads) and settings (~/.config/dinoreads)
# are kept unless you pass --purge.  For the .deb:  sudo apt remove dinoreads
set -uo pipefail
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
CONF="${XDG_CONFIG_HOME:-$HOME/.config}"
BIN="$HOME/.local/bin/dinoreads"
[[ -x "$BIN" ]] || BIN="$(command -v dinoreads || true)"

if [[ -n "$BIN" && -x "$BIN" ]]; then
  "$BIN" --remove-shortcuts 2>/dev/null
  "$BIN" --autostart=off 2>/dev/null
  "$BIN" --quit 2>/dev/null
fi
rm -f "$HOME/.local/bin/dinoreads" "$DATA/applications/io.github.dinoreads.DinoReads.desktop"
find "$DATA/icons/hicolor" -name dinoreads.png -delete 2>/dev/null

if [[ "${1:-}" == "--purge" ]]; then
  rm -rf "$DATA/dinoreads" "$CONF/dinoreads" "${XDG_CACHE_HOME:-$HOME/.cache}/dinoreads"
  echo "Removed DinoReads and all its data."
else
  echo "Removed DinoReads. Your highlights and vocabulary are still in $DATA/dinoreads (use --purge to delete)."
fi
