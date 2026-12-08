//! Preferences window.

use crate::{app, langs, ocr, settings, style, system, translate, worker};
use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;

thread_local! {
    static PREFS: RefCell<Option<gtk::Window>> = const { RefCell::new(None) };
}

pub fn show() {
    if let Some(w) = PREFS.with(|p| p.borrow().clone()) {
        w.present();
        return;
    }
    let w = build();
    PREFS.with(|p| *p.borrow_mut() = Some(w.clone()));
    w.present();
}

fn heading(text: &str) -> gtk::Label {
    let l = gtk::Label::new(None);
    l.set_markup(&format!("<b>{}</b>", glib::markup_escape_text(text)));
    l.set_xalign(0.0);
    l.set_margin_top(14);
    l
}

fn hint(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    l.set_wrap(true);
    l.set_max_width_chars(60);
    l.add_css_class("sr-dim");
    l.add_css_class("sr-small");
    l
}

fn row(grid: &gtk::Grid, r: &mut i32, label: &str, w: &impl IsA<gtk::Widget>) {
    let l = gtk::Label::new(Some(label));
    l.set_xalign(0.0);
    l.set_hexpand(true);
    grid.attach(&l, 0, *r, 1, 1);
    w.set_halign(gtk::Align::End);
    w.set_valign(gtk::Align::Center);
    grid.attach(w, 1, *r, 1, 1);
    *r += 1;
}

fn full(grid: &gtk::Grid, r: &mut i32, w: &impl IsA<gtk::Widget>) {
    grid.attach(w, 0, *r, 2, 1);
    *r += 1;
}

fn switch(on: bool, f: impl Fn(bool) + 'static) -> gtk::Switch {
    let s = gtk::Switch::new();
    s.set_active(on);
    s.connect_active_notify(move |s| f(s.is_active()));
    s
}

fn changed() {
    style::apply_settings();
    app::settings_changed();
}

