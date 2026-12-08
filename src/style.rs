//! Application CSS. Colours use alpha so they work with light and dark themes.

use gtk::{gdk, pango};
use std::cell::RefCell;

const CSS: &str = r#"
.sr-row { padding: 6px 10px; border-radius: 8px; border-left: 3px solid transparent; }
.sr-row.sr-current { background-color: alpha(@theme_selected_bg_color, 0.14); border-left-color: @theme_selected_bg_color; }
.sr-row.sr-hover { background-color: alpha(@theme_selected_bg_color, 0.08); }
.sr-row.sr-bookmarked { border-left-color: #f5c211; }
.sr-orig { opacity: 0.78; }
.sr-pair.sr-two .sr-trans { border-left: 1px solid alpha(currentColor, 0.15); padding-left: 12px; }
.sr-pending { opacity: 0.45; font-style: italic; }
.sr-error { color: #e01b24; font-style: italic; }
.sr-toast { padding: 8px 16px; border-radius: 12px; background-color: rgba(32, 32, 36, 0.92); color: #ffffff; font-size: 0.95em; }
.sr-toolbar { padding: 4px 8px; }
.sr-count { min-width: 56px; font-feature-settings: "tnum"; opacity: 0.8; }
.sr-welcome-title { font-size: 26px; font-weight: 700; }
.sr-dim { opacity: 0.65; }
.sr-small { font-size: 0.9em; }
.sr-popup { border-radius: 12px; }
.sr-popup-trans { font-size: 1.15em; }
.sr-popup-orig { opacity: 0.7; font-size: 0.92em; }
.sr-popup-head { padding: 6px 8px 2px 10px; }
.sr-word { font-weight: 700; }
.sr-chip { border-radius: 99px; padding: 1px 8px; background-color: alpha(currentColor, 0.08); font-size: 0.85em; }
.sr-swatch { min-width: 6px; border-radius: 3px; }
.sr-swatch.yellow { background-color: #f6d32d; }
.sr-swatch.green { background-color: #57e389; }
.sr-swatch.blue { background-color: #62a0ea; }
.sr-swatch.pink { background-color: #f66151; }
.sr-swatch.orange { background-color: #ffa348; }
.sr-swatch.bookmark { background-color: #f5c211; }
.sr-lib-row { padding: 8px 10px; }
window.sr-frame, window.sr-frame.background { background: none; background-color: transparent; box-shadow: none; }
.sr-banner { padding: 12px 14px; border-radius: 12px; background-color: alpha(@theme_selected_bg_color, 0.12); border: 1px solid alpha(@theme_selected_bg_color, 0.35); }
.sr-doc-header { padding: 14px 10px 4px 10px; font-weight: 700; opacity: 0.85; }
"#;

thread_local! {
    static FONT: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
    static SYSTEM_DARK: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

pub fn install() {
    let Some(display) = gdk::Display::default() else { return };
    let p = gtk::CssProvider::new();
    p.load_from_data(CSS);
    gtk::style_context_add_provider_for_display(&display, &p, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let f = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(&display, &f, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
    FONT.with(|c| *c.borrow_mut() = Some(f));
    apply_settings();
}

pub fn apply_settings() {
    let s = crate::settings::get();
    FONT.with(|c| {
        if let Some(p) = c.borrow().as_ref() {
            let size = s.font_size.clamp(9, 40);
            p.load_from_data(&format!(".sr-row label {{ font-size: {size}px; }} .sr-popup-trans {{ font-size: {}px; }}", size + 1));
        }
    });
    if let Some(gs) = gtk::Settings::default() {
        let system = SYSTEM_DARK.with(|c| {
            if c.get().is_none() {
                c.set(Some(gs.is_gtk_application_prefer_dark_theme()));
            }
            c.get().unwrap_or(false)
        });
        gs.set_gtk_application_prefer_dark_theme(match s.theme.as_str() {
            "dark" => true,
            "light" => false,
            _ => system,
        });
    }
}

pub const COLORS: &[(&str, &str)] = &[
    ("yellow", "Yellow"),
    ("green", "Green"),
    ("blue", "Blue"),
    ("pink", "Pink"),
    ("orange", "Orange"),
];

fn rgb(color: &str) -> (u16, u16, u16) {
    let (r, g, b): (u8, u8, u8) = match color {
        "green" => (87, 227, 137),
        "blue" => (98, 160, 234),
        "pink" => (246, 97, 81),
        "orange" => (255, 163, 72),
        "match" => (255, 200, 0),
        "current" => (255, 120, 0),
        _ => (246, 211, 45),
    };
    (r as u16 * 257, g as u16 * 257, b as u16 * 257)
}

/// Background highlight spans for a label (byte ranges).
pub fn attrs(spans: &[(usize, usize, &str)]) -> pango::AttrList {
    let list = pango::AttrList::new();
    for &(s, e, color) in spans {
        if e <= s {
            continue;
        }
        let (r, g, b) = rgb(color);
        let mut bg = pango::AttrColor::new_background(r, g, b);
        bg.set_start_index(s as u32);
        bg.set_end_index(e as u32);
        list.insert(bg);
        let alpha = match color {
            "current" => 62000,
            "match" => 36000,
            _ => 30000,
        };
        let mut a = pango::AttrInt::new_background_alpha(alpha);
        a.set_start_index(s as u32);
        a.set_end_index(e as u32);
        list.insert(a);
        if color == "current" {
            let mut w = pango::AttrInt::new_weight(pango::Weight::Bold);
            w.set_start_index(s as u32);
            w.set_end_index(e as u32);
            list.insert(w);
        }
    }
    list
}
