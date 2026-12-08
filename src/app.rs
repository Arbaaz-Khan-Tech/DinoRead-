//! Application hub: single instance, command handling (shortcuts call `dinoreads --selection`
//! etc., which is forwarded to the running instance over D-Bus), tray, watch mode.

use crate::capture::Image;
use crate::doc::{self, Source};
use crate::{capture, library, ocr, popup, prefs, reader, selector, settings, split, store, style, translate, tray, worker, x11};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::time::Duration;

pub const APP_ID: &str = "io.github.dinoreads.DinoReads";

#[derive(Clone, Debug)]
pub enum Cmd {
    Selection,
    Ocr,
    Cursor,
    Split,
    Clipboard,
    Reader,
    Library,
    Prefs,
    Watch(bool),
    Quit,
}

#[derive(Default)]
struct Watch {
    timer: Option<glib::SourceId>,
    last: String,
    busy: bool,
}

thread_local! {
    static APP: RefCell<Option<gtk::Application>> = const { RefCell::new(None) };
    static HOLD: RefCell<Option<gio::ApplicationHoldGuard>> = const { RefCell::new(None) };
    static TRAY: RefCell<Option<ksni::blocking::Handle<tray::SrTray>>> = const { RefCell::new(None) };
    static TX: RefCell<Option<async_channel::Sender<Cmd>>> = const { RefCell::new(None) };
    static WATCH: RefCell<Watch> = RefCell::new(Watch::default());
    static BACKGROUND: Cell<bool> = const { Cell::new(false) };
}

static ICON_128: &[u8] = include_bytes!("../data/icons/hicolor/128x128/apps/dinoreads.png");
static ICON_48: &[u8] = include_bytes!("../data/icons/hicolor/48x48/apps/dinoreads.png");

pub fn application() -> Option<gtk::Application> {
    APP.with(|a| a.borrow().clone())
}

pub fn run(args: &[String]) -> glib::ExitCode {
    let mut flags = gio::ApplicationFlags::HANDLES_COMMAND_LINE;
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() && std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        flags |= gio::ApplicationFlags::NON_UNIQUE;
    }
    let app = gtk::Application::builder().application_id(APP_ID).flags(flags).build();
    app.connect_startup(startup);
    app.connect_command_line(|_, cl| {
        let args: Vec<String> = cl.arguments().into_iter().map(|a| a.to_string_lossy().into_owned()).collect();
        let cwd = cl.cwd().unwrap_or_else(|| PathBuf::from("."));
        handle_args(args.get(1..).unwrap_or(&[]), &cwd);
        glib::ExitCode::SUCCESS
    });
    app.connect_shutdown(|_| translate::save_cache());
    app.run_with_args(args)
}

fn startup(app: &gtk::Application) {
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));
    // Commands like --selection show their window asynchronously (after reading the selection,
    // after OCR...). Keep the app alive meanwhile; afterwards only windows/tray/watch keep it.
    let startup_hold = app.hold();
    glib::timeout_add_local_once(Duration::from_secs(8), move || {
        drop(startup_hold);
        maybe_quit();
    });
    install_icon();
    style::install();
    gtk::Window::set_default_icon_name("dinoreads");
    worker::spawn(ocr::prepare_tessdata);

    let add = |name: &str, f: fn()| {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(move |_, _| f());
        app.add_action(&a);
    };
    add("ocr", ocr_region);
    add("split", split::choose);
    add("cursor", cursor_translate);
    add("selection", translate_selection);
    add("library", library::show);
    add("prefs", prefs::show);
    add("quit", quit);
    let watch = gio::SimpleAction::new_stateful("watch", None, &settings::get().watch_selection.to_variant());
    watch.connect_activate(|a, _| {
        let on = a.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
        set_watch(!on);
    });
    app.add_action(&watch);

    store::on_change(|| {
        if let Some(r) = reader::existing() {
            r.reload_highlights();
        }
        library::changed();
    });

    glib::timeout_add_seconds_local(45, || {
        worker::spawn(translate::save_cache);
        glib::ControlFlow::Continue
    });

    let (tx, rx) = async_channel::unbounded::<Cmd>();
    TX.with(|t| *t.borrow_mut() = Some(tx));
    glib::spawn_future_local(async move {
        while let Ok(c) = rx.recv().await {
            dispatch(c);
        }
    });

    let s = settings::get();
    if s.keep_in_tray {
        start_tray();
    }
    if s.watch_selection {
        start_watch();
    }
    update_hold();
}

