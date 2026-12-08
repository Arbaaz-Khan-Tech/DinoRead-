#!/usr/bin/env bash
# Build a .deb of DinoReads:  ./packaging/build-deb.sh   ->  target/dinoreads_<version>_<arch>.deb
# Install it with:            sudo apt install ./target/dinoreads_<version>_<arch>.deb
#
# The package only depends on libgtk-4-1 (>= 4.6) and glibc (>= 2.34), so the same file
# installs on Ubuntu 22.04+, Debian 12+, Linux Mint 21+, Pop!_OS 22.04+ ...
set -euo pipefail
cd "$(dirname "$0")/.."

NAME=dinoreads
VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
ARCH="$(dpkg --print-architecture)"
MAINTAINER="${DEB_MAINTAINER:-DinoReads Maintainers <dinoreads@example.org>}"

./build.sh

ROOT="target/deb/${NAME}_${VERSION}_${ARCH}"
rm -rf "$ROOT"
mkdir -p "$ROOT/DEBIAN" "$ROOT/usr/bin" "$ROOT/usr/share/applications" "$ROOT/usr/share/doc/$NAME"

install -m 755 "target/release/$NAME" "$ROOT/usr/bin/$NAME"
install -m 644 data/io.github.dinoreads.DinoReads.desktop "$ROOT/usr/share/applications/"
for dir in data/icons/hicolor/*/apps; do
  size="$(basename "$(dirname "$dir")")"
  install -D -m 644 "$dir/$NAME.png" "$ROOT/usr/share/icons/hicolor/$size/apps/$NAME.png"
done

# docs
install -m 644 README.md "$ROOT/usr/share/doc/$NAME/README.md"
cat > "$ROOT/usr/share/doc/$NAME/copyright" <<EOF
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: DinoReads
Source: local build

Files: *
Copyright: 2026 DinoReads contributors
License: MIT

Files: usr/share/icons/*
Copyright: 2026 DinoReads contributors; emoji artwork from Noto Color Emoji, Copyright Google LLC
License: OFL-1.1 and Apache-2.0
 The dinosaur and book are rendered from the Noto Color Emoji font
 (SIL Open Font License 1.1); the emoji images are Apache License 2.0.

License: MIT
$(sed 's/^/ /; s/^ $/ ./' LICENSE)
EOF
printf '%s (%s) unstable; urgency=medium\n\n  * Release %s.\n\n -- %s  %s\n' \
  "$NAME" "$VERSION" "$VERSION" "$MAINTAINER" "$(date -R)" | gzip -9n > "$ROOT/usr/share/doc/$NAME/changelog.gz"

SIZE="$(du -sk --exclude=DEBIAN "$ROOT" | cut -f1)"
cat > "$ROOT/DEBIAN/control" <<EOF
Package: $NAME
Version: $VERSION
Section: utils
Priority: optional
Architecture: $ARCH
Installed-Size: $SIZE
Depends: libgtk-4-1 (>= 4.6), libc6 (>= 2.34), libgcc-s1
Recommends: tesseract-ocr, poppler-utils
Suggests: speech-dispatcher, gnome-shell-extension-appindicator, unzip, tesseract-ocr-fra, tesseract-ocr-deu, tesseract-ocr-spa
Maintainer: $MAINTAINER
Description: translate any window side by side (selection, OCR, split screen)
 DinoReads reads text in another language anywhere on your desktop and shows
 the translation next to it:
  - select text in any app and press Super+Alt+T for a popup translation
  - split screen (Super+Alt+P): pick a screen, the translation is docked
    next to it and follows as you scroll
  - OCR any screen area, image, scanned PDF or video subtitles (live)
  - side-by-side reader for PDF, DOCX, ODT, HTML, TXT and SRT files with
    search, highlights, bookmarks, vocabulary (Anki CSV) and export
 Free translation engines, no account or API key. Written in Rust and GTK 4.
EOF

# man page
install -d "$ROOT/usr/share/man/man1"
gzip -9n < packaging/dinoreads.1 > "$ROOT/usr/share/man/man1/dinoreads.1.gz"

# icon cache and the app menu are refreshed by dpkg triggers (hicolor-icon-theme, desktop-file-utils)
find "$ROOT" -type d -exec chmod 755 {} +
find "$ROOT/usr/share" -type f -exec chmod 644 {} +

OUT="target/${NAME}_${VERSION}_${ARCH}.deb"
dpkg-deb --root-owner-group -Zxz --build "$ROOT" "$OUT"
echo
echo "Built $OUT ($(du -h "$OUT" | cut -f1))"
echo "Install:  sudo apt install ./$OUT"
if command -v lintian >/dev/null; then
  echo
  echo "lintian:"
  lintian --tag-display-limit 0 "$OUT" || true
fi
