<p align="center">
  <img src="data/icons/dinoreads.png" width="128" alt="DinoReads logo: a dinosaur reading a book">
</p>

<h1 align="center">🦖 DinoReads</h1>

<p align="center"><b>Read anything on your Linux desktop in your own language, side by side.</b><br>
Select text in any app, OCR any part of the screen, or split the screen with a live translation next to it.<br>
Free translation engines, no account and no API key. Native Rust + GTK 4.</p>

---

## Contents

1. [Install](#1-install)
2. [First start](#2-first-start)
3. [Optional extras](#3-optional-extras-ocr-languages-speech-tray-icon)
4. [How to use it](#4-how-to-use-it)
5. [Build from source](#5-build-from-source)
6. [Troubleshooting](#6-troubleshooting)
7. [Uninstall](#7-uninstall)
8. [Where your data lives / privacy](#8-where-your-data-lives--privacy)

**Requirements:** a Linux desktop with GTK ≥ 4.6 and glibc ≥ 2.34. That covers Ubuntu 22.04+, Debian 12+, Linux Mint 21+, Pop!_OS 22.04+, Fedora 36+ and others. It was developed and tested on **Ubuntu 24.04 (GNOME, X11)**. See [Wayland](#wayland) for what's limited there.

---

## 1. Install

### Option A: the .deb package (recommended on Ubuntu / Debian / Mint)

Build the package once (see [section 5](#5-build-from-source) if you don't have Rust yet):

```bash
./packaging/build-deb.sh
```

Then install it. `apt` also pulls in the recommended OCR and PDF tools:

```bash
sudo apt install ./target/dinoreads_0.1.0_amd64.deb
```

The package contains:

* `/usr/bin/dinoreads`
* the app-menu entry and icons
* the man page (`man dinoreads`)

It depends only on `libgtk-4-1` and glibc, so the same `.deb` works on every release listed above.

### Option B: per-user install, no root needed

```bash
./install.sh
```

This puts `dinoreads` in `~/.local/bin`, adds the menu entry and icon, sets up the keyboard shortcuts, makes DinoReads start in the tray at login, and launches it.

* Skip parts with `--no-shortcuts` or `--no-autostart`.
* If you had the earlier **Side Reader** version installed, `install.sh` replaces it. Your highlights, vocabulary and settings are moved over automatically.

---

## 2. First start

1. Open **DinoReads** from the app menu (search "Dino"), or run `dinoreads` in a terminal.
2. If you installed the **.deb**, the welcome screen shows **"Finish setting up DinoReads"**. Click **Set up** to:
   * add the global keyboard shortcuts, without touching your existing ones
   * start DinoReads in the tray when you log in

   `install.sh` users already have both. You can also do it later in **☰ → Preferences → Desktop integration**, or from a terminal:

   ```bash
   dinoreads --setup-shortcuts
   ```

   ```bash
   dinoreads --autostart=on
   ```

3. Try it: select some foreign text in any app and press **Super+Alt+T**.

| Shortcut | What it does |
|---|---|
| **Super+Alt+T** | Translate the **selected text** (or the clipboard) in a popup next to the mouse |
| **Super+Alt+P** | **Split screen**: pick a screen; its translation is docked next to it and follows live |
| **Super+Alt+O** | Pick a **screen area** and read it with OCR, side by side |
| **Super+Alt+W** | Translate the **line under the mouse** (no selecting needed) |
| **Super+Alt+R** | Open the **reader** |

The *Super* key is the Windows key. On desktops other than GNOME (KDE, XFCE, Cinnamon…), add these commands as custom shortcuts in your keyboard settings: `dinoreads --selection`, `--split`, `--ocr`, `--cursor`, `--reader`.

---

## 3. Optional extras: OCR languages, speech, tray icon

**OCR (reading text from the screen, images, scanned PDFs)** needs Tesseract:

```bash
sudo apt install tesseract-ocr poppler-utils
```

Then **add the languages you read**. You can do this without root in DinoReads under **Preferences → OCR → Add an OCR language**, which downloads a 2–15 MB model. Or install them system-wide:

```bash
sudo apt install tesseract-ocr-fra tesseract-ocr-deu tesseract-ocr-spa tesseract-ocr-jpn
```

The OCR language should be the language of the text you are reading. With "automatic", DinoReads uses every installed language except your target language, plus English.

**Listen** (speaks the original text):

```bash
sudo apt install speech-dispatcher
```

**Tray icon.** GNOME needs the *AppIndicator* extension, which Ubuntu enables by default. On other GNOME distributions:

```bash
sudo apt install gnome-shell-extension-appindicator
```

Then log out and back in. Without a tray icon, the shortcuts and everything else still work.

**Your own translation server (optional).** Run LibreTranslate on your machine or network and enter its URL in **Preferences → Translation**. Nothing then leaves your network.

---

## 4. How to use it

### Split screen (like the browser extension's side panel)

Press **Super+Alt+P**. DinoReads asks:

1. **Which screen to translate.** You get live previews of each screen, e.g. "Laptop screen" and your external monitor.
2. **Where the translation goes:**
   * the **right half** of that screen, with your app moved to the left half
   * the **left half** of that screen
   * **full size on your other screen**: read on the monitor, get the translation on the laptop, or the other way round

Scroll and read as usual. When the screen stops moving, the panel re-reads it and translates whatever is new. With **Hover** on:

* pointing at a paragraph **on the screen** highlights its translation
* pointing at a translation **in the panel** outlines the original on the screen

Click **Stop split screen** when done; the last reading stays in the reader.

### The popup

* **Select text → Super+Alt+T.** You get the translation, with dictionary meanings for single words, *listen*, *copy*, *save to vocabulary* (★) and *open in reader*. **Esc** closes it.
* **Automatic mode** (tray menu → *Auto-translate any selected text*): every selection gets a quiet popup that doesn't steal focus and hides itself.

### Screen areas, images and video subtitles

**Super+Alt+O**, then:

* drag a rectangle,
* click a window, or
* press **Enter** for the whole screen.

The text opens side by side. Turn on **Live** to keep re-reading that area, which is good for subtitles, chats and games.

### The reader

Open files with **Ctrl+O**, by dropping them on the window, or with `dinoreads file.pdf`. It reads PDF (scanned PDFs are OCR'd automatically), DOCX, ODT, HTML, TXT/MD, SRT/VTT and images. Paragraphs are translated as you scroll, so even huge books open instantly.

| Key | Action |
|---|---|
| Ctrl+F, Enter / Shift+Enter | Search the translation (the rest of the document is translated in the background); next / previous match |
| Ctrl+H | Highlight the selected text (right-click for colours) |
| Ctrl+B | Bookmark the paragraph |
| Ctrl+D | Save the selected word to your vocabulary |
| Ctrl+L | Library: highlights with notes, vocabulary (export CSV for Anki), history |
| Ctrl+E | Export a bilingual Markdown file |
| Ctrl+Shift+V | Translate the clipboard |
| Ctrl+ + / − | Text size |
| F5 | Re-translate |

### Command line

```bash
dinoreads -t "Bonjour le monde" --to en
```

```bash
echo "Hallo Welt" | dinoreads -t - --to es
```

```bash
dinoreads --ocr-file screenshot.png --to en
```

See `dinoreads --help` and `man dinoreads` for all options.

---

## 5. Build from source

1. Install Rust (once):

   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

2. Recommended, but not required: the GTK development files.

   ```bash
   sudo apt install libgtk-4-dev pkg-config
   ```

3. Build:

   ```bash
   ./build.sh
   ```

   The result is `target/release/dinoreads`, a single 7 MB binary.

4. Package or install it:

   ```bash
   ./packaging/build-deb.sh
   ```

   or

   ```bash
   ./install.sh
   ```

`build.sh` needs no root even without the `-dev` packages. In that case `build-aux/pkg-config-shim` links against the GTK 4 runtime that every GNOME desktop already has. HTTP/TLS and X11 access are pure Rust (rustls, x11rb).

Run the tests:

```bash
cargo test
```

If the GTK dev files aren't installed, use this instead:

```bash
PKG_CONFIG=$PWD/build-aux/pkg-config-shim cargo test
```

The maintainer name in the `.deb` defaults to a placeholder. Set your own when building:

```bash
DEB_MAINTAINER="Your Name <you@example.org>" ./packaging/build-deb.sh
```

---

## 6. Troubleshooting

| Problem | Fix |
|---|---|
| **Shortcuts do nothing** | Check **Settings → Keyboard → Custom Shortcuts** for the *DinoReads* entries. Run `dinoreads --setup-shortcuts` again. Make sure no other app uses the same keys. |
| **No tray icon** | Install or enable the AppIndicator extension (section 3). Some top-bar extensions break tray icons; *Top Bar Organizer* version 16 is known to. Disable that extension and restart DinoReads with `dinoreads --quit; dinoreads --background &`. |
| **"Nothing selected"** | Select the text with the mouse first, then press the shortcut. If the app doesn't allow selecting, use **Super+Alt+O** (OCR) or **Super+Alt+W**. |
| **OCR finds nothing or garbage** | Add the language of the text (section 3). Very small or stylised fonts read worse; zoom the page in a little. |
| **Translation failed / rate limited** | The free Google endpoint sometimes throttles heavy use. DinoReads retries and falls back to MyMemory automatically. You can also pick an engine or your own LibreTranslate server in Preferences. |
| **Split screen didn't move my window** | Un-maximise the app, or untick *Move the window I was using* and arrange the windows yourself (e.g. Super+← and Super+→). |
| **It crashed** | See `~/.cache/dinoreads/crash.log`. Run `dinoreads` from a terminal to see messages. |

### Wayland

Wayland deliberately stops apps from reading other windows. On Wayland, DinoReads:

* runs through XWayland by default, so the popup and selection reading keep working;
* uses GNOME's own screenshot picker for screen areas.

**Split screen, Live mode and the line under the mouse need an X11 session.** Choose **"Ubuntu on Xorg"** from the gear icon on the login screen.

---

## 7. Uninstall

Remove the .deb in two steps. First remove the keyboard shortcuts and the start-at-login entry; they live in your user account, and this command needs DinoReads still installed:

```bash
dinoreads --remove-shortcuts; dinoreads --autostart=off; dinoreads --quit
```

Then remove the package:

```bash
sudo apt remove dinoreads
```

Remove a per-user install made with `install.sh`:

```bash
./uninstall.sh
```

Add `--purge` to also delete your highlights, vocabulary and settings.

---

## 8. Where your data lives / privacy

| What | Where |
|---|---|
| Settings | `~/.config/dinoreads/settings.json` |
| Highlights, vocabulary, history, extra OCR languages | `~/.local/share/dinoreads/` |
| Translation cache (instant re-opening, works offline), crash log | `~/.cache/dinoreads/` |

* Files are plain JSON, written atomically, so a crash never corrupts them.
* Text you translate is sent to the engine you chose: Google's public endpoint, MyMemory, or your LibreTranslate server.
* OCR runs entirely on your machine.
* There is no account, no telemetry and no analytics.

---

### Project layout

```
src/main.rs        command line + startup        src/split.rs      split screen (screen picker, placement, live)
src/app.rs         single instance, tray, popup  src/reader.rs     side-by-side reader (search, highlights, export)
                   watch mode, OCR flows         src/popup.rs      translation popup
src/translate.rs   engines, batching, cache      src/selector.rs   screen-area picker
src/ocr.rs         tesseract, paragraphs         src/library.rs    highlights / vocabulary / history
src/doc.rs         PDF/DOCX/ODT/HTML/SRT loading src/prefs.rs      preferences
src/x11.rs         capture, pointer, windows     src/system.rs     shortcuts, autostart, speech
packaging/         .deb builder + man page       build-aux/        pkg-config shim (build without -dev packages)
```

License: MIT (see `LICENSE`). The icon is rendered from the Noto Color Emoji font (OFL 1.1 / Apache 2.0).