fn install_icon() {
    let base = settings::data_dir().join("icons");
    for (size, bytes) in [(128, ICON_128), (48, ICON_48)] {
        let p = base.join(format!("hicolor/{size}x{size}/apps/dinoreads.png"));
        if std::fs::metadata(&p).map(|m| m.len() != bytes.len() as u64).unwrap_or(true) {
            let _ = settings::write_atomic(&p, bytes);
        }
    }
    if let Some(d) = gdk::Display::default() {
        gtk::IconTheme::for_display(&d).add_search_path(&base);
    }
}

pub fn dispatch(c: Cmd) {
    match c {
        Cmd::Selection => translate_selection(),
        Cmd::Ocr => ocr_region(),
        Cmd::Cursor => cursor_translate(),
        Cmd::Split => split::choose(),
        Cmd::Clipboard => reader::get().paste_clipboard(),
        Cmd::Reader => reader::get().present(),
        Cmd::Library => library::show(),
        Cmd::Prefs => prefs::show(),
        Cmd::Watch(on) => set_watch(on),
        Cmd::Quit => quit(),
    }
}

fn handle_args(args: &[String], cwd: &std::path::Path) {
    let mut acted = false;
    for a in args {
        acted = true;
        match a.as_str() {
            "-s" | "--selection" => translate_selection(),
            "-o" | "--ocr" => ocr_region(),
            "-w" | "--cursor" => cursor_translate(),
            "--split" => split::choose(),
            "--split-stop" => {
                if let Some(r) = reader::existing() {
                    r.stop_split();
                }
            }
            "-c" | "--clipboard" => reader::get().paste_clipboard(),
            "-r" | "--reader" => reader::get().present(),
            "-l" | "--library" => library::show(),
            "-p" | "--prefs" | "--preferences" => prefs::show(),
            "--watch" | "--watch=toggle" => set_watch(!settings::get().watch_selection),
            "--watch=on" => set_watch(true),
            "--watch=off" => set_watch(false),
            "-b" | "--background" => {
                BACKGROUND.with(|b| b.set(true));
                update_hold();
            }
            "-q" | "--quit" => {
                quit();
                return;
            }
            s if s.starts_with('-') => eprintln!("dinoreads: unknown option {s} (see --help)"),
            path => {
                let p = PathBuf::from(path);
                let p = if p.is_relative() { cwd.join(p) } else { p };
                reader::get().open_file(p);
            }
        }
    }
    if !acted {
        reader::get().present();
    }
}

// ---------------------------------------------------------------- lifecycle

/// Should the app stay alive with no visible window?
pub fn resident() -> bool {
    TRAY.with(|t| t.borrow().is_some())
        || WATCH.with(|w| w.borrow().timer.is_some())
        || BACKGROUND.with(|b| b.get())
}

fn update_hold() {
    let want = resident();
    HOLD.with(|h| {
        let mut h = h.borrow_mut();
        if want && h.is_none() {
            *h = application().map(|a| a.hold());
        } else if !want && h.is_some() {
            *h = None;
        }
    });
}

/// Quit when nothing is visible and nothing keeps us resident.
pub fn maybe_quit() {
    glib::timeout_add_local_once(Duration::from_millis(300), || {
        if resident() {
            return;
        }
        if let Some(app) = application() {
            if app.windows().iter().all(|w| !w.is_visible()) {
                app.quit();
            }
        }
    });
}

pub fn quit() {
    translate::save_cache();
    if let Some(h) = TRAY.with(|t| t.borrow_mut().take()) {
        h.shutdown();
    }
    if let Some(app) = application() {
        app.quit();
    }
}

/// Is any visible DinoReads window over this screen rectangle?
pub fn own_window_overlaps(r: (i32, i32, i32, i32)) -> bool {
    let Some(app) = application() else { return false };
    app.windows().iter().filter(|w| w.is_visible()).any(|w| {
        let Some(xs) = w.surface().and_then(|s| s.downcast::<gdk4_x11::X11Surface>().ok()) else { return false };
        let Some(g) = x11::geometry(xs.xid() as u32) else { return false };
        g.0 < r.0 + r.2 && r.0 < g.0 + g.2 && g.1 < r.1 + r.3 && r.1 < g.1 + g.3
    })
}

