//! Desktop integration: GNOME keyboard shortcuts, autostart, text-to-speech.

use crate::settings::which;
use std::process::{Command, Stdio};

/// (id, name, argument, default key)
pub const SHORTCUTS: &[(&str, &str, &str, &str)] = &[
    ("dinoreads-selection", "DinoReads: translate selected text", "--selection", "<Super><Alt>t"),
    ("dinoreads-ocr", "DinoReads: translate a screen area (OCR)", "--ocr", "<Super><Alt>o"),
    ("dinoreads-cursor", "DinoReads: translate the line under the mouse", "--cursor", "<Super><Alt>w"),
    ("dinoreads-reader", "DinoReads: open the reader", "--reader", "<Super><Alt>r"),
    ("dinoreads-split", "DinoReads: split screen (translate a whole screen)", "--split", "<Super><Alt>p"),
];

const MK: &str = "org.gnome.settings-daemon.plugins.media-keys";
const BASE: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings";

fn gsettings(args: &[&str]) -> Result<String, String> {
    let out = Command::new("gsettings").args(args).output().map_err(|e| format!("gsettings: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn current_list() -> Result<Vec<String>, String> {
    let raw = gsettings(&["get", MK, "custom-keybindings"])?;
    Ok(raw
        .trim_start_matches("@as")
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|s| s.trim().trim_matches('\'').to_string())
        .filter(|s| !s.is_empty())
        .collect())
}

fn set_list(list: &[String]) -> Result<(), String> {
    let v = format!("[{}]", list.iter().map(|p| format!("'{p}'")).collect::<Vec<_>>().join(", "));
    gsettings(&["set", MK, "custom-keybindings", &v]).map(|_| ())
}

fn exe() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(String::from))
        .unwrap_or_else(|| "dinoreads".into())
}

fn quote(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

pub fn gnome_available() -> bool {
    which("gsettings") && gsettings(&["get", MK, "custom-keybindings"]).is_ok()
}

/// Shortcut entries of the old "Side Reader" name: removed when DinoReads sets up its own.
fn remove_legacy(list: &mut Vec<String>) {
    for p in list.iter().filter(|p| p.contains("/side-reader-")) {
        let schema = format!("{MK}.custom-keybinding:{p}");
        for k in ["name", "command", "binding"] {
            let _ = gsettings(&["reset", &schema, k]);
        }
    }
    list.retain(|p| !p.contains("/side-reader-"));
}

/// Add (or refresh) our GNOME custom shortcuts, keeping the user's other shortcuts.
pub fn install_shortcuts() -> Result<String, String> {
    let mut list = current_list()?;
    remove_legacy(&mut list);
    let exe = quote(&exe());
    for (id, name, arg, key) in SHORTCUTS {
        let path = format!("{BASE}/{id}/");
        let schema = format!("{MK}.custom-keybinding:{path}");
        gsettings(&["set", &schema, "name", name])?;
        gsettings(&["set", &schema, "command", &format!("{exe} {arg}")])?;
        gsettings(&["set", &schema, "binding", key])?;
        if !list.contains(&path) {
            list.push(path);
        }
    }
    set_list(&list)?;
    Ok(SHORTCUTS.iter().map(|(_, n, _, k)| format!("{}  →  {}", pretty_key(k), n)).collect::<Vec<_>>().join("\n"))
}

pub fn remove_shortcuts() -> Result<(), String> {
    let mut list = current_list()?;
    remove_legacy(&mut list);
    for (id, ..) in SHORTCUTS {
        let path = format!("{BASE}/{id}/");
        let schema = format!("{MK}.custom-keybinding:{path}");
        for k in ["name", "command", "binding"] {
            let _ = gsettings(&["reset", &schema, k]);
        }
        list.retain(|p| p != &path);
    }
    set_list(&list)
}

pub fn shortcuts_installed() -> bool {
    current_list().map(|l| l.iter().any(|p| p.contains("dinoreads-"))).unwrap_or(false)
}

pub fn pretty_key(k: &str) -> String {
    let mut s = k.replace("<Super>", "Super+").replace("<Alt>", "Alt+").replace("<Control>", "Ctrl+").replace("<Shift>", "Shift+");
    if let Some(last) = s.pop() {
        s.extend(last.to_uppercase());
    }
    s
}

fn autostart_file() -> std::path::PathBuf {
    gtk::glib::user_config_dir().join("autostart").join("dinoreads.desktop")
}

pub fn autostart_enabled() -> bool {
    autostart_file().exists()
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    // the old "Side Reader" autostart entry
    let _ = std::fs::remove_file(gtk::glib::user_config_dir().join("autostart").join("side-reader.desktop"));
    let f = autostart_file();
    if on {
        let body = format!(
            "[Desktop Entry]\nType=Application\nName=DinoReads\nComment=Translate text in any window\nExec={} --background\nIcon=dinoreads\nX-GNOME-Autostart-enabled=true\nNoDisplay=false\n",
            quote(&exe())
        );
        crate::settings::write_atomic(&f, body.as_bytes()).map_err(|e| e.to_string())
    } else {
        match std::fs::remove_file(&f) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

// ---------------------------------------------------------------- speech

pub fn speak(text: &str, lang: &str) {
    stop_speaking();
    let text: String = text.chars().take(5000).collect();
    let lang = crate::langs::speech(lang);
    std::thread::spawn(move || {
        let mut cmd = if which("spd-say") {
            let mut c = Command::new("spd-say");
            c.args(["-w", "-l", &lang, "--", &text]);
            c
        } else {
            let mut c = Command::new(if which("espeak-ng") { "espeak-ng" } else { "espeak" });
            c.args(["-v", &lang, "--", &text]);
            c
        };
        if let Ok(mut child) = cmd.stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            let _ = child.wait();
        }
    });
}

pub fn stop_speaking() {
    if which("spd-say") {
        if let Ok(mut c) = Command::new("spd-say").arg("-S").stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            std::thread::spawn(move || {
                let _ = c.wait();
            });
        }
    }
}