fn build() -> gtk::Window {
    let s = settings::get();
    let win = gtk::Window::builder().title("DinoReads — Preferences").default_width(620).default_height(720).build();
    if let Some(app) = app::application() {
        win.set_application(Some(&app));
    }
    win.set_hide_on_close(true);
    win.connect_hide(|_| app::maybe_quit());
    let grid = gtk::Grid::new();
    grid.set_row_spacing(8);
    grid.set_column_spacing(16);
    grid.set_margin_top(10);
    grid.set_margin_bottom(20);
    grid.set_margin_start(20);
    grid.set_margin_end(20);
    let mut r = 0;

    // ---------------- translation
    full(&grid, &mut r, &heading("Translation"));
    let to_names: Vec<&str> = langs::LANGS.iter().map(|l| l.1).collect();
    let to = gtk::DropDown::from_strings(&to_names);
    to.set_selected(langs::index_of(&s.target_lang).unwrap_or(0) as u32);
    to.connect_selected_notify(|d| {
        if let Some(l) = langs::LANGS.get(d.selected() as usize) {
            settings::update(|s| s.target_lang = l.0.into());
            changed();
        }
    });
    row(&grid, &mut r, "Translate to", &to);
    let mut from_names: Vec<&str> = vec!["Detect language"];
    from_names.extend(to_names.iter());
    let from = gtk::DropDown::from_strings(&from_names);
    from.set_selected(if s.source_lang == "auto" { 0 } else { langs::index_of(&s.source_lang).map(|i| i + 1).unwrap_or(0) } as u32);
    from.connect_selected_notify(|d| {
        let code = match d.selected() {
            0 => "auto".to_string(),
            i => langs::LANGS.get(i as usize - 1).map(|l| l.0.to_string()).unwrap_or_else(|| "auto".into()),
        };
        settings::update(|s| s.source_lang = code);
        changed();
    });
    row(&grid, &mut r, "Translate from", &from);

    let engines = [("auto", "Automatic (Google, then MyMemory)"), ("google", "Google (free web endpoint)"), ("mymemory", "MyMemory"), ("libre", "LibreTranslate (your server)")];
    let engine = gtk::DropDown::from_strings(&engines.iter().map(|e| e.1).collect::<Vec<_>>());
    engine.set_selected(engines.iter().position(|e| e.0 == s.engine).unwrap_or(0) as u32);
    engine.connect_selected_notify(move |d| {
        if let Some(e) = engines.get(d.selected() as usize) {
            settings::update(|s| s.engine = e.0.into());
            changed();
        }
    });
    row(&grid, &mut r, "Engine", &engine);
    let libre = gtk::Entry::new();
    libre.set_placeholder_text(Some("https://libretranslate.example.org"));
    libre.set_text(&s.libre_url);
    libre.set_width_chars(30);
    libre.connect_changed(|e| settings::update(|s| s.libre_url = e.text().trim().to_string()));
    row(&grid, &mut r, "LibreTranslate URL (optional)", &libre);
    let key = gtk::PasswordEntry::new();
    key.set_show_peek_icon(true);
    key.set_text(&s.libre_key);
    key.set_width_chars(30);
    key.connect_changed(|e| settings::update(|s| s.libre_key = e.text().trim().to_string()));
    row(&grid, &mut r, "LibreTranslate API key (optional)", &key);
    full(&grid, &mut r, &hint("No account or key is needed. Text you translate is sent to the selected service. A self-hosted LibreTranslate keeps everything on your own machine."));

    // ---------------- appearance
    full(&grid, &mut r, &heading("Appearance"));
    let themes = [("system", "Follow system"), ("light", "Light"), ("dark", "Dark")];
    let theme = gtk::DropDown::from_strings(&themes.iter().map(|t| t.1).collect::<Vec<_>>());
    theme.set_selected(themes.iter().position(|t| t.0 == s.theme).unwrap_or(0) as u32);
    theme.connect_selected_notify(move |d| {
        if let Some(t) = themes.get(d.selected() as usize) {
            settings::update(|s| s.theme = t.0.into());
            changed();
        }
    });
    row(&grid, &mut r, "Theme", &theme);
    let size = gtk::SpinButton::with_range(9.0, 40.0, 1.0);
    size.set_value(s.font_size as f64);
    size.connect_value_changed(|b| {
        settings::update(|s| s.font_size = b.value_as_int() as u32);
        changed();
    });
    row(&grid, &mut r, "Reader text size", &size);

    // ---------------- popup
    full(&grid, &mut r, &heading("Popup"));
    row(&grid, &mut r, "Translate selected text automatically (in any app)", &switch(s.watch_selection, |on| app::set_watch(on)));
    full(&grid, &mut r, &hint("When on, selecting text anywhere shows a small translation next to the mouse, without taking focus. Also in the tray menu."));
    let secs = gtk::SpinButton::with_range(0.0, 120.0, 1.0);
    secs.set_value(s.popup_seconds as f64);
    secs.connect_value_changed(|b| settings::update(|s| s.popup_seconds = b.value_as_int() as u32));
    row(&grid, &mut r, "Hide the automatic popup after (seconds, 0 = never)", &secs);
    row(&grid, &mut r, "Use the clipboard when nothing is selected", &switch(s.clipboard_fallback, |on| settings::update(|s| s.clipboard_fallback = on)));

    // ---------------- OCR
    full(&grid, &mut r, &heading("Reading text from the screen (OCR)"));
    if !ocr::available() {
        full(&grid, &mut r, &hint("Tesseract is not installed. Install it with:  sudo apt install tesseract-ocr"));
    }
    let installed = gtk::Label::new(None);
    installed.set_xalign(0.0);
    installed.set_wrap(true);
    installed.add_css_class("sr-small");
    let refresh_installed = {
        let installed = installed.clone();
        move || {
            let l = ocr::installed_langs();
            installed.set_text(&format!("Installed: {}", if l.is_empty() { "none".to_string() } else { l.join(", ") }));
        }
    };
    refresh_installed();
    full(&grid, &mut r, &installed);
    let ocr_langs = gtk::Entry::new();
    ocr_langs.set_placeholder_text(Some("automatic"));
    ocr_langs.set_text(&s.ocr_langs);
    ocr_langs.set_width_chars(20);
    ocr_langs.connect_changed(|e| settings::update(|s| s.ocr_langs = e.text().trim().to_string()));
    row(&grid, &mut r, "OCR languages (e.g. fra+eng)", &ocr_langs);
    let dl_list: Vec<(&str, &str)> = langs::tesseract_langs();
    let dl_names: Vec<String> = dl_list.iter().map(|(c, n)| format!("{n} ({c})")).collect();
    let dl_refs: Vec<&str> = dl_names.iter().map(String::as_str).collect();
    let dl = gtk::DropDown::from_strings(&dl_refs);
    dl.set_enable_search(true);
    let dl_btn = gtk::Button::with_label("Download");
    let dl_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    dl_box.append(&dl);
    dl_box.append(&dl_btn);
    row(&grid, &mut r, "Add an OCR language", &dl_box);
    let dl_status = hint("Downloads a small model (2–15 MB) from github.com/tesseract-ocr into ~/.local/share/dinoreads/tessdata. No root needed.");
    full(&grid, &mut r, &dl_status);
    {
        let dl = dl.clone();
        let dl_status = dl_status.clone();
        dl_btn.connect_clicked(move |b| {
            let Some((code, name)) = dl_list.get(dl.selected() as usize).copied() else { return };
            b.set_sensitive(false);
            dl_status.set_text(&format!("Downloading {name}…"));
            let b = b.clone();
            let dl_status = dl_status.clone();
            let refresh = refresh_installed.clone();
            worker::run(
                move || ocr::download(code),
                move |res| {
                    b.set_sensitive(true);
                    match res {
                        Ok(()) => dl_status.set_text(&format!("{name} is ready for OCR.")),
                        Err(e) => dl_status.set_text(&format!("{name}: {e}")),
                    }
                    refresh();
                },
            );
        });
    }

    // ---------------- desktop
    full(&grid, &mut r, &heading("Desktop integration"));
    let sc_status = hint("");
    let sc_text = {
        let mut t = String::new();
        for (_, n, _, k) in system::SHORTCUTS {
            t.push_str(&format!("{}  —  {}\n", system::pretty_key(k), n.trim_start_matches("DinoReads: ")));
        }
        t
    };
    sc_status.set_text(&format!(
        "{}{}",
        sc_text,
        if system::shortcuts_installed() { "These shortcuts are set up." } else { "Not set up yet." }
    ));
    let sc_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let add = gtk::Button::with_label("Add keyboard shortcuts");
    let remove = gtk::Button::with_label("Remove");
    sc_box.append(&add);
    sc_box.append(&remove);
    if !system::gnome_available() {
        add.set_sensitive(false);
        remove.set_sensitive(false);
        sc_status.set_text(&format!("{sc_text}GNOME settings were not found: add these commands as custom shortcuts in your desktop's keyboard settings:\n  dinoreads --selection | --ocr | --cursor | --reader"));
    }
    row(&grid, &mut r, "Global shortcuts (GNOME)", &sc_box);
    full(&grid, &mut r, &sc_status);
    {
        let st = sc_status.clone();
        let txt = sc_text.clone();
        add.connect_clicked(move |_| match system::install_shortcuts() {
            Ok(_) => st.set_text(&format!("{txt}Done. They work in every app now.")),
            Err(e) => st.set_text(&format!("Could not set shortcuts: {e}")),
        });
        let st = sc_status.clone();
        remove.connect_clicked(move |_| match system::remove_shortcuts() {
            Ok(_) => st.set_text(&format!("{sc_text}Removed.")),
            Err(e) => st.set_text(&format!("Could not remove shortcuts: {e}")),
        });
    }
    row(&grid, &mut r, "Start at login (in the tray)", &switch(system::autostart_enabled(), |on| {
        if let Err(e) = system::set_autostart(on) {
            eprintln!("dinoreads: autostart: {e}");
        }
    }));
    row(&grid, &mut r, "Keep running in the tray when windows close", &switch(s.keep_in_tray, |on| {
        settings::update(|s| s.keep_in_tray = on);
        app::tray_setting_changed();
    }));
    if settings::is_wayland_session() {
        row(&grid, &mut r, "Use XWayland (needed for the selection popup; restart)", &switch(s.prefer_x11, |on| settings::update(|s| s.prefer_x11 = on)));
    }

    // ---------------- data
    full(&grid, &mut r, &heading("Data"));
    let cache_label = hint("");
    let set_cache_label = {
        let l = cache_label.clone();
        move || l.set_text(&format!("{} cached translations (makes re-opening documents instant and works offline).", translate::cache_len()))
    };
    set_cache_label();
    row(&grid, &mut r, "Remember translations on disk", &switch(s.disk_cache, |on| settings::update(|s| s.disk_cache = on)));
    let clear = gtk::Button::with_label("Clear translation cache");
    {
        let f = set_cache_label.clone();
        clear.connect_clicked(move |_| {
            translate::clear_cache();
            f();
        });
    }
    row(&grid, &mut r, "Cache", &clear);
    full(&grid, &mut r, &cache_label);
    full(&grid, &mut r, &hint(&format!(
        "Highlights, vocabulary and history: {}\nSettings: {}",
        settings::data_dir().display(),
        settings::config_dir().display()
    )));

    let sc = gtk::ScrolledWindow::new();
    sc.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    sc.set_child(Some(&grid));
    win.set_child(Some(&sc));
    win
}