pub fn settings_changed() {
    style::apply_settings();
    if let Some(r) = reader::existing() {
        r.apply_settings();
    }
}

// ---------------------------------------------------------------- tray

fn start_tray() {
    if TRAY.with(|t| t.borrow().is_some()) {
        return;
    }
    let Some(tx) = TX.with(|t| t.borrow().clone()) else { return };
    let icons: Vec<ksni::Icon> = [ICON_48, ICON_128].iter().filter_map(|b| tray::icon_from_png(b)).collect();
    let watch = settings::get().watch_selection;
    // D-Bus registration happens off the UI thread so a slow bus never freezes startup.
    worker::run(
        move || tray::start(tx, watch, icons),
        |res| match res {
            Ok(h) => {
                if settings::get().keep_in_tray {
                    TRAY.with(|t| *t.borrow_mut() = Some(h));
                } else {
                    h.shutdown();
                }
                update_hold();
            }
            Err(e) => eprintln!("dinoreads: no tray icon ({e}). Shortcuts and the reader still work."),
        },
    );
}

pub fn tray_setting_changed() {
    if settings::get().keep_in_tray {
        start_tray();
    } else if let Some(h) = TRAY.with(|t| t.borrow_mut().take()) {
        h.shutdown();
    }
    update_hold();
}

// ---------------------------------------------------------------- selection / watch

async fn read_selection() -> String {
    let Some(display) = gdk::Display::default() else { return String::new() };
    display
        .primary_clipboard()
        .read_text_future()
        .await
        .ok()
        .flatten()
        .map(|g| g.to_string())
        .unwrap_or_default()
}

pub fn translate_selection() {
    glib::spawn_future_local(async move {
        let mut text = read_selection().await;
        if text.trim().is_empty() && settings::get().clipboard_fallback {
            if let Some(d) = gdk::Display::default() {
                text = d.clipboard().read_text_future().await.ok().flatten().map(|g| g.to_string()).unwrap_or_default();
            }
        }
        if text.trim().is_empty() {
            popup::get().message("Nothing selected", "Select text in any window, then press Super+Alt+T.\nOr copy it (Ctrl+C) first.");
        } else {
            popup::get().show(&text, popup::Mode::Focus, None);
        }
    });
}

pub fn set_watch(on: bool) {
    if settings::get().watch_selection != on {
        settings::update(|s| s.watch_selection = on);
    }
    if on {
        start_watch();
    } else {
        WATCH.with(|w| {
            if let Some(t) = w.borrow_mut().timer.take() {
                t.remove();
            }
        });
    }
    if let Some(a) = application().and_then(|a| a.lookup_action("watch")).and_then(|a| a.downcast::<gio::SimpleAction>().ok()) {
        a.set_state(&on.to_variant());
    }
    TRAY.with(|t| {
        if let Some(h) = t.borrow().as_ref() {
            h.update(|t| t.watch = on);
        }
    });
    update_hold();
}

fn start_watch() {
    if WATCH.with(|w| w.borrow().timer.is_some()) {
        return;
    }
    // Remember what is selected now so we don't pop up for an old selection.
    WATCH.with(|w| w.borrow_mut().busy = true);
    glib::spawn_future_local(async move {
        let t = read_selection().await;
        WATCH.with(|w| {
            let mut w = w.borrow_mut();
            w.last = t.trim().to_string();
            w.busy = false;
        });
    });
    let id = glib::timeout_add_local(Duration::from_millis(450), || {
        watch_tick();
        glib::ControlFlow::Continue
    });
    WATCH.with(|w| w.borrow_mut().timer = Some(id));
}

fn watch_tick() {
    if WATCH.with(|w| w.borrow().busy) {
        return;
    }
    // wait until the user releases the mouse: the selection is still growing
    if x11::available() && x11::button1_down() {
        return;
    }
    let Some(display) = gdk::Display::default() else { return };
    let primary = display.primary_clipboard();
    if primary.is_local() {
        return; // selected inside DinoReads itself
    }
    WATCH.with(|w| w.borrow_mut().busy = true);
    glib::spawn_future_local(async move {
        let text = primary.read_text_future().await.ok().flatten().map(|g| g.to_string()).unwrap_or_default();
        let text = text.trim().to_string();
        let fresh = WATCH.with(|w| {
            let mut w = w.borrow_mut();
            w.busy = false;
            if text == w.last {
                false
            } else {
                w.last = text.clone();
                true
            }
        });
        if !fresh || text.is_empty() {
            return;
        }
        let max = settings::get().max_watch_chars;
        if text.chars().count() > max || !text.chars().any(|c| c.is_alphabetic()) {
            return;
        }
        popup::get().show(&text, popup::Mode::Passive, None);
    });
}

