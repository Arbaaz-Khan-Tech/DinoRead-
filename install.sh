#!/usr/bin/env bash
# Install DinoReads for the current user only (no root needed):
#   ~/.local/bin/dinoreads, app-menu entry, icons, tray at login, GNOME shortcuts.
# (Prefer the .deb for a system-wide install: see README.md.)
#
#   ./install.sh                 install everything
#   ./install.sh --no-shortcuts  don't add the Super+Alt+… keyboard shortcuts
#   ./install.sh --no-autostart  don't start in the tray at login
set -euo pipefail
cd "$(dirname "$0")"

SHORTCUTS=1
AUTOSTART=1
for a in "$@"; do
  case "$a" in
    --no-shortcuts) SHORTCUTS=0 ;;
    --no-autostart) AUTOSTART=0 ;;
    *) echo "unknown option $a"; exit 1 ;;
  esac
done

BIN="target/release/dinoreads"
[[ -x "$BIN" ]] || ./build.sh

DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
CONF="${XDG_CONFIG_HOME:-$HOME/.config}"

# --- remove an older install under the previous name ("Side Reader"); your data is moved over
if [[ -x "$HOME/.local/bin/side-reader" ]]; then
  echo "Replacing the old 'Side Reader' install (your highlights and settings are kept)…"
  "$HOME/.local/bin/side-reader" --quit 2>/dev/null || true
  rm -f "$HOME/.local/bin/side-reader" \
        "$DATA/applications/io.github.sidereader.SideReader.desktop" \
        "$CONF/autostart/side-reader.desktop"
  find "$DATA/icons/hicolor" -name side-reader.png -delete 2>/dev/null || true
fi

if [[ -x /usr/bin/dinoreads ]]; then
  echo "Note: DinoReads is also installed system-wide (.deb). This user install takes precedence."
fi

# stop a running copy so the binary can be replaced
"$HOME/.local/bin/dinoreads" --quit 2>/dev/null || true
sleep 0.5

mkdir -p "$HOME/.local/bin" "$DATA/applications"
install -m 755 "$BIN" "$HOME/.local/bin/dinoreads"
for dir in data/icons/hicolor/*/apps; do
  size="$(basename "$(dirname "$dir")")"
  install -D -m 644 "$dir/dinoreads.png" "$DATA/icons/hicolor/$size/apps/dinoreads.png"
done
sed "s|^Exec=dinoreads|Exec=$HOME/.local/bin/dinoreads|" data/io.github.dinoreads.DinoReads.desktop \
  > "$DATA/applications/io.github.dinoreads.DinoReads.desktop"
command -v update-desktop-database >/dev/null && update-desktop-database -q "$DATA/applications" || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "$DATA/icons/hicolor" 2>/dev/null || true

echo "Installed ~/.local/bin/dinoreads"

if [[ $SHORTCUTS == 1 ]]; then
  "$HOME/.local/bin/dinoreads" --setup-shortcuts || echo "(Shortcuts not added: set them in your desktop's keyboard settings.)"
fi
if [[ $AUTOSTART == 1 ]]; then
  "$HOME/.local/bin/dinoreads" --autostart=on && echo "Starts in the tray at login."
fi

missing=()
command -v tesseract >/dev/null || missing+=(tesseract-ocr)
command -v pdftotext >/dev/null || missing+=(poppler-utils)
command -v spd-say   >/dev/null || missing+=(speech-dispatcher)
if (( ${#missing[@]} )); then
  echo
  echo "Optional, for OCR / PDFs / speech:  sudo apt install ${missing[*]}"
fi
echo
echo "OCR languages: Preferences → OCR → Add an OCR language, or e.g.  sudo apt install tesseract-ocr-fra tesseract-ocr-deu"
case ":$PATH:" in *":$HOME/.local/bin:"*) ;; *) echo "Note: add ~/.local/bin to your PATH to run 'dinoreads' from a terminal." ;; esac

# start it now (in the tray)
nohup "$HOME/.local/bin/dinoreads" --background >/dev/null 2>&1 &
echo
echo "🦖 DinoReads is running. Select text anywhere and press Super+Alt+T, or Super+Alt+P for split screen."
