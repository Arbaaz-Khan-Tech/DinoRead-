//! Persistent settings (~/.config/dinoreads/settings.json) and app paths.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub target_lang: String,
    pub source_lang: String,
    /// auto | google | mymemory | libre
    pub engine: String,
    pub libre_url: String,
    pub libre_key: String,
    pub font_size: u32,
    pub show_original: bool,
    pub hover_mode: bool,
    /// Pop up a translation whenever text is selected anywhere.
    pub watch_selection: bool,
    /// Auto-hide for popups that appear in watch mode (0 = never).
    pub popup_seconds: u32,
    pub clipboard_fallback: bool,
    pub max_watch_chars: usize,
    /// system | light | dark
    pub theme: String,
    /// Tesseract languages, e.g. "eng+fra". Empty = automatic.
    pub ocr_langs: String,
    /// On Wayland, run through XWayland so selection reading and popup placement work.
    pub prefer_x11: bool,
    pub keep_in_tray: bool,
    pub disk_cache: bool,
    pub recent: Vec<String>,
    /// Split screen: last chosen monitor (connector name), layout (right|left|other) and options.
    pub split_monitor: String,
    pub split_layout: String,
    pub split_move_window: bool,
    pub split_hide_original: bool,
    /// The user dismissed the "set up shortcuts" banner.
    pub setup_dismissed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            target_lang: "en".into(),
            source_lang: "auto".into(),
            engine: "auto".into(),
            libre_url: String::new(),
            libre_key: String::new(),
            font_size: 15,
            show_original: true,
            hover_mode: true,
            watch_selection: false,
            popup_seconds: 12,
            clipboard_fallback: true,
            max_watch_chars: 3000,
            theme: "system".into(),
            ocr_langs: String::new(),
            prefer_x11: true,
            keep_in_tray: true,
            disk_cache: true,
            recent: Vec::new(),
            split_monitor: String::new(),
            split_layout: "right".into(),
            split_move_window: true,
            split_hide_original: true,
            setup_dismissed: false,
        }
    }
}

pub fn config_dir() -> PathBuf {
    gtk::glib::user_config_dir().join("dinoreads")
}
pub fn data_dir() -> PathBuf {
    gtk::glib::user_data_dir().join("dinoreads")
}
pub fn cache_dir() -> PathBuf {
    gtk::glib::user_cache_dir().join("dinoreads")
}

/// DinoReads used to be called "Side Reader": move its settings, highlights, vocabulary
/// and cache over on first start.
pub fn migrate_legacy() {
    let pairs = [
        (config_dir(), gtk::glib::user_config_dir().join("side-reader")),
        (data_dir(), gtk::glib::user_data_dir().join("side-reader")),
        (cache_dir(), gtk::glib::user_cache_dir().join("side-reader")),
    ];
    for (new, old) in pairs {
        if !new.exists() && old.is_dir() {
            match std::fs::rename(&old, &new) {
                Ok(()) => eprintln!("dinoreads: moved {} to {}", old.display(), new.display()),
                Err(e) => eprintln!("dinoreads: could not move {}: {e}", old.display()),
            }
        }
    }
}

fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

/// Write a file atomically (temp file + rename) so a crash never leaves it half-written.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Read a JSON file; a corrupt file is moved aside instead of crashing the app.
pub fn read_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("dinoreads: {} is corrupt ({e}); starting fresh", path.display());
                let _ = std::fs::rename(path, path.with_extension("corrupt.json"));
                T::default()
            }
        },
        Err(_) => T::default(),
    }
}

fn cell() -> &'static Mutex<Settings> {
    static S: OnceLock<Mutex<Settings>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(read_json(&settings_path())))
}

pub fn get() -> Settings {
    cell().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn update(f: impl FnOnce(&mut Settings)) {
    let snapshot = {
        let mut g = cell().lock().unwrap_or_else(|e| e.into_inner());
        f(&mut g);
        g.clone()
    };
    match serde_json::to_vec_pretty(&snapshot) {
        Ok(bytes) => {
            if let Err(e) = write_atomic(&settings_path(), &bytes) {
                eprintln!("dinoreads: cannot save settings: {e}");
            }
        }
        Err(e) => eprintln!("dinoreads: cannot encode settings: {e}"),
    }
}

pub fn push_recent(path: &str) {
    update(|s| {
        s.recent.retain(|p| p != path);
        s.recent.insert(0, path.to_string());
        s.recent.truncate(12);
    });
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn which(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|p| p.join(cmd).is_file()))
        .unwrap_or(false)
}

pub fn is_wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE").map(|v| v == "wayland").unwrap_or(false)
}