// ---------------------------------------------------------------- OCR

fn ocr_missing() -> bool {
    if ocr::available() {
        return false;
    }
    popup::get().message(
        "OCR needs Tesseract",
        "Install it once with:\n\n    sudo apt install tesseract-ocr\n\nThen add languages in Preferences → OCR (or: sudo apt install tesseract-ocr-fra …).",
    );
    true
}

fn screen_title() -> String {
    let t = glib::DateTime::now_local().ok().and_then(|d| d.format("%H:%M").ok()).map(|s| s.to_string()).unwrap_or_default();
    format!("Screen text {t}")
}

pub fn ocr_region() {
    if ocr_missing() {
        return;
    }
    if x11::full_access() {
        selector::select(|res| {
            if let Some((img, rect)) = res {
                ocr_to_reader(img, Source::Region(rect));
            }
        });
    } else {
        capture::portal_screenshot(true, |path| {
            let Some(path) = path else { return };
            match Image::from_file(&path) {
                Some(img) => ocr_to_reader(img, Source::Image),
                None => reader::get().error("Could not read the screenshot."),
            }
        });
    }
}

fn ocr_to_reader(img: Image, source: Source) {
    let r = reader::get();
    r.ocr_started();
    let langs = ocr::choose_langs();
    worker::run(
        move || ocr::run(&img, &langs).map(|w| ocr::paragraphs(&w)),
        move |res| match res {
            Ok(p) if !p.is_empty() => {
                let origin = match &source {
                    Source::Region(rect) => Some((rect.0, rect.1)),
                    _ => None,
                };
                r.load_doc(doc::from_ocr(&screen_title(), p, source, origin), true)
            }
            Ok(_) => r.error(&format!(
                "No text found in that area.\nOCR languages in use: {}. Add the document's language in Preferences → OCR.",
                ocr::choose_langs()
            )),
            Err(e) => r.error(&e),
        },
    );
}

/// OCR a strip around the mouse and translate the line under it.
pub fn cursor_translate() {
    if ocr_missing() {
        return;
    }
    if !x11::full_access() {
        // Wayland: we can't see the pointer over other apps; let the user pick the area.
        capture::portal_screenshot(true, |path| {
            let Some(img) = path.and_then(|p| Image::from_file(&p)) else { return };
            let langs = ocr::choose_langs();
            worker::run(
                move || ocr::run(&img, &langs).map(|w| ocr::paragraphs(&w)),
                |res| {
                    let text = res.map(|p| p.into_iter().map(|p| p.text).collect::<Vec<_>>().join("\n\n")).unwrap_or_default();
                    if text.trim().is_empty() {
                        popup::get().message("No text found", "Try a larger area, or add the language in Preferences → OCR.");
                    } else {
                        popup::get().show(&text, popup::Mode::Focus, None);
                    }
                },
            );
        });
        return;
    }
    let Some((px, py)) = x11::pointer() else { return };
    let (sw, sh) = x11::screen_size().unwrap_or((1920, 1080));
    let (w, h) = (1100.min(sw), 140.min(sh));
    let rx = (px - w / 2).clamp(0, (sw - w).max(0));
    let ry = (py - h / 2).clamp(0, (sh - h).max(0));
    let Some(img) = x11::capture(rx, ry, w, h) else { return };
    let langs = ocr::choose_langs();
    worker::run(
        move || ocr::run(&img, &langs).map(|words| ocr::line_at(&words, px - rx, py - ry)),
        |res| match res {
            Ok(Some((line, word))) if !line.trim().is_empty() => {
                let word = (!word.is_empty() && word != line).then_some(word);
                popup::get().show(&line, popup::Mode::Focus, word);
            }
            Ok(_) => popup::get().message("No text under the mouse", "Point at a line of text and press the shortcut again."),
            Err(e) => popup::get().message("OCR failed", &e),
        },
    );
}
